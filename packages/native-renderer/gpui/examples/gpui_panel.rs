use gpui::{Application, Context, Render, Window, WindowOptions, div, prelude::*, rgb};
use gpui_component::Root;
use omochi_renderer_gpui::{Panel, show};
use serde_json::Value;

struct Host {
    panel: Panel,
    update: Value,
    surface: String,
    clicks: usize,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = cx.entity().downgrade();
        div()
            .size_full()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x202020))
            .p_4()
            .flex()
            .flex_col()
            .id("example-content")
            .overflow_y_scroll()
            .gap_3()
            .child(
                div()
                    .id("host")
                    .border_1()
                    .px_2()
                    .cursor_pointer()
                    .child(format!("Host button ({})", self.clicks))
                    .on_click(cx.listener(|host, _, _, cx| {
                        host.clicks += 1;
                        cx.notify();
                    })),
            )
            .child(show(
                &self.panel,
                &self.surface,
                "producer-panel",
                move |message, _, cx| {
                    let _ = host.update(cx, |host, cx| {
                        println!("{message}");
                        if message.get("action").is_some() && !host.update.is_null() {
                            host.panel.apply(&host.update).unwrap();
                            cx.notify();
                        }
                    });
                },
            ))
            .children(Root::render_dialog_layer(window, cx))
    }
}

fn main() {
    Application::new()
        .with_assets(gpui_component_assets::Assets)
        .run(|cx| {
            gpui_component::init(cx);
            let input = std::env::args()
                .nth(1)
                .map(|path| std::fs::read_to_string(path).expect("read fixture"));
            let fixture: Value = serde_json::from_str(input.as_deref().unwrap_or(include_str!(
                "../../../../spec/fixtures/native-renderer.json"
            )))
            .unwrap();
            let mut panel = Panel::default();
            if let Some(base) = std::env::args().nth(2) {
                panel.set_base_url(&base).expect("valid media base URL");
            }
            for msg in fixture["initial"]
                .as_array()
                .or_else(|| fixture.as_array())
                .expect("fixture message array")
            {
                panel.apply(msg).unwrap();
            }
            cx.open_window(
                WindowOptions {
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("Omochi GPUI".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let surface = panel
                        .surface_ids()
                        .into_iter()
                        .next()
                        .expect("created surface");
                    let host = cx.new(|_| Host {
                        surface,
                        panel,
                        update: fixture["update"].clone(),
                        clicks: 0,
                    });
                    cx.new(|cx| Root::new(host, window, cx))
                },
            )
            .unwrap();
            cx.activate(true);
        });
}
