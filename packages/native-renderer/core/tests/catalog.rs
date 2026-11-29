use omochi_renderer_core::{BASIC_CATALOG, Node, Panel};
use serde_json::{Value, json};
use std::collections::HashSet;

fn fixture() -> Panel {
    let mut p = Panel::default();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer-v0.9.1.json"
    ))
    .unwrap();
    for msg in fixture["initial"].as_array().unwrap() {
        p.apply(msg).unwrap();
    }
    p
}
fn nodes(root: &Node) -> Vec<&Node> {
    let mut result = vec![root];
    for child in &root.children {
        result.extend(nodes(child));
    }
    result
}
#[test]
fn catalog_instances_edit_validate_and_dispatch_in_their_own_scope() {
    let mut panel = fixture();
    let handle = panel.handle();
    let root = panel.tree("main").unwrap();
    let all = nodes(&root);
    assert_eq!(
        all.iter()
            .map(|n| n.kind.as_str())
            .collect::<HashSet<_>>()
            .len(),
        18
    );
    let key = |id: &str| {
        all.iter()
            .filter(|n| n.id == id)
            .nth(1)
            .unwrap()
            .key
            .as_str()
    };
    assert!(handle.activate("main", "save").is_err());
    for (kind, value) in [
        ("name", json!("Mio")),
        ("choices", json!(["phone"])),
        ("opt", json!(true)),
        ("slider", json!(0.75)),
        ("date", json!("2026-02-28")),
    ] {
        handle.edit("main", key(kind), value).unwrap();
    }
    for (kind, invalid) in [
        ("choices", json!(["unknown"])),
        ("slider", json!(2)),
        ("date", json!("2026-02-30")),
    ] {
        assert!(handle.edit("main", key(kind), invalid).is_err());
    }
    let action = panel.activate("main", key("save")).unwrap().unwrap();
    let models = &action["metadata"]["a2uiClientDataModel"]["surfaces"]["main"]["users"];
    assert_eq!(models[0]["name"], "Aki");
    assert_eq!(
        models[1],
        json!({"name":"Mio","channels":["phone"],"subscribed":true,"volume":0.75,"date":"2026-02-28"})
    );
    assert_eq!(action["action"]["context"]["contact"], models[1]);
    assert_eq!(action["version"], "v0.9.1");
    assert_eq!(action["action"]["sourceComponentId"], "save");
    handle.edit("main", key("name"), json!("")).unwrap();
    assert!(handle.activate("main", key("save")).is_err());
    let updated = panel.tree("main").unwrap();
    let updated = nodes(&updated);
    assert_eq!(
        updated
            .iter()
            .find(|n| n.key == key("name"))
            .unwrap()
            .errors,
        ["Enter a name"]
    );
    assert!(
        updated
            .iter()
            .find(|n| n.key == key("name"))
            .unwrap()
            .enabled
    );
    assert_eq!(
        updated
            .iter()
            .find(|n| n.key == key("label"))
            .unwrap()
            .props["text"],
        "Name: "
    );
    panel
        .apply(&json!({"version":"v0.9.1","deleteSurface":{"surfaceId":"main"}}))
        .unwrap();
    panel.apply(&json!({"version":"v0.9.1","createSurface":{"surfaceId":"main","catalogId":BASIC_CATALOG}})).unwrap();
    assert!(handle.edit("main", key("name"), json!("stale")).is_err());
    assert_eq!(
        Panel::capabilities()["v0.9.1"]["supportedCatalogIds"][0],
        BASIC_CATALOG
    );
}
#[test]
fn evaluates_catalog_functions_with_locale_and_nested_interpolation() {
    let mut panel = fixture();
    panel.set_locale("en-US").unwrap();
    let expr = |name: &str, args: Value| json!({"call":name,"args":args});
    let context = json!({
        "required":expr("required",json!({"value":false})),
        "regex":expr("regex",json!({"value":"aa","pattern":"^(a)\\1$"})),
        "email":expr("email",json!({"value":"sue@example.com"})),
        "length":expr("length",json!({"value":"あい","min":2,"max":2})),
        "numeric":expr("numeric",json!({"value":1.5,"max":2})),
        "and":expr("and",json!({"values":[true,true]})),
        "or":expr("or",json!({"values":[false,true]})),
        "not":expr("not",json!({"value":false})),
        "number":expr("formatNumber",json!({"value":12345.675,"decimals":2,"grouping":false})),
        "money":expr("formatCurrency",json!({"value":12345,"currency":"USD","decimals":3})),
        "day":expr("formatDate",json!({"value":"2026-01-16","format":"EEEE, dd MMM yyyy"})),
        "plural":expr("pluralize",json!({"value":2,"one":"item","other":"items"})),
        "string":expr("formatString",json!({"value":r"\${literal} ${formatNumber(value:${/users/0/volume}, decimals:2)} ${/users/1/name}"})),
    });
    let definitions = json!({"version":"v0.9.1","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Button","child":"saveLabel","action":{"event":{"name":"test","context":context}}}]}});
    panel.apply(&definitions).unwrap();
    let action = panel.activate("main", "root").unwrap().unwrap();
    let c = &action["action"]["context"];
    for key in [
        "required", "regex", "email", "length", "numeric", "and", "or", "not",
    ] {
        assert_eq!(c[key], true, "{key}");
    }
    assert_eq!(c["number"], "12345.68");
    assert_eq!(c["money"], "$12,345.000");
    assert_eq!(c["day"], "Friday, 16 Jan 2026");
    assert_eq!(c["plural"], "items");
    assert_eq!(c["string"], "${literal} 0.50 Ren");
    panel.set_locale("fr-FR").unwrap();
    let c = panel.action("main", "root").unwrap();
    assert_eq!(c["action"]["context"]["day"], "vendredi, 16 janv. 2026");
}
#[test]
fn urls_require_explicit_interaction_and_a_host_for_relative_paths() {
    let mut p = fixture();
    p.set_base_url("https://example.org/app/").unwrap();
    for (url, expected) in [
        ("assets/a.png", Some("https://example.org/app/assets/a.png")),
        ("javascript:alert(1)", None),
        ("/\t/other.example", None),
        ("https:bad", None),
        ("https:///bad", None),
        (" file:///etc/hosts ", None),
    ] {
        p.apply(&json!({"version":"v0.9.1","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Image","url":url}]}})).unwrap();
        assert_eq!(p.tree("main").unwrap().props["url"].as_str(), expected);
    }
    let button = |url: &str| json!({"version":"v0.9.1","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Button","child":"saveLabel","action":{"functionCall":{"call":"openUrl","args":{"url":url}}}}]}});
    p.apply(&button("docs/index.html")).unwrap();
    assert!(p.can_activate("main", "root"));
    p.apply(&button("file:///private")).unwrap();
    assert!(!p.can_activate("main", "root"));
    assert!(p.activate("main", "root").is_err());
}

#[test]
fn validation_feedback_carries_the_component_path_version_and_current_models() {
    let mut panel = fixture();
    let message = json!({"version":"v0.9.1","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Row","children":[]},{"id":"bad","component":"Unknown"}
    ]}});
    let error = panel.apply_with_feedback(&message).unwrap_err();
    assert_eq!(error["version"], "v0.9.1");
    assert_eq!(error["error"]["code"], "VALIDATION_FAILED");
    assert_eq!(error["error"]["path"], "/components/1/component");
    assert_eq!(
        error["metadata"]["a2uiClientDataModel"]["surfaces"]["main"]["users"][0]["name"],
        "Aki"
    );
    assert_eq!(panel.tree("main").unwrap().kind, "Column");
}
