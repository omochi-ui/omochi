//! Media resources shared by the native adapters. Network and image decoding are
//! blocking; callers must dispatch `load_image` away from the UI thread.
mod player;
pub use player::Player;
use resvg::{tiny_skia, usvg};
use serde_json::Value;
use std::{collections::HashMap, io::Cursor, sync::OnceLock, time::Duration};

pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    /// Row-major straight-alpha RGBA8.
    pub pixels: Vec<u8>,
}

const IMAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_SIDE: u32 = 4096;

/// One host-owned cancellation signal for a decoder or player.
#[derive(Default)]
pub struct MediaRequest(tokio_util::sync::CancellationToken);

impl MediaRequest {
    pub fn cancel(&self) {
        self.0.cancel();
    }

    pub fn load_image(&self, url: &str) -> Result<RgbaImage, String> {
        decode_image(self.fetch(url, IMAGE_BYTES)?)
    }

    fn fetch(&self, url: &str, limit: usize) -> Result<Vec<u8>, String> {
        if self.0.is_cancelled() {
            return Err("media request cancelled".into());
        }
        if url
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
        {
            if url.len() > limit * 4 + 1024 {
                return Err("data URI exceeds the media size limit".into());
            }
            let data = data_url::DataUrl::process(url).map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            data.decode(|chunk| {
                if self.0.is_cancelled() {
                    return Err("media request cancelled");
                }
                if chunk.len() > limit - bytes.len() {
                    return Err("media is too large");
                }
                bytes.extend_from_slice(chunk);
                Ok(())
            })
            .map_err(|_| "invalid or oversized data URI")?;
            return Ok(bytes);
        }
        let parsed = url::Url::parse(url).map_err(|_| "media URL requires an HTTP(S) origin")?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !url
                .get(parsed.scheme().len()..)
                .is_some_and(|s| s.starts_with("://"))
            || parsed.host().is_none()
            || url.contains(['\r', '\n', '\t', '\\'])
        {
            return Err("unsupported media URL".into());
        }
        // Drive the request on the calling decoder/mpv thread. A dedicated reactor
        // handles socket readiness even in hosts that already have their own runtime.
        static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
        let runtime = RUNTIME
            .get_or_init(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let _runtime = runtime.enter();
        let request = async {
            static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
            let _slot = SLOTS.acquire().await.map_err(|e| e.to_string())?;
            // A separate client ensures cancelling a player also drops its connection.
            let client = reqwest::Client::builder()
                .referer(false)
                .redirect(reqwest::redirect::Policy::limited(5))
                .build()
                .map_err(|e| e.to_string())?;
            let mut response = client.get(parsed).send().await.map_err(|e| e.to_string())?;
            if !response.status().is_success() {
                return Err(format!("media request returned {}", response.status()));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                if chunk.len() > limit - bytes.len() {
                    return Err("media exceeds the size limit".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        };
        futures_lite::future::block_on(futures_lite::future::or(
            async {
                self.0.cancelled().await;
                Err("media request cancelled".into())
            },
            async {
                tokio::time::timeout(Duration::from_secs(20), request)
                    .await
                    .map_err(|_| "media request timed out")?
            },
        ))
    }
}

pub fn load_image(url: &str) -> Result<RgbaImage, String> {
    MediaRequest::default().load_image(url)
}

fn decode_image(data: Vec<u8>) -> Result<RgbaImage, String> {
    if data.iter().copied().find(|c| !c.is_ascii_whitespace()) == Some(b'<') {
        return svg(&data, None);
    }
    let mut reader = image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
    Ok(RgbaImage {
        width: image.width(),
        height: image.height(),
        pixels: image.into_raw(),
    })
}

fn svg(data: &[u8], size: Option<u32>) -> Result<RgbaImage, String> {
    let opts = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(data, &opts).map_err(|e| e.to_string())?;
    let natural = tree.size().to_int_size();
    let (width, height) = size.map_or((natural.width(), natural.height()), |n| (n, n));
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err("SVG exceeds the image dimensions limit".into());
    }
    let mut pm = tiny_skia::Pixmap::new(width, height).ok_or("invalid SVG dimensions")?;
    let transform = tiny_skia::Transform::from_scale(
        width as f32 / tree.size().width(),
        height as f32 / tree.size().height(),
    );
    resvg::render(&tree, transform, &mut pm.as_mut());
    let mut pixels = pm.take();
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for c in &mut pixel[..3] {
                *c = ((u16::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Ok(RgbaImage {
        width,
        height,
        pixels,
    })
}

pub fn icon(name: &Value, color: [u8; 3], size: u32) -> Result<RgbaImage, String> {
    static ICONS: OnceLock<HashMap<String, String>> = OnceLock::new();
    let body = if let Some(path) = name.get("svgPath").and_then(Value::as_str) {
        // Only path data, never markup or attributes.
        if path.len() > 64 * 1024
            || !path.bytes().all(|b| {
                b.is_ascii_alphanumeric() || b.is_ascii_whitespace() || b"+-., ".contains(&b)
            })
        {
            return Err("invalid SVG path data".into());
        }
        format!(r#"<path d="{path}"/>"#)
    } else {
        let icons = ICONS.get_or_init(|| {
            serde_json::from_str(include_str!("material-icons.json")).expect("bundled icon paths")
        });
        icons
            .get(name.as_str().unwrap_or_default())
            .ok_or("unknown icon")?
            .clone()
    };
    let [r, g, b] = color;
    let source = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#{r:02x}{g:02x}{b:02x}">{body}</svg>"##
    );
    svg(source.as_bytes(), Some(size))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_icons_and_inline_svg_are_actual_pixels() {
        let names: HashMap<String, String> =
            serde_json::from_str(include_str!("material-icons.json")).unwrap();
        for name in names.keys() {
            let image = icon(&Value::String(name.clone()), [20, 80, 200], 24).unwrap();
            assert!(image.pixels.chunks_exact(4).any(|p| p[3] > 0), "{name}");
        }
        assert!(
            icon(
                &serde_json::json!({"svgPath":"M1 1L20 2L4 16Z"}),
                [1, 2, 3],
                48
            )
            .is_ok()
        );
        assert!(
            icon(
                &serde_json::json!({"svgPath":"\"/><image href="}),
                [1, 2, 3],
                48
            )
            .is_err()
        );
        assert!(load_image("file:///etc/passwd").is_err());
        assert!(load_image("https:example.com").is_err());
        assert!(load_image("data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='2'%20height='2'%3E%3Crect%20width='2'%20height='2'/%3E%3C/svg%3E").is_ok());
    }
}
