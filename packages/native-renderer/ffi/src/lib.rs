//! See cpp/panel.hpp for the ownership and lifetime of the C ABI.
use omochi_renderer_core::{Item, Node, Panel};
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

impl Handle {
    fn save(&mut self, value: Result<String, String>) -> bool {
        match value {
            Ok(value) => {
                self.result = value;
                true
            }
            Err(error) => {
                self.result = error;
                false
            }
        }
    }
}

/// # Safety
/// All byte slices and the handle are borrowed for this call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_tree(handle: &mut Handle, surface: Bytes) -> bool {
    let value = unsafe { surface.text() }.and_then(|surface| {
        let Some(root) = handle.panel.tree(surface) else {
            return Ok("null".into());
        };
        let mut tree = serde_json::to_value(&root).map_err(|e| e.to_string())?;
        fn decorate(node: &mut serde_json::Value, source: &Node) {
            node["viewKey"] = source.view_id().into();
            if source.kind == "DateTimeInput" {
                node["clock"] = omochi_renderer_core::datetime_editor(&source.props);
            }
            if source.kind == "Text" {
                let runs = omochi_renderer_core::component_text_runs(&source.props);
                node["textRuns"] = serde_json::json!(runs);
            }
            for (child, source) in node["children"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .zip(&source.children)
            {
                decorate(child, source);
            }
        }
        decorate(&mut tree, &root);
        Ok(tree.to_string())
    });
    handle.save(value)
}

/// # Safety
/// All byte slices and the handle are borrowed for this call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_theme(handle: &mut Handle, surface: Bytes) -> bool {
    let value = unsafe { surface.text() }.map(|surface| handle.panel.theme(surface).to_string());
    handle.save(value)
}

/// # Safety
/// All byte slices and the handle are borrowed for this call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_bounded_datetime(
    handle: &mut Handle,
    value: Bytes,
    min: Bytes,
    max: Bytes,
) -> bool {
    let bounded = (|| {
        let (value, min, max) = unsafe { (value.text()?, min.text()?, max.text()?) };
        Ok(omochi_renderer_core::bounded_datetime(value, min, max))
    })();
    handle.save(bounded)
}

/// # Safety
/// All byte slices and the handle are borrowed for this call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_edit(
    handle: &mut Handle,
    surface: Bytes,
    key: Bytes,
    json: Bytes,
) -> bool {
    unsafe { edit_target(handle, surface, key, json, false) }
}

/// # Safety
/// All byte slices and the handle are borrowed for this call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_edit_instance(
    handle: &mut Handle,
    surface: Bytes,
    key: Bytes,
    json: Bytes,
) -> bool {
    unsafe { edit_target(handle, surface, key, json, true) }
}

unsafe fn edit_target(
    handle: &mut Handle,
    surface: Bytes,
    key: Bytes,
    json: Bytes,
    instance_only: bool,
) -> bool {
    let value = (|| {
        let (surface, key, json) = unsafe { (surface.text()?, key.text()?, json.text()?) };
        let value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let callback = if instance_only {
            handle.panel.edit_and_rebind(surface, key, value)?
        } else {
            handle.panel.edit(surface, key, value)?;
            None
        };
        handle.panel.refresh_items(surface);
        Ok(callback.unwrap_or_default())
    })();
    handle.save(value)
}

/// # Safety
/// All byte slices and the handle are borrowed for this call only.
/// A successful local action returns an empty result (no server message).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_activate(
    handle: &mut Handle,
    surface: Bytes,
    key: Bytes,
) -> bool {
    unsafe { activate_target(handle, surface, key, false) }
}

/// # Safety
/// All byte slices and the handle are borrowed for this call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_activate_instance(
    handle: &mut Handle,
    surface: Bytes,
    key: Bytes,
) -> bool {
    unsafe { activate_target(handle, surface, key, true) }
}

unsafe fn activate_target(
    handle: &mut Handle,
    surface: Bytes,
    key: Bytes,
    instance_only: bool,
) -> bool {
    let value = (|| {
        let (surface, key) = unsafe { (surface.text()?, key.text()?) };
        let action = if instance_only {
            handle.panel.activate_instance(surface, key)
        } else {
            handle.panel.activate(surface, key)
        }?;
        Ok(action.map(|v| v.to_string()).unwrap_or_default())
    })();
    handle.save(value)
}

mod media;

/// # Safety
/// All byte slices and the handle are borrowed for this call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_base_url(handle: &mut Handle, url: Bytes) -> bool {
    let result = unsafe { url.text() }.and_then(|url| handle.panel.set_base_url(url));
    handle.save(result.map(|_| String::new()))
}

#[unsafe(no_mangle)]
pub extern "C" fn omochi_panel_capabilities(handle: &mut Handle) -> bool {
    handle.result = Panel::capabilities().to_string();
    true
}

/// # Safety
/// The exclusive handle and UTF-8 locale tag are borrowed for this call only.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn omochi_panel_locale(handle: &mut Handle, locale: Bytes) -> bool {
    let result = unsafe { locale.text() }.and_then(|locale| handle.panel.set_locale(locale));
    handle.save(result.map(|_| String::new()))
}

#[cfg(test)]
mod draft_tests {
    use super::*;

    #[test]
    fn compatibility_rows_reflect_bound_edits_immediately() {
        let mut handle = Handle::default();
        handle.panel.apply_json(r#"{"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
            "dataModel":{"name":"before"},"components":[
                {"id":"root","component":"Column","children":["name","copy"]},
                {"id":"name","component":"TextField","label":"Name","value":{"@path":"/name"}},
                {"id":"copy","component":"Text","text":{"@path":"/name"}}
            ]}}"#).unwrap();
        let mut row = Row {
            id: Bytes::borrow(""),
            label: Bytes::borrow(""),
            button: false,
        };
        // The inputs are static, and the row is read before any further mutation.
        unsafe {
            assert!(omochi_panel_edit(
                &mut handle,
                Bytes::borrow("main"),
                Bytes::borrow("name"),
                Bytes::borrow(r#""after""#)
            ));
            assert!(omochi_panel_row(
                &handle,
                Bytes::borrow("main"),
                0,
                &mut row
            ));
            assert_eq!(row.label.text().unwrap(), "after");
        }
    }
}
