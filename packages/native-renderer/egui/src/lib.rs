pub use omochi_renderer_core::{Item, Panel};
use serde_json::Value;

/// Place an A2UI surface at the current host cursor. A click returns one action envelope.
pub fn show(ui: &mut egui::Ui, panel: &Panel, surface_id: &str) -> Vec<Value> {
    let mut actions = Vec::new();
    ui.push_id(surface_id, |ui| {
        ui.vertical(|ui| {
            for item in panel.items(surface_id) {
                match item {
                    Item::Text { text } => {
                        ui.label(text);
                    }
                    Item::Button { id, label } => {
                        let button = ui
                            .push_id(id, |ui| {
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
