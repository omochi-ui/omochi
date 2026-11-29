#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use anyhow::{Context, Result};
use eframe::egui;
use omochi_app_host::Session;
use omochi_renderer_egui::{Panel, show};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Write},
};

#[cfg(feature = "counter-smoke")]
mod counter_smoke;

struct Application {
    session: Session,
    panel: Panel,
    error: Option<String>,
    trace: bool,
}

impl Application {
    fn log(&self, direction: &str, message: &Value) {
        if self.trace {
            println!("{}", json!({ "direction": direction, "message": message }));
            let _ = io::stdout().flush();
        }
    }

    fn apply(&mut self, messages: Vec<Value>) -> Result<()> {
        for message in messages {
            self.panel.apply(&message).map_err(anyhow::Error::msg)?;
            self.log("update", &message);
        }
        Ok(())
    }

    fn dispatch(&mut self, action: &Value) -> Result<()> {
        self.log("action", action);
        let updates = self.session.action(action)?;
        self.apply(updates)
    }
}

impl eframe::App for Application {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(error) = &self.error {
                ui.label(error);
                return;
            }
            for id in self.panel.surface_ids() {
                for action in show(ui, &self.panel, &id) {
                    if let Err(e) = self.dispatch(&action) {
                        self.error = Some(format!("Application failed: {e:#}"));
                        ui.ctx().request_repaint();
                        return;
                    }
                    ui.ctx().request_repaint();
                }
            }
        });
    }
}

fn main() -> Result<()> {
    let component = env::current_exe()?.with_file_name("app.wasm");
    let (session, messages) =
        Session::open(&component).with_context(|| format!("loading {}", component.display()))?;
    let mut app = Application {
        session,
        panel: Panel::default(),
        error: None,
        trace: env::args_os().skip(1).any(|s| s == "--trace"),
    };
    app.panel
        .set_network_media(false)
        .map_err(anyhow::Error::msg)?;
    app.apply(messages)?;
    let app: Box<dyn eframe::App> = Box::new(app);
    #[cfg(feature = "counter-smoke")]
    let app = counter_smoke::wrap_if_requested(app);
    eframe::run_native("Omochi App", Default::default(), Box::new(move |_| Ok(app)))
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}
