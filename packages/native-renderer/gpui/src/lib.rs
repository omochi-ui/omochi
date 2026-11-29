//! Render a native A2UI surface inside an existing GPUI view.
//!
//! Initialize gpui-component and use its `Root` as the window root. Call
//! `Root::render_dialog_layer` once at the end of the host view and install
//! the standard component assets as shown in `examples/gpui_panel.rs`.
//! Input methods, keyboard traversal, dialogs and the calendar use this root.
mod controls;
mod media;
mod text;
mod tree;

use gpui::{App, Div, ElementId, Stateful, Window, div, prelude::*};
use omochi_renderer_core::PanelHandle;
pub use omochi_renderer_core::{Item, Panel};
use serde_json::Value;
use std::rc::Rc;

type ActionCallback = Rc<dyn Fn(&str, Value, &mut Window, &mut App)>;

#[derive(Clone)]
struct Surface {
    panel: PanelHandle,
    id: String,
    send: ActionCallback,
}

impl Surface {
    fn activate(&self, key: &str, id: &str, window: &mut Window, cx: &mut App) {
        match self.panel.activate(&self.id, key) {
            Ok(Some(message)) => (self.send)(id, message, window, cx),
            Ok(None) => {}
            Err(error) => (self.send)(
                id,
                self.panel
                    .client_error(&self.id, "FUNCTION_FAILED", "", &error),
                window,
                cx,
            ),
        }
        window.refresh();
    }
    fn edit(&self, key: &str, value: Value, window: &mut Window, cx: &mut App) {
        if let Err(error) = self.panel.edit(&self.id, key, value) {
            (self.send)(
                key,
                self.panel
                    .client_error(&self.id, "VALIDATION_FAILED", "", &error),
                window,
                cx,
            );
        }
        window.refresh();
    }
}

/// Embed a surface. Each mount needs a stable ID unique among its siblings.
/// The callback receives the complete action with the originating instance's
/// resolved template context. Local function calls and input edits stay local.
pub fn show(
    panel: &Panel,
    surface: &str,
    mount_id: impl Into<ElementId>,
    on_message: impl Fn(Value, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    mount(
        panel,
        surface,
        mount_id,
        Rc::new(move |_, message, window, cx| on_message(message, window, cx)),
    )
}

/// Compatibility entry point for hosts handling button IDs. Use [`show`]
/// when dispatching template-scoped actions to receive their resolved context.
pub fn view(
    panel: &Panel,
    surface: &str,
    mount_id: impl Into<ElementId>,
    on_button: impl Fn(&str, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    mount(
        panel,
        surface,
        mount_id,
        Rc::new(move |id, message, window, cx| {
            if message.get("action").is_some() {
                on_button(id, window, cx)
            }
        }),
    )
}

fn mount(
    panel: &Panel,
    surface: &str,
    mount_id: impl Into<ElementId>,
    send: ActionCallback,
) -> Stateful<Div> {
    div()
        .id(mount_id)
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(tree::Mounted(Surface {
            panel: panel.handle(),
            id: surface.into(),
            send,
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Element;
    #[test]
    fn sibling_mounts_of_the_same_surface_have_independent_id_scopes() {
        let panel = Panel::default();
        let mount = |id: &'static str| Element::id(&view(&panel, "main", id, |_, _, _| {}));
        assert_eq!(mount("left"), Some("left".into()));
        assert_eq!(mount("right"), Some("right".into()));
    }
}
