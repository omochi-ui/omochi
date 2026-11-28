#[path = "support/sdk.rs"]
mod sdk;
use omochi_renderer_egui::{Panel, show};
use omochi_ui::Runtime;

struct Host {
    panel: Panel,
    app: Runtime<String>,
    executor: tokio::runtime::Runtime,
}

impl eframe::App for Host {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show_inside(ui, |ui| {
            for action in show(ui, &self.panel, "main") {
                println!("{action}");
                for update in self.executor.block_on(self.app.handle(action)).unwrap() {
                    self.panel.apply(&update).unwrap();
                }
            }
        });
    }
}

fn main() -> eframe::Result {
    let mut app = sdk::app().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut panel = Panel::default();
    for msg in executor.block_on(app.render("main")).unwrap() {
        panel.apply(&msg).unwrap();
    }
    eframe::run_native(
        "Omochi SDK and egui",
        Default::default(),
        Box::new(move |_| {
            Ok(Box::new(Host {
                panel,
                app,
                executor,
            }))
        }),
    )
}
