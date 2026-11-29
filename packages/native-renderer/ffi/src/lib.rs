//! See cpp/panel.hpp for the ownership and lifetime of the C ABI.
use omochi_renderer_core::{Item, Panel};
use std::{slice, str};

#[repr(C)]
pub struct Bytes {
    data: *const u8,
    len: usize,
}

impl Bytes {
    fn borrow(text: &str) -> Self {
        Self {
            data: text.as_ptr(),
            len: text.len(),
        }
    }
    unsafe fn text(&self) -> Result<&str, String> {
        if self.len == 0 {
            return Ok("");
        }
        if self.data.is_null() {
            return Err("null slice".into());
        }
        str::from_utf8(unsafe { slice::from_raw_parts(self.data, self.len) })
            .map_err(|e| e.to_string())
    }
}

#[derive(Default)]
pub struct Handle {
    panel: Panel,
    result: String,
}

#[unsafe(no_mangle)]
pub extern "C" fn omochi_panel_new() -> *mut Handle {
    Box::into_raw(Box::default())
}

/// # Safety
/// Pass the live allocation returned by omochi_panel_new exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_free(panel: *mut Handle) {
    if !panel.is_null() {
        drop(unsafe { Box::from_raw(panel) });
    }
}

/// # Safety
/// The exclusive handle and byte slices must be valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_apply(handle: &mut Handle, message: Bytes) -> bool {
    match unsafe { message.text() }.and_then(|text| handle.panel.apply_json(text)) {
        Ok(()) => {
            handle.result.clear();
            true
        }
        Err(err) => {
            handle.result = err;
            false
        }
    }
}

/// # Safety
/// The handle and byte slices must be valid for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_can_activate(
    handle: &Handle,
    surface: Bytes,
    id: Bytes,
) -> bool {
    match unsafe { (surface.text(), id.text()) } {
        (Ok(surface), Ok(id)) => handle.panel.can_activate(surface, id),
        _ => false,
    }
}

/// # Safety
/// All slices are borrowed from the caller for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_action(
    handle: &mut Handle,
    surface: Bytes,
    id: Bytes,
) -> bool {
    let action = unsafe {
        surface
            .text()
            .and_then(|surface| Ok(handle.panel.action(surface, id.text()?)))
    };
    match action {
        Ok(Some(action)) => {
            handle.result = action.to_string();
            true
        }
        Ok(None) => {
            handle.result = "button is unavailable".into();
            false
        }
        Err(err) => {
            handle.result = err;
            false
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn omochi_panel_result(handle: &Handle) -> Bytes {
    Bytes::borrow(&handle.result)
}

#[repr(C)]
pub struct Row {
    pub id: Bytes,
    pub label: Bytes,
    pub button: bool,
}

/// # Safety
/// Pass a valid handle, writable row, and surface bytes valid for this call. Returned bytes
/// borrow the panel until its next mutation. Copy them before invoking an Action or update.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_row(
    handle: &Handle,
    surface: Bytes,
    index: usize,
    out: &mut Row,
) -> bool {
    let Ok(id) = (unsafe { surface.text() }) else {
        return false;
    };
    let Some(item) = handle.panel.items(id).get(index) else {
        return false;
    };
    *out = match item {
        Item::Text { text } => Row {
            id: Bytes::borrow(""),
            label: Bytes::borrow(text),
            button: false,
        },
        Item::Button { id, label } => Row {
            id: Bytes::borrow(id),
            label: Bytes::borrow(label),
            button: true,
        },
    };
    true
}
