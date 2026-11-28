use chrono::DateTime;
use omochi_renderer_core::{Item, Panel};
use serde_json::{Value, json};

#[test]
fn shared_fixture_and_recovery() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    for message in fixture["initial"].as_array().unwrap() {
        panel.apply_json(&message.to_string()).unwrap();
    }
    assert_eq!(panel.surface_ids(), ["main"]);
    for invalid in [
        "{broken".to_owned(),
        json!({"version":"v1.0","deleteSurface":{"surfaceId":"main"}}).to_string(),
        json!({"version":"v0.9","updateComponents":{"surfaceId":"main","components":[
            {"id":"status","component":"Text","text":"discarded"},
            {"id":"root","component":"Column","children":["root"]}
        ]}}).to_string(),
        json!({"version":"v0.9","updateDataModel":{"surfaceId":"main","path":"/1000000","value":"x"}}).to_string(),
    ] {
        assert!(panel.apply_json(&invalid).is_err());
        assert!(matches!(panel.items("main"),[Item::Text{text},Item::Button{id,label}]
            if text=="Ready" && id=="run" && label=="Run"));
        let mut action=panel.action("main","run").unwrap();
        DateTime::parse_from_rfc3339(action["action"]["timestamp"].as_str().unwrap()).unwrap();
        action["action"]["timestamp"]=fixture["action"]["action"]["timestamp"].clone();
        assert_eq!(action,fixture["action"]);
    }
    panel.apply(&fixture["update"]).unwrap();
    assert!(matches!(&panel.items("main")[0],Item::Text{text} if text=="Done"));
    panel
        .apply(&json!({"version":"v0.9","deleteSurface":{"surfaceId":"main"}}))
        .unwrap();
    assert!(panel.items("main").is_empty());
    assert!(panel.action("main", "run").is_none());
}
