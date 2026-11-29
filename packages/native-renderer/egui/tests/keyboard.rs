use egui::{Context, Event, Key, RawInput};
use omochi_renderer_egui::{Panel, show};
use serde_json::{Value, json};

fn frame(ctx: &Context, panel: &Panel, key: Option<Key>) -> Vec<String> {
    let mut input = RawInput::default();
    if let Some(key) = key {
        for pressed in [true, false] {
            input.events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            });
        }
    }
    let mut activations = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        if ui.button("Before").clicked() {
            activations.push("before".into());
        }
        for mount in ["left", "right"] {
            for action in show(ui, panel, "main") {
                let id = action["action"]["sourceComponentId"].as_str().unwrap();
                activations.push(format!("{mount}/{id}"));
            }
        }
        if ui.button("After").clicked() {
            activations.push("after".into());
        }
    });
    output.textures_delta.clear();
    activations
}

#[test]
fn streamed_rows_preserve_focus_across_repeated_buttons_and_panel_mounts() {
    let ctx = Context::default();
    let mut panel = Panel::default();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    for message in fixture["initial"].as_array().unwrap() {
        panel.apply(message).unwrap();
    }
    let children = |ids: &[&str]| {
        json!({"version":"v0.9","updateComponents":{"surfaceId":"main","components":[
            {"id":"root","component":"Column","children":ids}
        ]}})
    };
    panel.apply(&children(&["run", "run"])).unwrap();
    assert!(frame(&ctx, &panel, None).is_empty());
    assert!(frame(&ctx, &panel, Some(Key::Tab)).is_empty());
    assert_eq!(frame(&ctx, &panel, Some(Key::Space)), ["before"]);

    for mount in ["left", "right"] {
        assert!(frame(&ctx, &panel, Some(Key::Tab)).is_empty());
        let first = ctx.memory(|m| m.focused()).unwrap();
        assert_eq!(
            frame(&ctx, &panel, Some(Key::Space)),
            [format!("{mount}/run")]
        );
        assert!(frame(&ctx, &panel, Some(Key::Tab)).is_empty());
        let second = ctx.memory(|m| m.focused()).unwrap();
        assert_ne!(first, second);
        if mount == "left" {
            panel.apply(&children(&["status", "run", "run"])).unwrap();
            assert!(frame(&ctx, &panel, None).is_empty());
            assert_eq!(ctx.memory(|m| m.focused()), Some(second));
        }
        assert_eq!(
            frame(&ctx, &panel, Some(Key::Space)),
            [format!("{mount}/run")]
        );
    }
    assert!(frame(&ctx, &panel, Some(Key::Tab)).is_empty());
    assert_eq!(frame(&ctx, &panel, Some(Key::Space)), ["after"]);
}
