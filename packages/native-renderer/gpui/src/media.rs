use super::tree::string;
use gpui::{prelude::*, *};
use gpui_component::{
    button::Button,
    slider::{Slider, SliderEvent, SliderState},
    tooltip::Tooltip,
};
use omochi_renderer_core::Node;
use omochi_renderer_media::{Player, RgbaImage};
use serde_json::Value;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
};

fn image_key<T: Hash + ?Sized>(name: &'static str, value: &T) -> ElementId {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    (name, h.finish() as usize).into()
}

fn texture(mut frame: RgbaImage) -> Result<Arc<RenderImage>, String> {
    for p in frame.pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let image = image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels)
        .ok_or("Invalid image dimensions")?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

type Picture = Option<Result<Arc<RenderImage>, String>>;

fn release_picture(w: &Window, cx: &mut Context<Picture>) {
    cx.on_release_in(w, |value, w, _| {
        if let Some(Ok(image)) = value.take() {
            let _ = w.drop_image(image);
        }
    })
    .detach();
}

pub(super) fn picture(
    url: &str,
    variant: &str,
    fit: &str,
    description: &str,
    w: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let cache = w.use_keyed_state(image_key("image", url), cx, |w, cx| {
        release_picture(w, cx);
        let url = url.to_owned();
        let task = cx
            .background_executor()
            .spawn(async move { omochi_renderer_media::load_image(&url).and_then(texture) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |state, cx| {
                *state = Some(result);
                cx.notify();
            });
        })
        .detach();
        None
    });
    let mut frame = div().id("picture").overflow_hidden();
    frame = match variant {
        "icon" => frame.size(px(24.)),
        "avatar" => frame.size(px(48.)).rounded_full(),
        "smallFeature" => frame.w(px(120.)).h(px(80.)),
        "largeFeature" => frame.w_full().h(px(240.)),
        "header" => frame.w_full().h(px(160.)),
        _ => frame.w(px(240.)).h(px(160.)),
    };
    let fit = match fit {
        "contain" => ObjectFit::Contain,
        "cover" => ObjectFit::Cover,
        "none" => ObjectFit::None,
        "scaleDown" => ObjectFit::ScaleDown,
        _ => ObjectFit::Fill,
    };
    match cache.read(cx) {
        Some(Ok(image)) => frame = frame.child(img(image.clone()).size_full().object_fit(fit)),
        Some(Err(error)) => {
            frame = frame.child(if description.is_empty() {
                error.clone()
            } else {
                description.to_owned()
            })
        }
        None => {}
    }
    if !description.is_empty() {
        let hint = description.to_owned();
        frame = frame.tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx));
    }
    frame.into_any_element()
}

#[derive(IntoElement)]
pub(super) struct Icon(pub Value);
impl RenderOnce for Icon {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let name = &self.0;
        let color: Rgba = w.text_style().color.into();
        let color = [
            (color.r * 255.) as u8,
            (color.g * 255.) as u8,
            (color.b * 255.) as u8,
        ];
        let state = w.use_keyed_state(image_key("icon", &(name, color)), cx, |w, cx| {
            release_picture(w, cx);
            Some(omochi_renderer_media::icon(name, color, 48).and_then(texture))
        });
        match state.read(cx) {
            Some(Ok(image)) => img(image.clone()).size(px(24.)).into_any_element(),
            Some(Err(error)) => div().child(error.clone()).into_any_element(),
            None => div().into_any_element(),
        }
    }
}

fn needs_repaint(ready: bool, paused: bool, seek_pending: bool) -> bool {
    !ready || !paused || seek_pending
}

struct Playback {
    player: Result<Player, String>,
    frame: Option<Arc<RenderImage>>,
    repaint_until: Instant,
    error: Option<String>,
}

pub(super) fn playback(n: &Node, w: &mut Window, cx: &mut App) -> AnyElement {
    let video = n.kind == "Video";
    let url = string(&n.props, "url");
    let state = w.use_keyed_state(image_key("player", &(video, url)), cx, |w, cx| {
        cx.on_release_in(w, |playback: &mut Playback, w, _| {
            if let Some(image) = playback.frame.take() {
                let _ = w.drop_image(image);
            }
        })
        .detach();
        Playback {
            player: Player::open(url, video),
            frame: None,
            repaint_until: Instant::now() + Duration::from_secs(1),
            error: None,
        }
    });
    let mut body = div().flex().flex_col().w_full().gap_1();
    if let Some(description) = n.props["description"].as_str() {
        body = body.child(description.to_owned());
    }
    let info = state.update(cx, |data, _| {
        let player = data.player.as_mut().map_err(|e| e.clone())?;
        if let Some(error) = player.error() {
            return Err(error);
        }
        if let Some(error) = data.error.take() {
            return Err(error);
        }
        if video && let Some((width, height)) = player.dimensions() {
            let scale = (720. / width.max(height) as f32).min(1.);
            let (width, height) = (
                (width as f32 * scale).max(1.) as u32,
                (height as f32 * scale).max(1.) as u32,
            );
            if let Some(pixels) = player.frame(width, height) {
                let image = texture(RgbaImage {
                    width,
                    height,
                    pixels,
                })?;
                if let Some(old) = data.frame.replace(image) {
                    let _ = w.drop_image(old);
                }
            }
        }
        let paused = player.paused();
        if needs_repaint(
            player.playback_ready(),
            paused,
            Instant::now() < data.repaint_until,
        ) {
            w.request_animation_frame();
        }
        Ok((
            paused,
            player.position(),
            player.duration(),
            data.frame.clone(),
        ))
    });
    let (paused, position, duration, frame) = match info {
        Ok(info) => info,
        Err(error) => return body.child(error).into_any_element(),
    };
    if video {
        body =
            body.child(div().w_full().h(px(200.)).bg(rgb(0)).children(
                frame.map(|image| img(image).size_full().object_fit(ObjectFit::Contain)),
            ));
    }
    let player = state.clone();
    let play = Button::new("play")
        .tab_stop(true)
        .label(if paused { "Play" } else { "Pause" })
        .on_click(move |_, _, cx| {
            player.update(cx, |data, cx| {
                if let Ok(player) = &mut data.player {
                    data.error = player.set_paused(!player.paused()).err();
                    cx.notify();
                }
            })
        });
    let mut bar = div().flex().items_center().gap_2().child(play);
    if duration.is_finite() && duration > 0. {
        let fraction = (position / duration).clamp(0., 1.) as f32;
        let seek = w.use_keyed_state("timeline", cx, |_, _| {
            SliderState::new()
                .min(0.)
                .max(1.)
                .step(0.001)
                .default_value(fraction)
        });
        if seek.read(cx).value().start() != fraction {
            seek.update(cx, |v, cx| v.set_value(fraction, w, cx));
        }
        w.use_keyed_state(image_key("seek", url), cx, |w, cx| {
            cx.subscribe_in(&seek, w, move |_, _, event, _, cx| {
                let SliderEvent::Change(value) = event;
                state.update(cx, |data, cx| {
                    if let Ok(player) = &mut data.player {
                        data.error = player.seek(value.start() as f64 * player.duration()).err();
                        data.repaint_until = Instant::now() + Duration::from_secs(1);
                        cx.notify();
                    }
                });
            })
        });
        bar = bar
            .child(div().flex_1().child(Slider::new(&seek)))
            .child(format!("{:.0} / {:.0} s", position, duration));
    }
    body.child(bar).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::needs_repaint;
    #[test]
    fn slow_paused_media_keeps_polling_until_load_completes() {
        assert!(needs_repaint(false, true, false));
        assert!(!needs_repaint(true, true, false));
        assert!(needs_repaint(true, false, false));
        assert!(needs_repaint(true, true, true));
    }
}
