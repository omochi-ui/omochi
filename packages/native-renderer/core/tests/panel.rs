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
        json!({"version":"v0.9","deleteSurface":{"surfaceId":"main"}}).to_string(),
        json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/status","vale":"Done"}}).to_string(),
        json!({"version":"1.0","deleteSurface":{"surfaceId":"main","extra":true}}).to_string(),
        json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[]}}).to_string(),
        json!({"version":"1.0","action":{},"deleteSurface":{"surfaceId":"main"}}).to_string(),
        json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
            {"id":"run","component":"Button","child":"label","action":{"event":{"name":"guarded"}},
             "checks":[{"condition":"invalid","message":"Unavailable"}]}
        ]}}).to_string(),
        json!({"version":"v1.0","deleteSurface":{"surfaceId":"main"}}).to_string(),
        json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
            {"id":"status","component":"Text","text":"discarded"},
            {"id":"root","component":"Column","children":["root"]}
        ]}}).to_string(),
        json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/items/1000000","value":"x"}}).to_string(),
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
        .apply(&json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}))
        .unwrap();
    assert!(panel.items("main").is_empty());
    assert!(panel.action("main", "run").is_none());
}

#[test]
fn root_binding_survives_rejected_root_deletion() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    panel.apply(&fixture["initial"][0]).unwrap();
    let mut components = fixture["initial"][1].clone();
    let button = components["updateComponents"]["components"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|component| component["id"] == "run")
        .unwrap();
    button["action"]["event"]["context"] = json!({"root":{"@path":"/"}});
    panel.apply(&components).unwrap();
    assert_eq!(
        panel.action("main", "run").unwrap()["action"]["context"]["root"],
        json!({})
    );
    panel
        .apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/"}}))
        .unwrap_err();
    assert!(panel.can_activate("main", "run"));
}

#[test]
fn actions_never_share_other_surface_drafts() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    for message in fixture["initial"].as_array().unwrap() {
        panel.apply(message).unwrap();
    }
    let action = |panel: &Panel| panel.action("main", "run").unwrap();
    assert!(action(&panel).get("metadata").is_none());

    for id in ["settings", "draft"] {
        let mut create = fixture["initial"][0].clone();
        create["createSurface"]["surfaceId"] = id.into();
        create["createSurface"]["sendDataModel"] = true.into();
        panel.apply(&create).unwrap();
    }
    let apply_model = |panel: &mut Panel, body| {
        panel
            .apply(&json!({"version":"1.0","updateDataModel":body}))
            .unwrap();
    };
    apply_model(
        &mut panel,
        json!({"surfaceId":"draft","path":"/text","value":"new"}),
    );
    apply_model(
        &mut panel,
        json!({"surfaceId":"settings","path":"/theme","value":"light"}),
    );
    apply_model(
        &mut panel,
        json!({"surfaceId":"settings","path":"/theme","value":"dark"}),
    );
    assert!(action(&panel).get("metadata").is_none());
    panel
        .apply(&json!({"version":"1.0","deleteSurface":{"surfaceId":"settings"}}))
        .unwrap();
    apply_model(
        &mut panel,
        json!({"surfaceId":"draft","path":"/","value":{}}),
    );
    assert!(action(&panel).get("metadata").is_none());
    panel
        .apply(&json!({"version":"1.0","deleteSurface":{"surfaceId":"draft"}}))
        .unwrap();
    assert!(action(&panel).get("metadata").is_none());
}

#[test]
fn malformed_expressions_in_pending_components_reject_their_own_batch() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    for msg in fixture["initial"].as_array().unwrap() {
        panel.apply(msg).unwrap();
    }
    let batch = |components: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":components}});
    for malformed in [
        json!({"id":"pending","component":"Text","text":{"@path":"bad~2escape"}}),
        json!({"id":"pending","component":"Button","child":"later","action":{
            "event":{"name":"run","context":{"bad":{"@path":12}}}
        }}),
    ] {
        assert!(
            panel
                .apply(&batch(json!([
                    {"id":"status","component":"Text","text":"discarded"},
                    malformed
                ])))
                .is_err()
        );
        assert!(matches!(&panel.items("main")[0], Item::Text { text } if text == "Ready"));
        assert!(panel.can_activate("main", "run"));
    }
    panel
        .apply(&batch(json!([
            {"id":"root","component":"Column","children":["pending","later"]},
            {"id":"later","component":"Text","text":"Recovered"}
        ])))
        .unwrap();
    assert!(matches!(panel.items("main"), [Item::Text { text }] if text == "Recovered"));
}

#[test]
fn action_waits_for_references_and_preserves_explicit_null() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer-sdk.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    let button = "x616374696f6e3a72756e";
    for msg in &fixture["initial"].as_array().unwrap()[..2] {
        panel.apply(msg).unwrap();
    }
    assert!(!panel.can_activate("main", button));
    assert!(panel.action("main", button).is_none());

    panel.apply(&fixture["initial"][2]).unwrap();
    assert!(panel.can_activate("main", button));
    assert_eq!(
        panel.action("main", button).unwrap()["action"]["context"]["input"],
        "Done"
    );

    let mut update = json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/$local/next","value":null}});
    panel.apply(&update).unwrap();
    assert!(!panel.can_activate("main", button));
    assert!(panel.action("main", button).is_none());

    update["updateDataModel"]["path"] = json!("/$local");
    update["updateDataModel"]["value"] = json!({"next":null});
    panel.apply(&update).unwrap();
    assert!(panel.can_activate("main", button));
    assert_eq!(
        panel.action("main", button).unwrap()["action"]["context"],
        json!({"input": null})
    );
}

#[test]
fn text_binding_survives_components_arriving_before_the_model_change() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer-sdk.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    for msg in fixture["initial"].as_array().unwrap() {
        panel.apply(msg).unwrap();
    }
    let update = |value| json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/value","value":value}});
    panel.apply(&update(json!(12))).unwrap();
    panel
        .apply(
            &json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                {"id":"x737461747573","component":"Text","text":{"@path":"/value"}}
            ]}}),
        )
        .unwrap();
    assert!(matches!(&panel.items("main")[0], Item::Text {text} if text == "12"));
    panel.apply(&update(json!("Done"))).unwrap();
    assert!(matches!(&panel.items("main")[0], Item::Text {text} if text == "Done"));
}

#[test]
fn renders_forward_references_and_shared_children_in_display_order() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    panel.apply(&fixture["initial"][0]).unwrap();
    let batch = |components: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":components}});
    panel
        .apply(&batch(json!([
            {"id":"root","component":"Column","children":["first","run","second"]},
            {"id":"first","component":"Column","children":["status"]},
            {"id":"second","component":"Column","children":["status"]},
            {"id":"run","component":"Button","child":"label","action":{"event":{"name":"run"}}}
        ])))
        .unwrap();
    assert!(panel.items("main").is_empty());
    assert!(!panel.can_activate("main", "run"));
    panel
        .apply(&batch(
            json!([{"id":"status","component":"Text","text":"Ready"}]),
        ))
        .unwrap();
    assert!(
        matches!(panel.items("main"), [Item::Text { text: a }, Item::Text { text: b }] if a=="Ready" && b=="Ready")
    );
    panel
        .apply(&batch(
            json!([{"id":"label","component":"Text","text":"Run"}]),
        ))
        .unwrap();
    assert!(
        matches!(panel.items("main"), [Item::Text { .. }, Item::Button {label,..}, Item::Text { .. }] if label=="Run")
    );
    assert_eq!(
        panel.action("main", "run").unwrap()["action"]["name"],
        "run"
    );
}

#[test]
fn validates_component_fields_before_replacing_the_panel() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    for msg in fixture["initial"].as_array().unwrap() {
        panel.apply(msg).unwrap();
    }
    let batch = |components: Value| {
        json!({"version":"1.0","updateComponents":{
            "surfaceId":"main","components":components
        }})
    };
    let root = json!({"id":"root","component":"Column","children":["status","run"],
        "align":"stretch","justify":"spaceBetween"});
    let status = json!({"id":"status","component":"Text","text":{"@path":"/status"},
        "@metadata":{"extensions":{"omochiHeading":"h2"}},"weight":1.5,"@accessibility":{"description":{"@path":"/status"}}});
    let run = json!({"id":"run","component":"Button","child":"label",
        "action":{"event":{"name":"run"}},"variant":"primary","@checks":[],
        "@accessibility":{"label":"Run"}});
    panel.apply(&batch(json!([root, status, run]))).unwrap();
    assert!(
        matches!(panel.items("main"), [Item::Text { text }, Item::Button { label, .. }]
        if text == "Ready" && label == "Run")
    );

    for (base, property, invalid) in [
        (
            &run,
            "check",
            json!([{"condition":false,"message":"Unavailable"}]),
        ),
        (&run, "variant", json!(12)),
        (&status, "weight", json!("1")),
        (&status, "@accessibility", json!({"description":false})),
        (
            &status,
            "text",
            json!({"@path":"/status","unexpected":true}),
        ),
        (
            &run,
            "action",
            json!({"event":{"name":"run","context":{"value":{"@path":"/status","unexpected":true}}}}),
        ),
        (&root, "justify", json!("left")),
        (&root, "align", json!(null)),
        (&status, "weight", json!("1")),
        (&status, "variant", json!("heading")),
        (&status, "@accessibility", json!({"label":true})),
        (&status, "text", json!({"@path":"/status","extra":true})),
        (
            &run,
            "action",
            json!({"event":{"name":"run","context":{"x":{"@path":"/status","extra":true}}}}),
        ),
    ] {
        let mut component = base.clone();
        component[property] = invalid;
        // Even an invalid definition replaced again in its own batch rejects the batch.
        let msg = batch(json!([
            {"id":"status","component":"Text","text":"discarded"}, component, base
        ]));
        assert!(panel.apply(&msg).is_err(), "accepted {msg}");
        assert!(matches!(&panel.items("main")[0], Item::Text { text } if text == "Ready"));
        assert_eq!(
            panel.action("main", "run").unwrap()["action"]["name"],
            "run"
        );
    }
    panel.apply(&fixture["update"]).unwrap();
    assert!(matches!(&panel.items("main")[0], Item::Text { text } if text == "Done"));
}

#[test]
fn surface_order_and_repeated_deletes_match_snapshot_replay() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut panel = Panel::default();
    let create = |id: &str| {
        let mut msg = fixture["initial"][0].clone();
        msg["createSurface"]["surfaceId"] = json!(id);
        msg
    };
    for id in ["main", "aux", "last"] {
        panel.apply(&create(id)).unwrap();
    }
    assert_eq!(panel.surface_ids(), ["main", "aux", "last"]);
    assert!(
        panel
            .apply(&json!({"version":"1.0","deleteSurface":{"surfaceId":""}}))
            .is_err()
    );
    let delete = json!({"version":"1.0","deleteSurface":{"surfaceId":"aux"}});
    panel.apply(&delete).unwrap();
    panel.apply(&delete).unwrap();
    assert_eq!(panel.surface_ids(), ["main", "last"]);
    panel.apply(&create("aux")).unwrap();
    assert_eq!(panel.surface_ids(), ["main", "last", "aux"]);
}

#[test]
fn invalid_basic_theme_leaves_the_surface_id_available() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let mut create = fixture["initial"][0].clone();
    let mut panel = Panel::default();
    for invalid in [
        json!(null),
        json!({"primaryColor":1}),
        json!({"primaryColor":"#123"}),
        json!({"primaryColor":"#ffgg00"}),
        json!({"iconUrl":false}),
        json!({"iconUrl":"icons/logo.svg"}),
        json!({"iconUrl":"https://example.org/a b"}),
        json!({"agentDisplayName":null}),
    ] {
        create["createSurface"]["metadata"]["extensions"]["omochiTheme"] = invalid;
        assert!(panel.apply(&create).is_err(), "accepted {create}");
        assert!(panel.surface_ids().is_empty());
    }
    create["createSurface"]["metadata"]["extensions"]["omochiTheme"] = json!({
        "primaryColor":"#aBc012","iconUrl":"data:image/png;base64,AQID",
        "agentDisplayName":"Demo","customSetting":{"enabled":true}
    });
    panel.apply(&create).unwrap();
    for msg in &fixture["initial"].as_array().unwrap()[1..] {
        panel.apply(msg).unwrap();
    }
    assert!(matches!(&panel.items("main")[0], Item::Text { text } if text == "Ready"));
    assert!(panel.can_activate("main", "run"));
}

#[test]
fn shared_snapshot_replays_typed_replacements_into_a_new_panel() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/snapshot.json")).unwrap();
    let mut snapshot = omochi_ui::A2uiSnapshot::new();
    let mut live = Panel::default();
    for mut message in fixture["messages"].as_array().unwrap().iter().cloned() {
        if let Some(create) = message.get_mut("createSurface") {
            create["catalogId"] = json!(omochi_renderer_core::BASIC_CATALOG);
        } else if message.get("updateComponents").is_none() {
            continue;
        }
        if message.pointer("/createSurface/surfaceId") == Some(&json!("aux")) {
            continue;
        }
        snapshot.apply(&message).unwrap();
        live.apply(&message).unwrap();
    }
    let mut replay = Panel::default();
    for message in snapshot.messages() {
        replay.apply(&message).unwrap();
    }
    for panel in [live, replay] {
        let root = panel.tree("main").unwrap();
        assert_eq!(root.kind, "Text");
        assert_eq!(root.props["text"], "New");
        assert!(root.props.get("variant").is_none());
    }
}

#[test]
fn escaped_action_keys_and_bindings_are_distinct() {
    let mut case: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer.json"
    ))
    .unwrap();
    let input = json!({"@@path":"literal","path":"ordinary","call":"literal","@@@call":"double","nested":[{"@path":"/status"}]});
    case["initial"][1]["updateComponents"]["components"][2]["action"]["event"]["context"]["input"] =
        input;
    let mut panel = Panel::default();
    for msg in case["initial"].as_array().unwrap() {
        panel.apply(msg).unwrap();
    }
    assert_eq!(
        panel.action("main", "run").unwrap()["action"]["context"]["input"],
        json!({"@path":"literal","path":"ordinary","call":"literal","@@call":"double","nested":["Ready"]})
    );
}

#[test]
fn sdk_checks_accept_optional_messages_and_structured_results() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/catalog.json"
    ))
    .unwrap();
    let mut components = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|case| {
            case["root"]["component"] == "TextField"
                && case["root"]["props"].get("validationRegexp").is_some()
        })
        .unwrap()["expected"]
        .clone();
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":omochi_renderer_core::BASIC_CATALOG,"dataModel":{"name":"BAD","verdict":{"valid":false,"message":"details"}}}})).unwrap();
    let update = |nodes: &Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":nodes}});
    panel.apply(&update(&components)).unwrap();
    assert_eq!(panel.tree("main").unwrap().errors.len(), 1);
    components[0]["@checks"] = json!([{"condition":{"@path":"/verdict"},"message":"fallback"}]);
    panel.apply(&update(&components)).unwrap();
    assert_eq!(panel.tree("main").unwrap().errors, ["details"]);
    panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/verdict","value":{"valid":true}}})).unwrap();
    assert!(panel.tree("main").unwrap().errors.is_empty());
}
