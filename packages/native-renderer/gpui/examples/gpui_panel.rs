use gpui::{Application, Context, Render, Window, WindowOptions, div, prelude::*, rgb};
use omochi_renderer_gpui::{Panel, view};
use serde_json::Value;

struct Host {
    panel: Panel,
    update: Value,
    clicks: usize,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = cx.entity().downgrade();
        div()
            .size_full()
            .bg(rgb(0xffffff))
            .text_color(rgb(0x202020))
            .p_4()
            .flex()
            .flex_col()
            .items_start()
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
            .child(view(
                &self.panel,
                "main",
                "producer-panel",
                move |id, _, cx| {
                    let _ = host.update(cx, |host, cx| {
                        if let Some(action) = host.panel.action("main", id) {
                            println!("{action}");
                            host.panel.apply(&host.update).unwrap();
                            cx.notify();
                        }
                    });
                },
            ))
    }
}

fn main() {
    Application::new().run(|cx| {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/native-renderer.json"
        ))
        .unwrap();
        let mut panel = Panel::default();
        for msg in fixture["initial"].as_array().unwrap() {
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
            |_, cx| {
                cx.new(|_| Host {
                    panel,
                    update: fixture["update"].clone(),
                    clicks: 0,
                })
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
