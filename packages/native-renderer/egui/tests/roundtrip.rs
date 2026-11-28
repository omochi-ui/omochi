#[path = "../examples/support/sdk.rs"]
mod sdk;
use egui::{Event, PointerButton, Pos2};
use omochi_renderer_egui::{Panel, show};
use serde_json::{Value, json};

fn frame(
    ctx: &egui::Context,
    panel: &Panel,
    events: Vec<Event>,
) -> (Vec<(String, Pos2)>, Vec<Value>) {
    let mut actions = Vec::new();
    let mut output = ctx.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| {
            actions.extend(show(ui, panel, "main"));
        },
    );
    output.textures_delta.clear();
    let labels = output
        .shapes
        .iter()
        .filter_map(|s| {
            if let egui::Shape::Text(text) = &s.shape {
                Some((
                    text.galley.job.text.clone(),
                    text.visual_bounding_rect().center(),
                ))
            } else {
                None
            }
        })
        .collect();
    (labels, actions)
}

#[test]
fn one_egui_click_roundtrips_through_the_rust_sdk() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut app = sdk::app().unwrap();
    let initial = executor.block_on(app.render("main")).unwrap();
    let mut panel = Panel::default();
    let (model, components) = initial.split_last().unwrap();
    assert!(model.get("updateDataModel").is_some());
    for m in components {
        panel.apply(m).unwrap();
    }
    let ctx = egui::Context::default();
    let (labels, actions) = frame(&ctx, &panel, vec![]);
    assert!(actions.is_empty());
    assert!(labels.iter().any(|(s, _)| s == "Ready"));
    let pos = labels.iter().find(|(s, _)| s == "Run").unwrap().1;
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    assert!(
        frame(&ctx, &panel, vec![Event::PointerMoved(pos), button(true)])
            .1
            .is_empty()
    );
    assert!(frame(&ctx, &panel, vec![button(false)]).1.is_empty());

    panel.apply(model).unwrap();
    assert!(frame(&ctx, &panel, vec![]).1.is_empty());
    assert!(frame(&ctx, &panel, vec![button(true)]).1.is_empty());
    let (_, mut actions) = frame(&ctx, &panel, vec![button(false)]);
    assert_eq!(actions.len(), 1);
    let action = actions.remove(0);
    let updates = executor.block_on(app.handle(action.clone())).unwrap();
    for m in &updates {
        panel.apply(m).unwrap();
    }
    let (labels, actions) = frame(&ctx, &panel, vec![]);
    assert!(labels.iter().any(|(s, _)| s == "Done"));
    assert!(actions.is_empty());
    let mut fixed_action = action;
    fixed_action["action"]["timestamp"] = json!("2026-08-12T00:00:00.000Z");
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer-sdk.json"
    ))
    .unwrap();
    assert_eq!(
        json!({"initial":initial,"action":fixed_action,"updates":updates}),
        fixture
    );
}
