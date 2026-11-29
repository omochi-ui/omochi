//! Embed a Surface in an existing GPUI render tree. The host owns the panel and update loop.
use gpui::{App, Div, ElementId, SharedString, Stateful, Window, div, prelude::*, rgb};
pub use omochi_renderer_core::{Item, Panel};
use std::collections::HashMap;

/// Give each mount a stable ID unique among its siblings.
/// Deliver clicks by component id. Resolve the Action against the host's current panel on click.
pub fn view(
    panel: &Panel,
    surface: &str,
    mount_id: impl Into<ElementId>,
    on_button: impl Fn(&str, &mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let mut column = div().id(mount_id).flex().flex_col().gap_2();
    let mut occurrences = HashMap::new();
    for item in panel.items(surface) {
        column = match item {
            Item::Text { text } => column.child(text.clone()),
            Item::Button { id, label } => {
                let occurrence = occurrences.entry(id).or_insert(0usize);
                let key =
                    SharedString::from(format!("{}:{surface}:{occurrence}:{id}", surface.len()));
                *occurrence += 1;
                let enabled = panel.can_activate(surface, id);
                let id = id.clone();
                let on_button = on_button.clone();
                column.child(
                    div()
                        .id(key)
                        .border_1()
                        .rounded_sm()
                        .border_color(rgb(0x777777))
                        .px_2()
                        .child(label.clone())
                        .when_else(
                            enabled,
                            |button| {
                                button
                                    .cursor_pointer()
                                    .on_click(move |_, win, cx| on_button(&id, win, cx))
                            },
                            |button| button.opacity(0.5),
                        ),
                )
            }
        };
    }
    column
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
