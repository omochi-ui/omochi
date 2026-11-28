use omochi_renderer_egui::{Panel, show};
use serde_json::Value;

struct Host {
    panel: Panel,
    update: Value,
    clicks: usize,
}

impl eframe::App for Host {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show_inside(ui, |ui| {
            if ui
                .button(format!("Host button ({})", self.clicks))
                .clicked()
            {
                self.clicks += 1;
            }
            for action in show(ui, &self.panel, "main") {
                println!("{action}");
                self.panel.apply(&self.update).unwrap();
            }
        });
    }
}

fn main() -> eframe::Result {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    for message in fixture["initial"].as_array().unwrap() {
        panel.apply(message).unwrap();
    }
    eframe::run_native(
        "Omochi egui",
        Default::default(),
        Box::new(move |_| {
            Ok(Box::new(Host {
                panel,
                update: fixture["update"].clone(),
                clicks: 0,
            }))
        }),
    )
}
