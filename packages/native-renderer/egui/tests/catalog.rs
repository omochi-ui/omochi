use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use omochi_renderer_egui::{Panel, show};
use serde_json::Value;

struct Screen {
    ctx: Context,
    panel: Panel,
    labels: Vec<(String, Pos2)>,
    actions: Vec<Value>,
}
impl Screen {
    fn new() -> Self {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/native-renderer-1.0.json"
        ))
        .unwrap();
        let mut panel = Panel::default();
        for m in fixture["initial"].as_array().unwrap() {
            panel.apply(m).unwrap();
        }
        let mut screen = Self {
            ctx: Context::default(),
            panel,
            labels: Vec::new(),
            actions: Vec::new(),
        };
        for _ in 0..3 {
            screen.frame(vec![]);
        }
        screen
    }
    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 1000.))),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            self.actions.extend(show(ui, &self.panel, "main"))
        });
        output.textures_delta.clear();
        self.labels = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.job.text.clone(), t.visual_bounding_rect().center()))
                }
                _ => None,
            })
            .collect();
    }
    fn position(&self, label: &str) -> Pos2 {
        self.labels
            .iter()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("missing {label} in {:?}", self.labels))
            .1
    }
    fn pointer(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    fn click(&mut self, label: &str) {
        let pos = self.position(label);
        self.pointer(pos, true);
        self.pointer(pos, false);
        self.frame(vec![]);
    }
    fn has(&self, label: &str) -> bool {
        self.labels.iter().any(|(s, _)| s == label)
    }
}
#[test]
fn accesskit_inherits_hidden_and_updates_live_regions() {
    use egui::accesskit::Live;
    use serde_json::json;
    let mut screen = Screen::new();
    screen.ctx.enable_accesskit();
    for (hidden, mode, expected) in [
        (true, "polite", None),
        (false, "polite", Some(Live::Polite)),
        (false, "assertive", Some(Live::Assertive)),
        (false, "off", Some(Live::Off)),
    ] {
        screen
            .panel
            .apply(&json!({"version":"1.0","updateComponents":{
                "surfaceId":"main","components":[
                    {"id":"root","component":"Column","children":["status"],
                        "@accessibility":{"label":"Group","hidden":hidden,"live":mode}},
                    {"id":"status","component":"Text","text":"Ready",
                        "@accessibility":{"label":"Status","hidden":false}}
                ]
            }}))
            .unwrap();
        let mut output = screen.ctx.run_ui(Default::default(), |ui| {
            show(ui, &screen.panel, "main");
        });
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.unwrap();
        for name in ["Group", "Status"] {
            let mut nodes = update
                .nodes
                .iter()
                .map(|(_, node)| node)
                .filter(|node| node.label() == Some(name))
                .peekable();
            assert!(nodes.peek().is_some(), "{name}");
            for node in nodes {
                assert_eq!(node.is_hidden(), hidden, "{name}");
                assert_eq!(node.live(), expected, "{name}");
            }
        }
    }
}

#[test]
fn button_keeps_hidden_caption_visible_without_using_it_as_an_accesskit_label() {
    use serde_json::json;
    let mut screen = Screen::new();
    screen.ctx.enable_accesskit();
    for (hidden, attributes, expected) in [
        (true, json!({}), None),
        (true, json!({"label":"Save"}), Some("Save")),
        (false, json!({}), Some("補足")),
    ] {
        screen
            .panel
            .apply(&json!({"version":"1.0","updateComponents":{
                "surfaceId":"main","components":[
                    {"id":"root","component":"Button","child":"aux","@accessibility":attributes,
                     "action":{"event":{"name":"send"}}},
                    {"id":"aux","component":"Text","text":"補足","@accessibility":{"hidden":hidden}}
                ]
            }}))
            .unwrap();
        let mut output = screen.ctx.run_ui(Default::default(), |ui| {
            show(ui, &screen.panel, "main");
        });
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "補足")
        }));
        let update = output.platform_output.accesskit_update.unwrap();
        let (_, button) = update
            .nodes
            .iter()
            .find(|(_, node)| node.role() == egui::Role::Button)
            .unwrap();
        assert!(!button.is_hidden());
        assert_eq!(button.label(), expected);
        if hidden {
            assert!(
                update
                    .nodes
                    .iter()
                    .all(|(_, node)| node.label() != Some("補足") && node.value() != Some("補足"))
            );
        }
    }
}

#[test]
fn edit_a_template_row_then_switch_tabs_and_open_modal() {
    let mut s = Screen::new();
    s.click("Aki");
    let modifiers = Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    s.frame(vec![
        Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        },
        Event::Text("Miki".into()),
    ]);
    s.frame(vec![]);
    assert!(s.has("Name: Miki"));
    s.panel
        .apply(&serde_json::json!({"version":"1.0","updateDataModel":{
            "surfaceId":"main","path":"/other/0","value":"first"
        }}))
        .unwrap();
    s.frame(vec![]);
    s.frame(vec![Event::Text("!".into())]);
    s.frame(vec![]);
    assert!(s.has("Name: Miki!"));
    s.click("Subscribe");
    s.click("Email");
    s.click("Save");
    let action = s.actions.pop().unwrap();
    assert_eq!(action["action"]["context"]["contact"]["name"], "Miki!");
    assert_eq!(
        action["action"]["context"]["contact"]["channels"][0],
        "mail"
    );
    assert_eq!(action["action"]["context"]["contact"]["subscribed"], true);
    assert!(action.get("metadata").is_none());
    s.panel.apply(&serde_json::json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"choices","component":"ChoicePicker","label":"Channels","variant":"multipleSelection",
         "displayStyle":"chips","filterable":true,"value":{"@path":"channels"},"options":[{"label":"Phone","value":"phone"}]}
    ]}})).unwrap();
    s.frame(vec![]);
    s.click("Save");
    assert!(s.actions.is_empty());
    s.click("Phone");
    s.click("Save");
    assert_eq!(
        s.actions.pop().unwrap()["action"]["context"]["contact"]["channels"],
        serde_json::json!(["phone"])
    );
    s.click("Media");
    assert!(!s.has("Name: Miki!"));
    let previous = s.panel.tree("main").unwrap();
    s.panel
        .apply(&serde_json::json!({"version":"1.0","updateDataModel":{
            "surfaceId":"main","path":"/other/0","value":"new"
        }}))
        .unwrap();
    let current = s.panel.tree("main").unwrap();
    assert_ne!(previous.key, current.key);
    assert_eq!(previous.view_key(), current.view_key());
    s.frame(vec![]);
    assert!(!s.has("Name: Miki!"));
    s.click("Details");
    assert!(s.has("Close"));
    s.click("Close");
    assert!(!s.has("Close"));
    assert!(s.actions.is_empty(), "modal trigger emitted an action");
}

#[test]
fn theme_identity_appears_before_the_first_component_batch() {
    let url = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='24'%20height='24'%3E%3Crect%20width='24'%20height='24'%20fill='red'/%3E%3C/svg%3E";
    for (theme, name, icon) in [
        (
            serde_json::json!({"agentDisplayName":"Directory agent"}),
            true,
            false,
        ),
        (serde_json::json!({"iconUrl":url}), false, true),
        (
            serde_json::json!({"agentDisplayName":"Directory agent","iconUrl":url}),
            true,
            true,
        ),
    ] {
        let mut panel = Panel::default();
        panel.apply(&serde_json::json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json","metadata":{"extensions":{"omochiTheme":theme}}}})).unwrap();
        let ctx = Context::default();
        let start = std::time::Instant::now();
        loop {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                show(ui, &panel, "main");
            });
            assert_eq!(output.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.job.text=="Directory agent")),name);
            // A decoded icon has a texture distinct from egui's font atlas.
            let has_image=ctx.tessellate(output.shapes,output.pixels_per_point).iter().any(|p|
                matches!(&p.primitive,egui::epaint::Primitive::Mesh(m) if m.texture_id!=egui::TextureId::default())
            );
            output.textures_delta.clear();
            if has_image == icon {
                break;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(3),
                "theme icon never reached the screen"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[test]
fn formatted_button_renders_the_visible_markdown_label() {
    let mut s = Screen::new();
    s.panel.apply(&serde_json::json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Button","child":"caption","action":{"event":{"name":"confirm"}}},
        {"id":"caption","component":"Text","text":"**日 *月*** and `code`"}
    ]}})).unwrap();
    s.frame(vec![]);
    s.click("日 月 and code");
    assert_eq!(s.actions.last().unwrap()["action"]["name"], "confirm");
}

#[test]
fn bold_adds_ink_only_to_emphasized_glyphs_with_the_default_font() {
    let mut s = Screen::new();
    s.panel.apply(&serde_json::json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Text","text":"one **two** three"}
    ]}})).unwrap();
    let mut output = s.ctx.run_ui(Default::default(), |ui| {
        show(ui, &s.panel, "main");
    });
    output.textures_delta.clear();
    let ink: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "one two three" => {
                Some((text.pos, text.galley.num_indices))
            }
            _ => None,
        })
        .collect();
    assert_eq!(ink.len(), 2);
    assert!(ink[1].0.x > ink[0].0.x);
    assert_eq!(ink[1].1, 3 * 6);
    assert!(ink[0].1 > ink[1].1);
}

#[test]
fn formatted_primary_button_keeps_contrasting_ink_on_a_light_accent() {
    let mut panel = Panel::default();
    panel.apply(&serde_json::json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json","metadata":{"extensions":{"omochiTheme":{"primaryColor":"#ffffff"}}}}})).unwrap();
    panel.apply(&serde_json::json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Button","child":"text","variant":"primary","action":{"event":{"name":"save"}}},
        {"id":"text","component":"Text","text":"**Save** `now`"}
    ]}})).unwrap();
    let ctx = Context::default();
    ctx.set_visuals(egui::Visuals::dark());
    let mut output = ctx.run_ui(Default::default(), |ui| {
        show(ui, &panel, "main");
    });
    output.textures_delta.clear();
    let label = output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            egui::Shape::Text(t) if t.galley.job.text == "Save now" => Some(&t.galley.job),
            _ => None,
        })
        .unwrap();
    assert!(
        label
            .sections
            .iter()
            .all(|s| s.format.color == egui::Color32::BLACK)
    );
    assert!(label.sections.last().unwrap().format.background.intensity() > 0.6);
}

#[test]
fn calendar_edits_keep_lowercase_utc_and_fractional_seconds() {
    let mut s = Screen::new();
    s.panel.apply(&serde_json::json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"DateTimeInput","enableDate":true,"enableTime":true,
        "value":{"@path":"/clock"},"max":"15:30:00Z"}
    ]}})).unwrap();
    s.panel
        .apply(&serde_json::json!({"version":"1.0","updateDataModel":{
            "surfaceId":"main","path":"/clock","value":"2026-12-21t14:20:35.1234z"
        }}))
        .unwrap();
    s.frame(vec![]);
    s.click("21");
    s.frame(vec![Event::Text("22".into())]);
    assert_eq!(
        s.panel.tree("main").unwrap().props["value"],
        "2026-12-22T14:20:35.1234z"
    );
}

#[test]
fn set_empty_time_clamps_to_minute_precision_minimum() {
    let mut s = Screen::new();
    // The data model may supply a local time without a zone or seconds.
    s.panel
        .apply(&serde_json::json!({"version":"1.0","updateDataModel":{
            "surfaceId":"main","path":"/start","value":"09:30"
        }}))
        .unwrap();
    s.panel.apply(&serde_json::json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"DateTimeInput","label":"Time","value":{"@path":"/time"},"enableTime":true,"min":{"@path":"/start"}}
    ]}})).unwrap();
    s.frame(vec![]);
    s.click("Set");
    assert_eq!(s.panel.tree("main").unwrap().props["value"], "09:30");
}

#[test]
fn a_press_cannot_activate_a_replacement_button() {
    use serde_json::json;
    let button = |name: &str| {
        json!({"version":"1.0","updateComponents":{
            "surfaceId":"main","components":[
                {"id":"root","component":"Column","children":["identity","save"]},
                {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/items/0/id"}},
                {"id":"save","component":"Button","child":"caption","action":{"event":{"name":name,"context":{"input":{"@path":"/items/0"}}}}},
                {"id":"caption","component":"Text","text":name}
            ]
        }})
    };
    for (replace_action, temporary_id) in [(true, false), (false, false), (false, true)] {
        let mut s = Screen::new();
        let update = |path: &str, value: serde_json::Value| json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":path,"value":value}});
        s.panel
            .apply(&update("/items", json!([{"id":"A"}])))
            .unwrap();
        s.panel.apply(&button("Save")).unwrap();
        if temporary_id {
            s.panel.edit("main", "identity", json!("B")).unwrap();
        }
        s.frame(vec![]);
        s.frame(vec![]);
        let pos = s.position("Save");
        s.pointer(pos, true);
        let (change, label) = if replace_action {
            (button("Archive"), "Archive")
        } else {
            (
                update("/items/0/id", json!(if temporary_id { "A" } else { "B" })),
                "Save",
            )
        };
        s.panel.apply(&change).unwrap();
        s.frame(vec![]);
        if !replace_action {
            assert_eq!(s.position("Save"), pos);
        }
        s.pointer(pos, false);
        assert!(s.actions.is_empty());
        s.click(label);
        assert_eq!(s.actions.len(), 1);
        assert_eq!(s.actions[0]["action"]["name"], label);
    }
}
