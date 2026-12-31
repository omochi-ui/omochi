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
fn off_grid_slider_keeps_the_bound_value_until_edited() {
    let ctx = Context::default();
    let mut panel = Panel::default();
    let slider = |steps| {
        json!({
            "id":"slider","component":"Slider","max":100,"steps":steps,"value":{"@path":"/amount"}
        })
    };
    panel
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main", "catalogId":omochi_renderer_core::BASIC_CATALOG,
            "components":[
                {"id":"root","component":"Column","children":["slider","send"]},
                slider(4),
                {"id":"send","component":"Button","child":"label","action":{"event":{
                    "name":"save","context":{"amount":{"@path":"/amount"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ],"dataModel":{"amount":30}
        }}))
        .unwrap();
    let amount = |panel: &Panel| {
        panel.action("main", "send").unwrap()["action"]["context"]["amount"]
            .as_f64()
            .unwrap()
    };
    for _ in 0..2 {
        frame(&ctx, &panel, None);
        assert_eq!(amount(&panel), 30.);
    }
    panel
        .apply(&json!({"version":"1.0","updateComponents":{
            "surfaceId":"main","components":[slider(5)]
        }}))
        .unwrap();
    frame(&ctx, &panel, None);
    assert_eq!(amount(&panel), 30.);
    for _ in 0..2 {
        frame(&ctx, &panel, Some(Key::Tab));
    }
    frame(&ctx, &panel, None);
    assert_eq!(amount(&panel), 30.);
    frame(&ctx, &panel, Some(Key::ArrowRight));
    assert_eq!(amount(&panel), 60.);

    // Switching to a continuous range must leave the old draft visible
    // until the user explicitly selects the new upper bound.
    let mut continuous = slider(5);
    continuous.as_object_mut().unwrap().remove("steps");
    continuous["max"] = json!(50);
    panel
        .apply(&json!({"version":"1.0","updateComponents":{
            "surfaceId":"main","components":[continuous]
        }}))
        .unwrap();
    frame(&ctx, &panel, None);
    assert!(!panel.can_activate("main", "send"));
    frame(&ctx, &panel, Some(Key::ArrowRight));
    assert_eq!(amount(&panel), 50.);
}

#[test]
fn slider_keyboard_edits_follow_current_divisions() {
    let ctx = Context::default();
    let mut panel = Panel::default();
    let slider = |steps| {
        json!({
            "id":"root","component":"Slider","min":1,"max":11,"value":3,"steps":steps
        })
    };
    panel
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main", "catalogId":omochi_renderer_core::BASIC_CATALOG,
            "components":[slider(5)]
        }}))
        .unwrap();
    frame(&ctx, &panel, None);
    for _ in 0..2 {
        frame(&ctx, &panel, Some(Key::Tab));
    }
    frame(&ctx, &panel, None);
    let focused = ctx.memory(|m| m.focused());
    frame(&ctx, &panel, Some(Key::ArrowRight));
    assert_eq!(
        panel.tree("main").unwrap().props["value"].as_f64(),
        Some(5.)
    );
    panel
        .apply(&json!({"version":"1.0","updateComponents":{
            "surfaceId":"main", "components":[slider(10)]
        }}))
        .unwrap();
    frame(&ctx, &panel, None);
    assert_eq!(focused, ctx.memory(|m| m.focused()));
    frame(&ctx, &panel, Some(Key::ArrowRight));
    assert_eq!(
        panel.tree("main").unwrap().props["value"].as_f64(),
        Some(4.)
    );
    for (min, max, value, steps, expected) in [
        (-1., 0.1, -0.12, 5, 0.1),
        (-1e308, 1e308, 0., 2, 1e308),
        (0., 0.001, 0., 5, 0.0002),
    ] {
        panel
            .apply(&json!({"version":"1.0","updateComponents":{
                "surfaceId":"main", "components":[{
                    "id":"root","component":"Slider","min":min,"max":max,"value":value,"steps":steps
                }]
            }}))
            .unwrap();
        frame(&ctx, &panel, None);
        frame(&ctx, &panel, Some(Key::ArrowRight));
        assert_eq!(
            panel.tree("main").unwrap().props["value"].as_f64(),
            Some(expected)
        );
    }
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
        json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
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
