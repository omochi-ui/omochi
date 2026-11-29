pub use omochi_renderer_core::{Item, Panel};
use serde_json::Value;
use std::collections::HashMap;

/// Place an A2UI surface at the current host cursor. A click returns one action envelope.
/// If the host moves this mount between frames, give its enclosing UI an explicit
/// [`egui::UiBuilder::scope_id`] to preserve keyboard focus across the move.
pub fn show(ui: &mut egui::Ui, panel: &Panel, surface_id: &str) -> Vec<Value> {
    let mut actions = Vec::new();
    ui.push_id(surface_id, |ui| {
        ui.vertical(|ui| {
            let mount = ui.unique_id();
            let mut occurrences = HashMap::new();
            for item in panel.items(surface_id) {
                match item {
                    Item::Text { text } => {
                        ui.label(text);
                    }
                    Item::Button { id, label } => {
                        // An explicit scope keeps the button's focus when earlier rows change.
                        let occurrence = occurrences.entry(id).or_insert(0usize);
                        let scope = egui::UiBuilder::new().scope_id(mount.with((id, *occurrence)));
                        *occurrence += 1;
                        let button = ui
                            .scope_builder(scope, |ui| {
                                ui.add_enabled(
                                    panel.can_activate(surface_id, id),
                                    egui::Button::new(label),
                                )
                            })
                            .inner;
                        if button.clicked()
                            && let Some(action) = panel.action(surface_id, id)
                        {
                            actions.push(action);
                        }
                    }
                }
            }
        });
    });
    actions
}
