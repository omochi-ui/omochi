use eframe::egui;
use omochi_plugin::Connection;
use omochi_renderer_egui::{Panel, show};
use serde_json::Value;
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::{Child, Command};

struct Plugin {
    child: Child,
    connection: Connection,
    panel: Panel,
    pending_actions: VecDeque<Value>,
}

fn flush_actions(connection: &Connection, pending: &mut VecDeque<Value>) -> io::Result<()> {
    while let Some(action) = pending.front() {
        match connection.send_action(action) {
            Ok(()) => {
                pending.pop_front();
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

impl Plugin {
    fn start(path: &Path, ctx: egui::Context) -> io::Result<Self> {
        let mut child = Command::new(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;
        let connection = Connection::attach(
            child.stdout.take().expect("piped stdout"),
            child.stdin.take().expect("piped stdin"),
            move || ctx.request_repaint(),
        );
        Ok(Self {
            child,
            connection,
            panel: Panel::default(),
            pending_actions: VecDeque::new(),
        })
    }

    fn ui(&mut self, ui: &mut egui::Ui) -> io::Result<()> {
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::other(format!("process exited ({status})")));
        }
        // Also detect exit if a subprocess inherited a copy of the output pipe.
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        for _ in 0..32 {
            let Some(message) = self.connection.next_update()? else {
                break;
            };
            self.panel.apply(&message).map_err(io::Error::other)?;
        }
        let accepting_actions = self.pending_actions.is_empty();
        for id in self.panel.surface_ids() {
            ui.group(|ui| {
                if !accepting_actions {
                    ui.disable();
                }
                self.pending_actions.extend(show(ui, &self.panel, &id));
            });
        }
        flush_actions(&self.connection, &mut self.pending_actions)
    }
}

struct Host {
    path: PathBuf,
    plugin: Result<Plugin, String>,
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
            if let Ok(plugin) = &mut self.plugin {
                let stopped = ui.button("Stop plugin").clicked();
                if stopped {
                    self.plugin = Err("stopped by host".into());
                } else if let Err(error) = plugin.ui(ui) {
                    self.plugin = Err(error.to_string());
                    ui.ctx().request_repaint();
                }
            }
            if let Err(reason) = &self.plugin {
                ui.label(format!("{}: {reason}", self.path.display()));
            }
        });
    }
}

fn main() -> eframe::Result {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .expect("host executable")
                .with_file_name(format!(
                    "omochi-example-plugin{}",
                    std::env::consts::EXE_SUFFIX
                ))
        });
    let runtime = tokio::runtime::Runtime::new().expect("Tokio runtime");
    let _runtime = runtime.enter();
    eframe::run_native(
        "Omochi plugin host",
        Default::default(),
        Box::new(move |cc| {
            let plugin =
                Plugin::start(&path, cc.egui_ctx.clone()).map_err(|error| error.to_string());
            Ok(Box::new(Host {
                path,
                plugin,
                clicks: 0,
            }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader, duplex};

    #[tokio::test]
    async fn a_full_queue_retries_each_pending_action_in_order() {
        let (_plugin_output, reader) = duplex(1024);
        let (writer, plugin_input) = duplex(1024);
        let connection = Connection::attach(reader, writer, || {});
        let actions: Vec<_> = (0..64)
            .map(|i| serde_json::json!({"version": "v0.9", "action": {"name": "run", "context": {"i": i}}}))
            .collect();
        let mut pending = VecDeque::from(actions.clone());
        flush_actions(&connection, &mut pending).unwrap();
        assert!(!pending.is_empty());

        let mut input = BufReader::new(plugin_input).lines();
        tokio::time::timeout(Duration::from_secs(5), async {
            for expected in actions {
                flush_actions(&connection, &mut pending).unwrap();
                let line = input.next_line().await.unwrap().unwrap();
                assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), expected);
            }
        })
        .await
        .unwrap();
        assert!(pending.is_empty());
    }

    #[tokio::test]
    async fn a_missing_executable_returns_its_launch_error() {
        let path = Path::new("nonexistent-directory/omochi-plugin");
        let error = Plugin::start(path, egui::Context::default()).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
