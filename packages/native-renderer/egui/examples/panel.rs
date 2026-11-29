use omochi_renderer_egui::{Panel, show};
use serde_json::Value;

struct Host {
    panel: Panel,
    update: Value,
    clicks: usize,
}

impl eframe::App for Host {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            if ui
                .button(format!("Host button ({})", self.clicks))
                .clicked()
            {
                self.clicks += 1;
            }
            for action in show(ui, &self.panel, "main") {
                println!("{action}");
                if !self.update.is_null() {
                    self.panel.apply(&self.update).unwrap();
                }
            }
        });
    }
}

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let input = match args.next().as_deref() {
        Some("--catalog") => {
            include_str!("../../../../spec/fixtures/native-renderer-v0.9.1.json").to_owned()
        }
        Some(path) => std::fs::read_to_string(path).expect("read fixture"),
        None => include_str!("../../../../spec/fixtures/native-renderer.json").to_owned(),
    };
    let fixture: Value = serde_json::from_str(&input).unwrap();
    let mut panel = Panel::default();
    if let Some(base) = args.next() {
        panel.set_base_url(&base).expect("valid media base URL");
    }
    for message in fixture["initial"]
        .as_array()
        .or_else(|| fixture.as_array())
        .expect("fixture message array")
    {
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
