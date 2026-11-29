//! Opt-in CI driver for the packaged counter's actual native window.
use eframe::{
    App, Frame,
    egui::{self, Event, Pos2},
};
use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

enum Stage {
    Initial,
    Press(Pos2),
    Release(Pos2),
    Updated,
    Complete,
}

struct Check {
    inner: Box<dyn App>,
    stage: Stage,
    screenshots: Arc<AtomicU8>,
}

pub fn wrap_if_requested(inner: Box<dyn App>) -> Box<dyn App> {
    if env::args_os().any(|s| s == "--check-counter") {
        Box::new(Check {
            inner,
            stage: Stage::Initial,
            screenshots: Default::default(),
        })
    } else {
        inner
    }
}

fn position(ui: &egui::Ui, label: &str) -> Option<Pos2> {
    ui.ctx().graphics(|layers| {
        layers.get(ui.layer_id())?.all_entries().find_map(|entry| {
            if let egui::Shape::Text(text) = &entry.shape
                && text.galley.text() == label
            {
                Some(text.visual_bounding_rect().center())
            } else {
                None
            }
        })
    })
}

impl Check {
    fn capture(&self, ctx: &egui::Context, filename: &'static str) {
        let screenshots = self.screenshots.clone();
        let callback = egui::ScreenshotCallback::new(move |image| {
            let rgba = image
                .pixels
                .iter()
                .flat_map(|pixel| pixel.to_array())
                .collect::<Vec<_>>();
            image::save_buffer(
                filename,
                &rgba,
                image.width() as u32,
                image.height() as u32,
                image::ColorType::Rgba8,
            )
            .expect("write counter screenshot");
            screenshots.fetch_add(1, Ordering::Release);
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
    }
}

impl App for Check {
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        let (pos, pressed) = match self.stage {
            Stage::Press(pos) => (pos, true),
            Stage::Release(pos) => (pos, false),
            _ => return,
        };
        input.events.push(Event::PointerMoved(pos));
        input.events.push(Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        self.stage = if pressed {
            Stage::Release(pos)
        } else {
            Stage::Updated
        };
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut Frame) {
        self.inner.ui(ui, frame);
        match self.stage {
            Stage::Initial if position(ui, "0").is_some() => {
                if let Some(pos) = position(ui, "Increment") {
                    self.capture(ui.ctx(), "counter-0.png");
                    self.stage = Stage::Press(pos);
                }
            }
            Stage::Updated if position(ui, "1").is_some() => {
                self.capture(ui.ctx(), "counter-1.png");
                self.stage = Stage::Complete;
            }
            Stage::Complete if self.screenshots.load(Ordering::Acquire) == 2 => {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
        ui.ctx().request_repaint();
    }
}
