//! C-owned handles for decoded RGBA pixels and an embedded media player.
//! The caller owns the returned allocations. All other parameters are borrowed
//! for one call and must be valid pointers to the documented types.
#![allow(clippy::missing_safety_doc)]
use super::Bytes;
use omochi_renderer_media::{MediaRequest, Player, RgbaImage};
use std::ptr;

#[unsafe(no_mangle)]
pub extern "C" fn omochi_media_request_new() -> Box<MediaRequest> {
    Box::default()
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_media_request_cancel(request: &MediaRequest) {
    request.cancel();
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_media_request_free(_request: Box<MediaRequest>) {}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_image_decode_request(
    request: &MediaRequest,
    url: Bytes,
) -> *mut RgbaImage {
    unsafe { url.text() }
        .ok()
        .and_then(|url| request.load_image(url).ok())
        .map_or(ptr::null_mut(), |image| Box::into_raw(Box::new(image)))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_image_decode(url: Bytes) -> *mut RgbaImage {
    unsafe { omochi_image_decode_request(&MediaRequest::default(), url) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_icon_decode(
    name: Bytes,
    r: u8,
    g: u8,
    b: u8,
    size: u32,
) -> *mut RgbaImage {
    let Some(name) = unsafe { name.text() }
        .ok()
        .and_then(|s| serde_json::from_str(s).ok())
    else {
        return ptr::null_mut();
    };
    omochi_renderer_media::icon(&name, [r, g, b], size)
        .ok()
        .map_or(ptr::null_mut(), |v| Box::into_raw(Box::new(v)))
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_image_data(image: &RgbaImage) -> *const u8 {
    image.pixels.as_ptr()
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_image_width(image: &RgbaImage) -> u32 {
    image.width
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_image_height(image: &RgbaImage) -> u32 {
    image.height
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_image_free(image: *mut RgbaImage) {
    if !image.is_null() {
        drop(unsafe { Box::from_raw(image) });
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_player_new(url: Bytes, video: bool) -> *mut Player {
    unsafe { url.text() }
        .ok()
        .and_then(|url| Player::open(url, video).ok())
        .map_or(ptr::null_mut(), |v| Box::into_raw(Box::new(v)))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_player_free(player: *mut Player) {
    if !player.is_null() {
        drop(unsafe { Box::from_raw(player) });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_failed(player: &Player) -> bool {
    player.error().is_some()
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_started(player: &Player) -> bool {
    player.started()
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_paused(player: &Player) -> bool {
    player.paused()
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_pause(player: &mut Player, pause: bool) {
    let _ = player.set_paused(pause);
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_position(player: &Player) -> f64 {
    player.position()
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_duration(player: &Player) -> f64 {
    player.duration()
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_seek(player: &mut Player, pos: f64) {
    let _ = player.seek(pos);
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_dimensions(
    player: &Player,
    width: &mut u32,
    height: &mut u32,
) -> bool {
    if let Some((w, h)) = player.dimensions() {
        *width = w;
        *height = h;
        true
    } else {
        false
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn omochi_player_frame(
    player: &mut Player,
    width: u32,
    height: u32,
) -> *mut RgbaImage {
    player
        .frame(width, height)
        .map_or(ptr::null_mut(), |pixels| {
            Box::into_raw(Box::new(RgbaImage {
                width,
                height,
                pixels,
            }))
        })
}
