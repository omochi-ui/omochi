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
        match self.panel.activate_instance(&self.id, key) {
            Ok(Some(message)) => {
                let reference = button_reference(&self.panel, &self.id, id, key);
                (self.send)(reference, message, window, cx)
            }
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
        if let Err(error) = self.panel.edit_instance(&self.id, key, value) {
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

fn button_reference<'a>(panel: &PanelHandle, surface: &str, id: &'a str, key: &'a str) -> &'a str {
    if panel.can_activate(surface, id) {
        id
    } else {
        key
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

/// Embed a surface with a button callback. A unique button passes its component
/// ID. A repeated button passes its occurrence key so `panel.action(surface, key)`
/// resolves the clicked row. [`show`] passes the complete action directly.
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
    fn catalog() -> Panel {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/native-renderer-1.0.json"
        ))
        .unwrap();
        let mut panel = Panel::default();
        for message in fixture["initial"].as_array().unwrap() {
            panel.apply(message).unwrap();
        }
        panel
    }

    #[test]
    fn modal_content_uses_the_current_callback_generation() {
        let mut panel = catalog();
        let before = panel.tree("main").unwrap();
        let modal = before.children.iter().find(|n| n.kind == "Modal").unwrap();
        panel
            .apply(&serde_json::json!({"version":"1.0","updateDataModel":{
                "surfaceId":"main","path":"/users/0/id","value":"A"
            }}))
            .unwrap();
        let after = panel.tree("main").unwrap();
        let content = tree::modal_content(&after, &modal.view_id()).unwrap();
        assert_eq!(content.id, modal.children[1].id);
        assert_ne!(content.key, modal.children[1].key);
    }

    #[test]
    fn button_references_preserve_unique_ids_and_resolve_each_repeated_action() {
        let panel = catalog();
        let tree = panel.tree("main").unwrap();
        let mut nodes = vec![&tree];
        let mut contacts = Vec::new();
        while let Some(node) = nodes.pop() {
            nodes.extend(node.children.iter().rev());
            if node.kind != "Button" {
                continue;
            }
            let reference = button_reference(&panel, "main", &node.id, &node.key);
            let action = panel.action("main", reference).unwrap();
            if node.id == "save" {
                assert_eq!(reference, node.key);
                contacts.push(
                    action["action"]["context"]["contact"]["name"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                );
            } else {
                assert_eq!(reference, node.id);
            }
        }
        assert_eq!(contacts, ["Aki", "Ren"]);
    }

    #[test]
    fn sibling_mounts_of_the_same_surface_have_independent_id_scopes() {
        let panel = Panel::default();
        let mount = |id: &'static str| Element::id(&view(&panel, "main", id, |_, _, _| {}));
        assert_eq!(mount("left"), Some("left".into()));
        assert_eq!(mount("right"), Some("right".into()));
    }
}
