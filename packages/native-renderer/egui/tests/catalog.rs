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
            "../../../../spec/fixtures/native-renderer-v0.9.1.json"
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
    fn click(&mut self, label: &str) {
        let pos = self
            .labels
            .iter()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("missing {label} in {:?}", self.labels))
            .1;
        for pressed in [true, false] {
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
        self.frame(vec![]);
    }
    fn has(&self, label: &str) -> bool {
        self.labels.iter().any(|(s, _)| s == label)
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
    s.click("Subscribe");
    s.click("Email");
    s.click("Save");
    let action = s.actions.pop().unwrap();
    assert_eq!(action["action"]["context"]["contact"]["name"], "Miki");
    assert_eq!(
        action["action"]["context"]["contact"]["channels"][0],
        "mail"
    );
    assert_eq!(action["action"]["context"]["contact"]["subscribed"], true);
    assert_eq!(
        action["metadata"]["a2uiClientDataModel"]["surfaces"]["main"]["users"][1]["name"],
        "Ren"
    );
    s.click("Media");
    assert!(!s.has("Name: Miki"));
    s.click("Details");
    assert!(s.has("Close"));
    s.click("Close");
    assert!(!s.has("Close"));
    assert!(s.actions.is_empty(), "modal trigger emitted an action");
}
