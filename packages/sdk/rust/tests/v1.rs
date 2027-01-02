use omochi_ui::{Declaration, Reconciler, WireVersion};
use serde_json::{Value, json};
#[test]
fn literal_button_action() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut declaration: Declaration =
        serde_json::from_value(basic["declaration"].clone()).unwrap();
    declaration.root = serde_json::from_value(basic["literalButton"].clone()).unwrap();
    declaration.catalog_id = "urn:custom".into();
    let mut sites = omochi_ui::CatalogSites::new();
    sites.insert("Button", &[("action", "literal"), ("child", "child")]);
    let messages = Reconciler::with_version([], WireVersion::V1)
        .render_with_sites(declaration, &sites)
        .unwrap();
    assert_eq!(
        messages[1]["updateComponents"]["components"][1]["action"],
        basic["literalButton"]["props"]["action"]
    );
}

#[test]
fn catalog_sites() {
    use omochi_ui::{ComponentProps, JsonObject, Ui};
    struct Badge(JsonObject);
    impl ComponentProps for Badge {
        const NAME: &'static str = "Badge";
        const WIRE_SITES: &'static [(&'static str, &'static str)] = &[
            ("catalogId", "literal"),
            ("metadata", "literal"),
            ("targets.*", "child"),
            ("accessibility", "literal"),
            ("accessibility.label", "child"),
            ("checks", "literal"),
            ("@checks.*.condition", "expression"),
            ("panels.*.child", "child"),
            ("panels.*.title", "expression"),
            ("action.event.context", "fields"),
            ("children", "children"),
            ("dynamic", "expression"),
            ("binding", "binding"),
            ("nullableBinding", "nullable-binding"),
            ("wrapped", "expression"),
            ("wrapped.args.query", "binding"),
        ];
        fn into_props(self) -> JsonObject {
            self.0
        }
    }
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let custom = &basic["custom"];
    let build_ui = || {
        let mut ui = Ui::new("main", "urn:test:catalog");
        ui.text_with(
            "A",
            omochi_ui::TextOptions {
                key: Some("a".into()),
                ..Default::default()
            },
        )
        .unwrap();
        ui.component("b", Badge(custom["props"].as_object().unwrap().clone()))
            .unwrap();
        ui
    };
    let mut malformed = Ui::new("main", "urn:test:catalog");
    malformed
        .component(
            "b",
            Badge(
                json!({"binding":{"path":"/title","extra":true}})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        )
        .unwrap();
    assert!(
        malformed
            .render(&mut Reconciler::with_version([], WireVersion::V1))
            .is_err()
    );
    let messages = build_ui()
        .render(&mut Reconciler::with_version([], WireVersion::V1))
        .unwrap();
    let (declaration, sites) = build_ui().build_with_sites();
    let mut reconciler = Reconciler::with_version(
        [omochi_ui::MERGE_OBJECTS_CAPABILITY.into()],
        WireVersion::V1,
    );
    assert_eq!(
        reconciler
            .render_with_sites(declaration.clone(), &sites)
            .unwrap(),
        messages
    );
    for props in custom["invalidProps"].as_array().unwrap() {
        let mut bad = declaration.clone();
        bad.root.slots[0].nodes[1].props = props.as_object().unwrap().clone();
        assert!(
            reconciler.render_with_sites(bad, &sites).is_err(),
            "{props}"
        );
    }
    assert!(
        reconciler
            .render_with_sites(declaration, &sites)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        messages[1]["updateComponents"]["components"][1],
        custom["expected"]
    );
}

#[test]
fn reconcile_v1() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let declaration: Declaration = serde_json::from_value(basic["declaration"].clone()).unwrap();
    let mut r = Reconciler::with_version(
        [omochi_ui::MERGE_OBJECTS_CAPABILITY.into()],
        WireVersion::V1,
    );
    assert_eq!(
        json!(r.render(declaration.clone()).unwrap()),
        basic["initialMessages"]
    );
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/invalid.json"
    ))
    .unwrap();
    let catalog: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/catalog.json"
    ))
    .unwrap();
    let field = &catalog.iter().find(|c| c["patterns"].is_array()).unwrap()["root"];
    let patterns = cases["patterns"].as_array().unwrap().iter().map(|pattern| {
        let mut patch = field.clone();
        patch["slots"] = json!([]);
        patch["props"]["validationRegexp"] = pattern.clone();
        patch
    });
    for patch in cases["declarations"]
        .as_array()
        .unwrap()
        .iter()
        .cloned()
        .chain(patterns)
    {
        let mut bad = basic["declaration"].clone();
        for (k, v) in patch.as_object().unwrap() {
            if matches!(k.as_str(), "data" | "locals") {
                bad[k] = v.clone()
            } else {
                bad["root"][k] = v.clone()
            }
        }
        assert!(
            r.render(serde_json::from_value(bad).unwrap()).is_err(),
            "{patch}"
        );
        assert!(r.render(declaration.clone()).unwrap().is_empty());
    }
    let mut refs = declaration.clone();
    refs.root = serde_json::from_value(basic["references"].clone()).unwrap();
    assert_eq!(
        r.render(refs).unwrap()[0]["updateComponents"]["components"],
        basic["expectedReferences"]
    );
    r.render(declaration.clone()).unwrap();
    let mut invalid = declaration.clone();
    let nodes = &mut invalid.root.slots[0].nodes;
    nodes.push(nodes[0].clone());
    assert!(r.render(invalid).is_err());
    assert!(r.render(declaration).unwrap().is_empty());
    assert_eq!(
        r.close("main"),
        vec![json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}})]
    );
}

#[test]
fn custom_template_call_positions() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let case = &basic["customTemplate"];
    let mut declaration: Declaration =
        serde_json::from_value(basic["declaration"].clone()).unwrap();
    declaration.catalog_id = "urn:test:catalog".into();
    declaration.root = serde_json::from_value(case["root"].clone()).unwrap();
    let mut sites = omochi_ui::CatalogSites::new();
    sites.insert(
        "Badge",
        &[
            ("checks", "literal"),
            ("checks.*.condition", "expression"),
            ("label", "expression"),
            ("tap.functionCall", "expression"),
            ("tap.event.context", "fields"),
        ],
    );
    let mut reconciler = Reconciler::with_version(
        [omochi_ui::MERGE_OBJECTS_CAPABILITY.into()],
        WireVersion::V1,
    );
    let messages = reconciler
        .render_with_sites(declaration.clone(), &sites)
        .unwrap();
    assert_eq!(
        messages[1]["updateComponents"]["components"][0],
        case["expected"]
    );
    for props in case["invalidProps"].as_array().unwrap() {
        let mut bad = declaration.clone();
        bad.root.slots[0].nodes[0].props = props.as_object().unwrap().clone();
        assert!(
            reconciler.render_with_sites(bad, &sites).is_err(),
            "{props}"
        );
        assert!(
            reconciler
                .render_with_sites(declaration.clone(), &sites)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn custom_check_calls_use_their_own_catalog() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut declaration: Declaration =
        serde_json::from_value(basic["declaration"].clone()).unwrap();
    declaration.catalog_id = "urn:test:catalog".into();
    declaration.root = serde_json::from_value(json!({
        "key":"root","component":"Panel","props":{
            "@checks":[{"condition":{"call":"formatString","args":{},"returnType":"boolean"}}]
        }
    }))
    .unwrap();
    let messages = Reconciler::with_version([], WireVersion::V1)
        .render(declaration)
        .unwrap();
    assert_eq!(
        messages[1]["updateComponents"]["components"][0]["@checks"][0]["condition"],
        json!({"@call":"formatString","args":{}})
    );
}

#[test]
fn v1_catalog() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/catalog.json"
    ))
    .unwrap();
    let field = cases.iter().find(|c| c["patterns"].is_array()).unwrap();
    let patterns = field["patterns"].as_array().unwrap().iter().map(|pattern| {
        let mut case = field.clone();
        case["root"]["props"]["validationRegexp"] = pattern.clone();
        case["expected"][0]["@checks"][0]["condition"]["args"]["pattern"] = pattern.clone();
        case
    });
    for case in cases
        .iter()
        .chain([&basic["voidAction"]])
        .cloned()
        .chain(patterns)
    {
        let mut declaration: Declaration =
            serde_json::from_value(basic["declaration"].clone()).unwrap();
        declaration.root = serde_json::from_value(case["root"].clone()).unwrap();
        let messages = Reconciler::with_version([], WireVersion::V1)
            .render(declaration)
            .unwrap();
        assert_eq!(
            messages[1]["updateComponents"]["components"],
            case["expected"]
        );
    }
}

#[test]
fn rejected_basic_declaration_preserves_unsent_data() {
    let mut r = Reconciler::with_version(["omochi.mergeObjects/1".into()], WireVersion::V1);
    let case: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let mut d: Declaration = serde_json::from_value(json!({
        "irVersion": "2", "surfaceId": "main", "catalogId": omochi_ui::STANDARD_CATALOG,
        "locals": {}, "requiredCapabilities": [],
        "root": case["mergedRoot"],
        "data": {"n": 0}
    }))
    .unwrap();
    assert!(matches!(
        Reconciler::with_version([], WireVersion::V1).render(d.clone()),
        Err(omochi_ui::Error::Capability(_))
    ));
    let mut valid = d.clone();
    valid.root = serde_json::from_value(case["unknownUrlRoot"].clone()).unwrap();
    let messages = Reconciler::with_version([], WireVersion::V1)
        .render(valid)
        .unwrap();
    let root = messages[1]["updateComponents"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "root")
        .unwrap();
    assert_eq!(
        root["action"]["functionCall"]["args"]["url"],
        json!({"@call":"myCheck","args":{"value":"x"}}),
    );
    r.render(d.clone()).unwrap();
    d.data.insert("n".into(), json!(1));
    for root in case["invalidRoots"].as_array().unwrap() {
        let mut invalid = d.clone();
        invalid.root = serde_json::from_value(root.clone()).unwrap();
        assert!(
            matches!(r.render(invalid), Err(omochi_ui::Error::Declaration(_))),
            "{root}"
        );
    }
    assert_eq!(
        r.render(d).unwrap(),
        vec![json!({
            "version": "1.0", "updateDataModel": {"surfaceId": "main", "path": "/n", "value": 1}
        })]
    );
}

#[test]
fn index_scope_follows_every_ordinary_path() {
    let case: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let scope = &case["indexScope"];
    let mut snapshot = omochi_ui::A2uiSnapshot::new();
    let mut create = case["messages"][0].clone();
    create["createSurface"]["components"] = scope["initial"].clone();
    let update = |nodes: &Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":nodes}});
    snapshot.apply(&create).unwrap();
    let replay = snapshot.messages();
    for node in scope["invalid"].as_array().unwrap() {
        let mut invalid = create.clone();
        let nodes = invalid["createSurface"]["components"]
            .as_array_mut()
            .unwrap();
        *nodes.iter_mut().find(|v| v["id"] == node["id"]).unwrap() = node.clone();
        assert!(omochi_ui::A2uiSnapshot::new().apply(&invalid).is_err());
        assert!(snapshot.apply(&update(&json!([node]))).is_err());
        assert_eq!(snapshot.messages(), replay);
    }
    snapshot.apply(&update(&scope["corrected"])).unwrap();
}

#[test]
fn basic_cycles_use_the_entire_batch() {
    let case: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let graph = &case["graph"];
    let mut snapshot = omochi_ui::A2uiSnapshot::new();
    let mut create = case["messages"][0].clone();
    create["createSurface"]["components"] = json!([graph["initial"][1], graph["cycle"][0]]);
    assert!(snapshot.apply(&create).is_err());
    create["createSurface"]["components"] = graph["initial"].clone();
    snapshot.apply(&create).unwrap();
    let replay = snapshot.messages();
    let update = |nodes: &Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":nodes}});
    assert!(snapshot.apply(&update(&graph["cycle"])).is_err());
    assert_eq!(snapshot.messages(), replay);
    snapshot.apply(&update(&graph["reversed"])).unwrap();
    assert_eq!(
        snapshot.messages()[1]["updateComponents"]["components"],
        json!([
            graph["initial"][0],
            graph["reversed"][1],
            graph["reversed"][0]
        ])
    );
}

#[test]
fn reject_nonfinite_local_before_encoding() {
    let mut ui = omochi_ui::Ui::new("main", omochi_ui::STANDARD_CATALOG);
    assert!(
        ui.local_with("amount", vec![f64::INFINITY], Some(json!(1)))
            .is_err()
    );
    ui.local_with("amount", vec![2.0], Some(json!(1))).unwrap();
}

#[test]
fn invalid_call_preserves_unsent_data() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let case: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let mut declaration = basic["declaration"].clone();
    let mut reconciler =
        Reconciler::with_version(["omochi.mergeObjects/1".into()], WireVersion::V1);
    let mut snapshot = omochi_ui::A2uiSnapshot::new();
    let mut render = |d: &Value| reconciler.render(serde_json::from_value(d.clone()).unwrap());
    declaration["data"]["counter"] = json!(0);
    for message in render(&declaration).unwrap() {
        snapshot.apply(&message).unwrap();
    }
    declaration["data"]["counter"] = json!(1);
    let set_input = |d: &mut Value, input: &Value| {
        d["root"]["slots"][0]["nodes"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()["props"]["action"]["event"]["context"]["input"] = input.clone();
    };
    for value in case["invalidInputs"].as_array().unwrap() {
        set_input(&mut declaration, value);
        assert!(render(&declaration).is_err());
    }
    set_input(&mut declaration, &case["retryInput"]);
    for message in render(&declaration).unwrap() {
        snapshot.apply(&message).unwrap();
    }
    assert_eq!(
        snapshot.messages().last().unwrap()["updateDataModel"]["value"]["counter"],
        1
    );
}

#[test]
fn sparse_patches_charge_only_new_null_gaps() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    for case in fixture["sparsePatches"].as_array().unwrap() {
        let mut snapshot = omochi_ui::A2uiSnapshot::new();
        snapshot
            .apply(&json!({"version":"1.0","createSurface":{
                "surfaceId":"s","catalogId":"test","dataModel":case["root"]
            }}))
            .unwrap();
        let before = snapshot.messages();
        let result = snapshot.apply(&json!({"version":"1.0","updateDataModel":{
            "surfaceId":"s","path":case["path"],"value":5
        }}));
        assert_eq!(result.is_ok(), case["accepted"], "{case}");
        if result.is_err() {
            assert_eq!(snapshot.messages(), before);
        }
    }
}

#[test]
fn snapshot_binding_path_lengths() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    for case in cases["bindingPathLengths"].as_array().unwrap() {
        let mut snapshot = omochi_ui::A2uiSnapshot::new();
        snapshot.apply(&cases["messages"][0]).unwrap();
        let mut path = if case["absolute"] == true {
            "/".to_owned()
        } else {
            String::new()
        };
        path.push_str(&("x".repeat(1024) + "/").repeat(7));
        path.push_str(&"x".repeat(case["bytes"].as_u64().unwrap() as usize - path.len()));
        let result = snapshot.apply(&json!({
            "version":"1.0",
            "updateComponents": {"surfaceId":"main", "components":[
                {"id":"root", "component":"Text", "text":{"@path":path}}
            ]},
        }));
        assert_eq!(result.is_ok(), case["accepted"], "{case}");
    }
}

#[test]
fn snapshot_validates_resolved_template_row_keys() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let nodes = json!({"version": "1.0", "updateComponents": {"surfaceId": "main", "components": [
        {"id":"root", "component":"Column", "children":{"path":"/rows", "componentId":"inner"}},
        {"id":"inner", "component":"Column", "children":{"path":"items", "componentId":"leaf"}},
        {"id":"leaf", "component":"Text", "text":"Leaf"}
    ]}});
    for case in cases["templatePathKeyLengths"].as_array().unwrap() {
        let key = "あ".repeat(case["length"].as_u64().unwrap() as usize);
        let model = json!({"version":"1.0", "updateDataModel": {"surfaceId":"main", "path":"/",
            "value":{"rows":{(key):{"items":[{}]}}}
        }});
        for (initial, update) in [(&nodes, &model), (&model, &nodes)] {
            let mut snapshot = omochi_ui::A2uiSnapshot::new();
            snapshot.apply(&cases["messages"][0]).unwrap();
            snapshot.apply(initial).unwrap();
            let before = snapshot.messages();
            let result = snapshot.apply(update);
            assert_eq!(result.is_ok(), case["accepted"], "{case}: {result:?}");
            if result.is_err() {
                assert_eq!(snapshot.messages(), before);
            }
        }
    }
}

#[test]
fn snapshot_validates_resolved_template_bindings_and_expansion_limit() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let check = |leaf: Value, rows: Value, accepted: bool| {
        let mut snapshot = omochi_ui::A2uiSnapshot::new();
        snapshot.apply(&cases["messages"][0]).unwrap();
        snapshot.apply(&json!({"version": "1.0", "updateComponents": {
            "surfaceId": "main", "components": [
                {"id":"root", "component":"Column", "children":{"path":"/rows", "componentId":"leaf"}},
                leaf
            ]
        }})).unwrap();
        let before = snapshot.messages();
        let result = snapshot.apply(&json!({"version":"1.0", "updateDataModel":{
            "surfaceId":"main", "path":"/rows", "value":rows
        }}));
        assert_eq!(result.is_ok(), accepted, "{result:?}");
        if result.is_err() {
            assert_eq!(snapshot.messages(), before);
        }
    };
    for entry in cases["templateBindingDepths"].as_array().unwrap() {
        let prefix = if entry["absolute"] == true { "/" } else { "" };
        let path =
            prefix.to_owned() + &vec!["x"; entry["segments"].as_u64().unwrap() as usize].join("/");
        check(
            json!({"id":"leaf", "component":"TextField", "label":"Row", "value":{"@path":path}}),
            json!([{}]),
            entry["accepted"] == true,
        );
    }
    for entry in cases["templateTraversal"].as_array().unwrap() {
        let mut rows: serde_json::Map<_, _> = (0..entry["rows"].as_u64().unwrap())
            .map(|i| (i.to_string(), Value::Null))
            .collect();
        if entry["unsafeKey"] == true {
            rows.insert("constructor".into(), Value::Null);
        }
        check(
            json!({"id":"leaf", "component":"Text", "text":"row"}),
            Value::Object(rows),
            entry["accepted"] == true,
        );
    }
}

#[test]
fn render_validates_template_update_order_before_advancing_baseline() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let invalid = cases["templatePathKeyLengths"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["accepted"] == false)
        .unwrap()["length"]
        .as_u64()
        .unwrap();
    let initial: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut declaration: Declaration =
        serde_json::from_value(initial["declaration"].clone()).unwrap();
    declaration.root = serde_json::from_value(
        json!({"key":"root", "component":"Text", "props":{"text":"before"}}),
    )
    .unwrap();
    let oversized = json!({("あ".repeat(invalid as usize)):"tea"});
    declaration.data = json!({"rows":oversized, "other":oversized})
        .as_object()
        .unwrap()
        .clone();
    let mut reconciler = Reconciler::with_version([], WireVersion::V1);
    let mut snapshot = omochi_ui::A2uiSnapshot::new();
    for message in reconciler.render(declaration.clone()).unwrap() {
        snapshot.apply(&message).unwrap();
    }
    declaration.root = serde_json::from_value(
        json!({"key":"root", "component":"List", "props":{}, "slots":[
            {"path":"/children", "kind":"template", "dataPath":"/rows", "nodes":[
                {"key":"leaf", "component":"Text", "props":{"text":"row"}}
            ]}
        ]}),
    )
    .unwrap();
    for _ in 0..2 {
        assert!(
            reconciler
                .render(declaration.clone())
                .unwrap_err()
                .to_string()
                .contains("resolved template path")
        );
    }
    declaration.data.insert("rows".into(), json!(["tea"]));
    let updates = reconciler.render(declaration.clone()).unwrap();
    assert_eq!(updates.len(), 2);
    assert!(updates[0].get("updateDataModel").is_some());
    for message in updates {
        snapshot.apply(&message).unwrap();
    }
    declaration.root.slots[0].data_path = Some("/other".into());
    declaration.data.insert("rows".into(), oversized.clone());
    declaration.data.insert("other".into(), json!(["coffee"]));
    let transition = reconciler.render(declaration.clone()).unwrap();
    assert_eq!(transition.len(), 3);
    assert_eq!(transition[0]["updateDataModel"]["path"], "/other");
    assert!(transition[1].get("updateComponents").is_some());
    assert_eq!(transition[2]["updateDataModel"]["path"], "/rows");
    for message in transition {
        snapshot.apply(&message).unwrap();
    }
    assert!(reconciler.render(declaration.clone()).unwrap().is_empty());
    declaration.root.slots[0].data_path = Some("/rows".into());
    declaration.data.insert("rows".into(), json!(["tea"]));
    declaration.data.insert("other".into(), oversized);
    let reverse = reconciler.render(declaration.clone()).unwrap();
    assert_eq!(reverse[0]["updateDataModel"]["path"], "/rows");
    assert!(reverse[1].get("updateComponents").is_some());
    assert_eq!(reverse[2]["updateDataModel"]["path"], "/other");
    for message in reverse {
        snapshot.apply(&message).unwrap();
    }
    assert!(reconciler.render(declaration).unwrap().is_empty());
}

#[test]
fn render_orders_component_prefixes_and_template_capacity() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let case = &cases["templateTransition"];
    let rows = |key: &str| case[key].as_u64().unwrap() as usize;
    let initial: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut declaration: Declaration =
        serde_json::from_value(initial["declaration"].clone()).unwrap();
    let leaf = json!({"key":"leaf", "component":"Text", "props":{"text":"row"}});
    let list = |key: &str, node: Value, path: &str| {
        json!({"key":key, "component":"List", "props":{}, "slots":[
            {"path":"/children", "kind":"template", "dataPath":path, "nodes":[node]}
        ]})
    };
    declaration.root =
        serde_json::from_value(list("root", list("inner", leaf.clone(), "/few"), "/many")).unwrap();
    let model = |value: Value| value.as_object().unwrap().clone();
    {
        let mut d = declaration.clone();
        let rows = |key: &str| cases["templateBacktrack"][key].as_u64().unwrap() as usize;
        let root = |path: &str| {
            serde_json::from_value(json!({"key":"root","component":"Column","props":{},"slots":[{"path":"/children","kind":"list","nodes":[list("a",json!({"key":"other","component":"Text","props":{"text":"row"}}),cases["templateBacktrack"]["path"].as_str().unwrap()),list("b",leaf.clone(),path),cases["templateBacktrack"]["sibling"]]}]})).unwrap()
        };
        d.root = root("/b/0/old");
        d.data = model(
            json!({"d":[],"a":{"rows":[]},"b":[{"old":[],"new":vec![Value::Null;rows("full")]}]}),
        );
        for i in 0..rows("scalars") {
            d.data.insert(format!("c{i}"), json!(0));
        }
        let mut r = Reconciler::with_version([], WireVersion::V1);
        let mut snapshot = omochi_ui::A2uiSnapshot::new();
        for message in r.render(d.clone()).unwrap() {
            snapshot.apply(&message).unwrap();
        }
        d.root = root("/b/0/new");
        d.data = model(
            json!({"d":[],"a":{"rows":vec![Value::Null;rows("half")]},"b":[{"old":vec![Value::Null;rows("half")],"new":[]}]}),
        );
        for i in 0..rows("scalars") {
            d.data["a"][format!("x{i}")] = json!(i);
            d.data.insert(format!("c{i}"), json!(1));
            d.data.insert(format!("new{i}"), json!(1));
        }
        for message in r.render(d.clone()).unwrap() {
            snapshot.apply(&message).unwrap();
        }
        assert!(r.render(d).unwrap().is_empty());
    }
    {
        let mut d = declaration.clone();
        let rows = |key: &str| {
            vec![Value::Null; cases["templateBacktrack"][key].as_u64().unwrap() as usize]
        };
        let root = |path: &str| {
            serde_json::from_value(list(
                "root",
                list("middle", list("inner", leaf.clone(), path), "."),
                ".",
            ))
            .unwrap()
        };
        d.root = root("old");
        d.data = model(json!({"a":[],"b":[{"old":[],"new":rows("wholeModel")}]}));
        let mut r = Reconciler::with_version([], WireVersion::V1);
        let mut replay = omochi_ui::A2uiSnapshot::new();
        for message in r.render(d.clone()).unwrap() {
            replay.apply(&message).unwrap();
        }
        d.root = root("new");
        d.data = model(
            json!({"a":[{"old":rows("half"),"new":rows("half")}],"b":[{"old":rows("half"),"new":[]}]}),
        );
        for message in r.render(d.clone()).unwrap() {
            replay.apply(&message).unwrap();
        }
        assert!(r.render(d).unwrap().is_empty());
    }
    declaration.data = model(json!({
        "many": vec![Value::Null; rows("outer")], "few": vec![Value::Null; rows("inner")],
    }));
    let mut reconciler = Reconciler::with_version([], WireVersion::V1);
    let mut snapshot = omochi_ui::A2uiSnapshot::new();
    for message in reconciler.render(declaration.clone()).unwrap() {
        snapshot.apply(&message).unwrap();
    }
    declaration.root =
        serde_json::from_value(list("root", list("inner", leaf.clone(), "/many"), "/few")).unwrap();
    let batch = reconciler.render(declaration.clone()).unwrap();
    let updates = batch[0]["updateComponents"]["components"]
        .as_array()
        .unwrap();
    assert_eq!(updates[0]["id"], "root");
    for node in updates {
        snapshot.apply(&json!({
            "version":"1.0", "updateComponents":{"surfaceId":declaration.surface_id, "components":[node]},
        })).unwrap();
    }
    let column = |count| {
        json!({
            "key":"root", "component":"Column", "props":{"children":vec!["leaf";count]},
            "slots":[{"path":"/children/0", "kind":"single", "nodes":[leaf]}],
        })
    };
    let max = rows("maxChildren");
    declaration.root = serde_json::from_value(column(max + 1)).unwrap();
    let mut fresh = Reconciler::with_version([], WireVersion::V1);
    for candidate in [&mut reconciler, &mut fresh] {
        assert!(
            candidate
                .render(declaration.clone())
                .unwrap_err()
                .to_string()
                .contains("expansion limit")
        );
    }
    declaration.root = serde_json::from_value(column(max)).unwrap();
    for message in reconciler.render(declaration.clone()).unwrap() {
        snapshot.apply(&message).unwrap();
    }

    declaration.root = serde_json::from_value(list("root", leaf, "/rows")).unwrap();
    let mut map: serde_json::Map<_, _> = (0..max - 1)
        .map(|i| (format!("row{i}"), json!(1)))
        .collect();
    let old = case["oldRow"].as_str().unwrap();
    let new = case["newRow"].as_str().unwrap();
    map.insert(old.to_string(), json!(1));
    declaration.data = model(json!({"rows":map}));
    for message in reconciler.render(declaration.clone()).unwrap() {
        snapshot.apply(&message).unwrap();
    }
    map.remove(old);
    map.insert(new.to_string(), json!(1));
    declaration.data = model(json!({"rows":map}));
    let changes = reconciler.render(declaration).unwrap();
    assert_eq!(
        changes[0]["updateDataModel"]["path"],
        format!("/rows/{old}")
    );
    assert_eq!(
        changes[1]["updateDataModel"]["path"],
        format!("/rows/{new}")
    );
    for message in changes {
        snapshot.apply(&message).unwrap();
    }
}

#[test]
fn component_order_checks_path_depth_and_middle_shrink() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let case = &fixture["templateComponentOrdering"];
    let size = |key: &str| case[key].as_u64().unwrap() as usize;
    let initial: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut declaration: Declaration =
        serde_json::from_value(initial["declaration"].clone()).unwrap();
    let list = |key: &str, path: &str, text: Value| {
        json!({
            "key":key, "component":"List", "props":{}, "slots":[
                {"path":"/children", "kind":"template", "dataPath":path, "nodes":[
                    {"key":format!("{key}Leaf"),"component":"Text","props":{"text":text}}
                ]}
            ]
        })
    };
    let column = |paths: [&str; 3]| {
        json!({
            "key":"root", "component":"Column", "props":{}, "slots":[
                {"path":"/children", "kind":"list", "nodes": [
                    list("left", paths[0], json!("row")), list("middle", paths[1], json!("row")),
                    list("right", paths[2], json!("row"))
                ]}
            ]
        })
    };
    declaration.root = serde_json::from_value(column(["/empty", "/large", "/empty"])).unwrap();
    declaration.data = json!({
        "empty": [], "large": vec![Value::Null; size("shrinks")],
        "grow": vec![Value::Null; size("grows")]
    })
    .as_object()
    .unwrap()
    .clone();
    let mut r = Reconciler::with_version([], WireVersion::V1);
    let mut snapshot = omochi_ui::A2uiSnapshot::new();
    for message in r.render(declaration.clone()).unwrap() {
        snapshot.apply(&message).unwrap();
    }
    declaration.root = serde_json::from_value(column(["/grow", "/empty", "/grow"])).unwrap();
    let batch = r.render(declaration.clone()).unwrap();
    let components = batch[0]["updateComponents"]["components"]
        .as_array()
        .unwrap();
    assert_eq!(components[0]["children"]["path"], "/empty");
    for node in components {
        snapshot
            .apply(&json!({
                "version":"1.0", "updateComponents":{"surfaceId":"main","components":[node]}
            }))
            .unwrap();
    }

    let depth = |count| {
        serde_json::from_value(list(
            "root",
            "/small",
            json!({
                "path": vec!["v"; count].join("/")
            }),
        ))
        .unwrap()
    };
    declaration.root = depth(1);
    declaration.data = json!({"small":[{}]}).as_object().unwrap().clone();
    for message in r.render(declaration.clone()).unwrap() {
        snapshot.apply(&message).unwrap();
    }
    declaration.root = depth(size("maxRelativeDepth") + 1);
    for _ in 0..2 {
        assert!(
            r.render(declaration.clone())
                .unwrap_err()
                .to_string()
                .contains("invalid resolved binding path")
        );
    }
    declaration.root = depth(size("maxRelativeDepth"));
    let accepted = r.render(declaration).unwrap();
    assert_eq!(accepted.len(), 1);
    snapshot.apply(&accepted[0]).unwrap();
}

#[test]
fn component_order_revisits_a_prefix_without_a_continuation() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let blocked = fixture["templateComponentOrdering"]["blockedPrefixes"]
        .as_array()
        .unwrap();
    let texts = fixture["templateComponentOrdering"]["unrelatedTexts"]
        .as_u64()
        .unwrap();
    let items = |prefix: &str| {
        Value::Object(
            (0..=1)
                .map(|bit| {
                    let rows = if blocked.contains(&json!(format!("{prefix}{bit}"))) {
                        json!({"あ".repeat(342):null})
                    } else {
                        json!([])
                    };
                    (format!("c{bit}"), rows)
                })
                .collect(),
        )
    };
    let model = (0..=1)
        .map(|bit| {
            (
                format!("b{bit}"),
                json!([{
                    "name":bit.to_string(), "a0":[items(&format!("{bit}0"))], "a1":[items(&format!("{bit}1"))],
                }]),
            )
        })
        .collect();
    let mut declaration: Declaration = serde_json::from_value(
        serde_json::from_str::<Value>(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json"))
            .unwrap()["declaration"]
            .clone(),
    )
    .unwrap();
    let list = |key: &str, path: String, child: Value| {
        json!({
            "key":key,"component":"List","props":{},"slots":[
                {"path":"/children","kind":"template","nodes":[child],"dataPath":path}
            ]
        })
    };
    let tree = |bit, add_text, relative| {
        let text = if relative {
            fixture["templateComponentOrdering"]["relativeText"].clone()
        } else {
            json!(format!("{bit}"))
        };
        let count = if add_text && bit == 0 { 0 } else { texts };
        let children: Vec<_> = (0..count)
            .map(|i| json!({"key":format!("text{i}"),"component":"Text","props":{"text":text}}))
            .chain([list(
                "a",
                format!("a{bit}"),
                list(
                    "c",
                    format!("c{bit}"),
                    json!({"key":"leaf","component":"Text","props":{"text":"row"}}),
                ),
            )])
            .collect();
        let column = json!({"key":"column","component":"Column","props":{},"slots":[
            {"path":"/children","kind":"list","nodes":children}
        ]});
        serde_json::from_value(list("root", format!("/b{bit}"), column)).unwrap()
    };
    declaration.data = model;
    for (add_text, relative) in [(false, false), (true, false), (false, true)] {
        declaration.root = tree(0, add_text, false);
        let mut r = Reconciler::with_version([], WireVersion::V1);
        let mut snapshot = omochi_ui::A2uiSnapshot::new();
        for message in r.render(declaration.clone()).unwrap() {
            snapshot.apply(&message).unwrap();
        }
        declaration.root = tree(1, add_text, relative);
        let batch = r.render(declaration.clone()).unwrap();
        let updates = batch[0]["updateComponents"]["components"]
            .as_array()
            .unwrap();
        let paths: Vec<_> = updates
            .iter()
            .filter_map(|node| node["children"]["path"].as_str())
            .collect();
        assert_eq!(paths, ["a1", "c1", "/b1"]);
        assert_eq!(
            updates
                .iter()
                .filter(|node| node["component"] == "Text")
                .count() as u64,
            texts
        );
        for node in updates {
            snapshot
                .apply(&json!({
                    "version":"1.0", "updateComponents":{"surfaceId":"main","components":[node]}
                }))
                .unwrap();
        }
        assert!(r.render(declaration.clone()).unwrap().is_empty());
    }
}

#[test]
fn v1_replay() {
    use omochi_ui::{A2uiSnapshot, SnapshotCursor};
    let case: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/snapshot.json"
    ))
    .unwrap();
    let invalid: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/invalid.json"
    ))
    .unwrap();
    let mut snapshot = A2uiSnapshot::new();
    for message in case["messages"].as_array().unwrap() {
        snapshot.apply(message).unwrap();
    }
    snapshot.apply(&case["contextMap"]).unwrap();
    snapshot.apply(&case["mergedChecks"]).unwrap();
    let replay = snapshot.messages();
    assert_eq!(replay[2]["updateDataModel"]["value"], case["expectedData"]);
    let mut custom = A2uiSnapshot::new();
    custom.apply(&case["customChecks"]["valid"]).unwrap();
    let before = custom.messages();
    for message in case["customChecks"]["invalid"].as_array().unwrap() {
        assert!(custom.apply(message).is_err(), "{message}");
        assert_eq!(custom.messages(), before);
    }
    for node in case["invalidComponents"].as_array().unwrap() {
        let message = json!({
            "version": "1.0",
            "updateComponents": {"surfaceId": "main", "components": [node]},
        });
        assert!(snapshot.apply(&message).is_err(), "{message}");
        assert_eq!(snapshot.messages(), replay);
    }
    for message in invalid["schema"]
        .as_array()
        .unwrap()
        .iter()
        .chain(invalid["state"].as_array().unwrap())
        .chain([&case["messages"][0]])
    {
        assert!(snapshot.apply(message).is_err(), "{message}");
        assert_eq!(snapshot.messages(), replay);
    }
    let mut fresh = A2uiSnapshot::new();
    let mut generations = A2uiSnapshot::new();
    for message in case["generations"]["messages"].as_array().unwrap() {
        generations.apply(message).unwrap();
    }
    assert_eq!(json!(generations.messages()), case["generations"]["replay"]);
    let components = json!([{"component":"Inspector","id":"root","catalogId":"other","payload":{"@call":"marker","catalogId":"other"}}]);
    generations.apply(&json!({"version":"1.0","createSurface":{"surfaceId":"s","catalogId":"custom","components":components}})).unwrap();
    assert_eq!(
        generations.messages().last().unwrap()["updateComponents"]["components"],
        components
    );
    let mut cursor = SnapshotCursor::default();
    while let Some(message) = snapshot.next_message(&mut cursor) {
        fresh.apply(&message).unwrap();
    }
    assert_eq!(fresh.messages(), replay);
    for _ in 0..2 {
        fresh
            .apply(&json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}))
            .unwrap();
    }
    fresh
        .apply(&json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test"}}))
        .unwrap();
    assert_eq!(fresh.messages().len(), 1);
}

#[test]
fn protected_array_index_limit_preserves_pending_edits() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut declaration: Declaration =
        serde_json::from_value(basic["declaration"].clone()).unwrap();
    declaration.root=serde_json::from_value(json!({"key":"root","component":"TextField","props":{"label":"Name","value":{"path":"/rows/0/name"}}})).unwrap();
    let mut rows = vec![json!(0); 10002];
    rows[0] = json!({"name":"Alice"});
    declaration.data.insert("rows".into(), Value::Array(rows));
    let mut r = Reconciler::with_version([], WireVersion::V1);
    let mut client = omochi_ui::A2uiSnapshot::new();
    for message in r.render(declaration.clone()).unwrap() {
        client.apply(&message).unwrap();
    }
    declaration.data["rows"][10000] = json!(1);
    declaration.data["rows"][10001] = json!(1);
    for _ in 0..2 {
        assert!(r.render(declaration.clone()).is_err());
    }
    declaration.data["rows"][10001] = json!(0);
    let changes = r.render(declaration).unwrap();
    assert_eq!(
        changes,
        vec![
            json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/rows/10000","value":1}})
        ]
    );
    client.apply(&changes[0]).unwrap();
}

fn draft_view(value: &Value) -> omochi_ui::Node {
    static VIEWS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../../../../spec/fixtures/a2ui-v1/draft-views.json"
        ))
        .unwrap()
    });
    let root = value.as_str().map_or(value, |name| &VIEWS[name]);
    serde_json::from_value(root.clone()).unwrap()
}

#[test]
fn v1_data() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/data-model.json"
    ))
    .unwrap();
    for case in cases {
        let mut declaration: Declaration =
            serde_json::from_value(basic["declaration"].clone()).unwrap();
        if let Some(catalog) = case["catalogId"].as_str() {
            declaration.catalog_id = catalog.into();
        }
        let mut r = Reconciler::with_version([], WireVersion::V1);
        if let Some(path) = case.get("binding") {
            declaration.root=serde_json::from_value(json!({"key":"root","component":"TextField","props":{"label":"Input","value":{"path":path}}})).unwrap();
        }
        if let Some(locals) = case.get("locals") {
            declaration.locals = serde_json::from_value(locals.clone()).unwrap();
        }
        if let Some(root) = case.get("root") {
            declaration.root = draft_view(root);
        }
        declaration.data = case["before"].as_object().unwrap().clone();
        let initial = r.render(declaration.clone()).unwrap();
        if let Some(expected) = case.get("initialMessages") {
            assert_eq!(json!(initial), *expected);
        }
        let mut client = omochi_ui::A2uiSnapshot::new();
        if let Some(edit) = case.get("edit") {
            for message in &initial {
                client.apply(message).unwrap();
            }
            for message in edit
                .as_array()
                .map_or(std::slice::from_ref(edit), Vec::as_slice)
            {
                client.apply(message).unwrap();
            }
            let mut bad = declaration.clone();
            bad.data = case["rejected"].as_object().unwrap().clone();
            if let Some(root) = case.get("afterRoot") {
                bad.root = draft_view(root);
            }
            if let Some(empty) = case.get("beforeSync") {
                let mut synced = Reconciler::with_version([], WireVersion::V1);
                let mut initial = declaration.clone();
                initial.data = empty.as_object().unwrap().clone();
                synced.render(initial).unwrap();
                synced.sync_data("main", declaration.data.clone());
                assert!(synced.render(bad.clone()).is_err());
            }
            assert!(r.render(bad.clone()).is_err());
            assert!(r.render(declaration.clone()).unwrap().is_empty());
            if let Some(root) = case.get("viaRoot") {
                let mut intermediate = declaration.clone();
                intermediate.root = draft_view(root);
                for message in r.render(intermediate.clone()).unwrap() {
                    client.apply(&message).unwrap();
                }
                assert!(r.render(bad).is_err());
                assert!(r.render(intermediate).unwrap().is_empty());
            }
        }
        if let Some(root) = case.get("afterRoot") {
            declaration.root = draft_view(root);
        }
        declaration.data = case["after"].as_object().unwrap().clone();
        let changes = r.render(declaration.clone()).unwrap();
        if case.get("edit").is_some() {
            if case.get("afterRoot").is_some() {
                let mut rejected = declaration.clone();
                rejected.data = case["rejected"].as_object().unwrap().clone();
                assert!(r.render(rejected.clone()).is_err());
                assert!(r.render(declaration.clone()).unwrap().is_empty());
                assert!(r.render(rejected).is_err());
            }
            for message in &changes {
                client.apply(message).unwrap();
            }
            let model = &client.messages()[2]["updateDataModel"]["value"];
            let actual = match case.get("expectedKey") {
                None => &model["inputs"],
                Some(Value::Null) => model,
                Some(key) => &model[key.as_str().unwrap()],
            };
            assert_eq!(actual, &case["expectedInputs"]);
            if let Some(confirmed) = case.get("confirmed") {
                declaration.data = confirmed.as_object().unwrap().clone();
                for message in r.render(declaration).unwrap() {
                    client.apply(&message).unwrap();
                }
                assert_eq!(
                    client.messages()[2]["updateDataModel"]["value"]["profile"],
                    confirmed["profile"]
                );
            }
        }
        assert_eq!(Value::Array(changes), case["messages"]);
    }
}

#[test]
fn replay_depth_includes_update_envelope() {
    let mut s = omochi_ui::A2uiSnapshot::new();
    s.apply(&json!({"version":"1.0","createSurface":{"surfaceId":"s","catalogId":"test"}}))
        .unwrap();
    let patch = |n| json!({"version":"1.0","updateDataModel":{"surfaceId":"s","path":"/a".repeat(n),"value":1}});
    let before = s.messages();
    assert!(s.apply(&patch(125)).is_err());
    assert_eq!(before, s.messages());
    s.apply(&patch(124)).unwrap();
    for m in &s.messages() {
        let _: Value = serde_json::from_slice(&serde_json::to_vec(m).unwrap()).unwrap();
    }
}

#[test]
fn client_frames_follow_the_surface_generation() {
    let mut s = omochi_ui::A2uiSnapshot::new();
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/actions.json"
    ))
    .unwrap();
    let invalid: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/invalid.json"
    ))
    .unwrap();
    let action = &cases[0];
    let create = json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"demo"}});
    s.apply(&create).unwrap();
    assert!(s.check_client(action, None).is_err());
    s.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":action["action"]["sourceComponentId"],"component":"Button"}]}})).unwrap();
    s.check_client(action, None).unwrap();
    for test in invalid["timestamps"].as_array().unwrap() {
        let mut frame = action.clone();
        frame["action"]["timestamp"] = test["value"].clone();
        assert_eq!(
            s.check_client(&frame, None).is_ok(),
            test["valid"].as_bool().unwrap()
        );
    }
    let before = s.client_generation(action).unwrap();
    for m in invalid["inbound"].as_array().unwrap() {
        assert!(s.check_client(m, None).is_err());
    }
    s.apply(&json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}))
        .unwrap();
    assert!(s.is_expired_client(action));
    assert!(!s.is_expired_client(&invalid["inbound"][0]));
    s.apply(&create).unwrap();
    assert_ne!(s.client_generation(action), Some(before));
    assert!(s.check_client(action, None).is_err());
}

#[test]
fn rejected_name_preserves_unsent_data() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut ir = basic["declaration"].clone();
    ir["root"] = json!({"key":"root","component":"Panel","props":{}});
    ir["data"] = json!({"z":0});
    ir["catalogId"] = json!("urn:test");
    let mut r = Reconciler::with_version([], WireVersion::V1);
    let mut d: Declaration = serde_json::from_value(ir).unwrap();
    r.render(d.clone()).unwrap();
    d.data.insert("z".into(), json!(1));
    for name in ["Surface", "bad-name"] {
        d.root.component = name.into();
        assert!(r.render(d.clone()).is_err());
    }
    d.root.component = "Panel".into();
    let messages = r.render(d).unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["updateDataModel"]["path"], "/z");
    assert_eq!(messages[0]["updateDataModel"]["value"], 1);
}

#[test]
fn combined_depth_rejection_keeps_sibling_diffs() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut declaration: Declaration =
        serde_json::from_value(basic["declaration"].clone()).unwrap();
    let mut r = Reconciler::with_version([], WireVersion::V1);
    declaration.data = json!({"z":0}).as_object().unwrap().clone();
    r.render(declaration.clone()).unwrap();
    let deep = (0..124).fold(json!(0), |v, _| json!({"child":v}));
    declaration.data.insert("a".into(), deep);
    declaration.data.insert("z".into(), json!(1));
    assert!(r.render(declaration.clone()).is_err());
    declaration.data.insert("a".into(), json!(1));
    let mut invalid = declaration.clone();
    invalid.locals.get_mut("form").unwrap().initial =
        (0..123).fold(json!(0), |v, _| Value::Array(vec![v]));
    assert!(matches!(
        r.render(invalid),
        Err(omochi_ui::Error::Declaration(_))
    ));
    let messages = r.render(declaration).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["updateDataModel"]["path"], "/z");
}

#[test]
fn generated_action_protects_arguments_after_editor_closes() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let action = &basic["customAction"];
    let mut sites = omochi_ui::CatalogSites::new();
    sites.insert(
        "Form",
        &[
            ("value", "expression"),
            ("summary.functionCall", "expression"),
            ("summary.event.userMessage", "expression"),
            ("onSave", "literal"),
            ("onSave.functionCall", "expression"),
            ("onSave.event", "literal"),
            ("onSave.event.userMessage", "expression"),
            ("onSave.event.context", "fields"),
        ],
    );
    let mut reconciler = Reconciler::with_version([], WireVersion::V1);
    let mut render = |root: &str, data: &str| {
        let mut declaration: Declaration =
            serde_json::from_value(basic["declaration"].clone()).unwrap();
        declaration.catalog_id = "urn:test:form".into();
        declaration.root = serde_json::from_value(action[root].clone()).unwrap();
        declaration.data = action[data].as_object().unwrap().clone();
        reconciler.render_with_sites(declaration, &sites)
    };
    render("editor", "before").unwrap();
    assert!(render("checkRead", "rejected").is_err());
    assert!(render("labelRead", "rejected").is_err());
    assert!(render("confirmMessage", "rejected").is_err());
    assert!(render("confirm", "rejected").is_err());
    assert_eq!(
        Value::Array(render("confirm", "after").unwrap()),
        action["messages"]
    );
    assert!(render("confirm", "rejected").is_err());
    render("display", "rejected").unwrap();
}

#[test]
fn draft_delivery() {
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/draft-delivery.json"
    ))
    .unwrap();
    let maps = &cases["mapIdChanges"];
    let views: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/draft-views.json"
    ))
    .unwrap();
    let declaration = |root: &Value, data: &Value| -> Declaration {
        let mut result = basic["declaration"].clone();
        result["root"] = root.clone();
        result["data"] = data.clone();
        serde_json::from_value(result).unwrap()
    };
    let mut independent = Reconciler::with_version([], WireVersion::V1);
    let mut replay = omochi_ui::A2uiSnapshot::new();
    for (a, z) in [(50, 120), (120, 50)] {
        let view = declaration(
            &cases["independentLists"],
            &json!({"page":{"query":"","a":vec![Value::Null;a],"z":vec![Value::Null;z]}}),
        );
        for message in independent.render(view).unwrap() {
            replay.apply(&message).unwrap();
        }
    }
    let mut prospective = Reconciler::with_version([], WireVersion::V1);
    prospective
        .render(declaration(
            &maps["prospectiveWriter"],
            &maps["prospectiveBefore"],
        ))
        .unwrap();
    let prospect = declaration(&maps["prospectiveRoot"], &maps["prospectiveAfter"]);
    assert!(!prospective.render(prospect.clone()).unwrap().is_empty());
    prospective.sync_data(
        "main",
        maps["prospectiveConfirmed"].as_object().unwrap().clone(),
    );
    assert_eq!(
        prospective.render(prospect).unwrap()[0]["updateDataModel"],
        json!({"surfaceId":"main", "path":"/n", "value":0})
    );
    let vacancies = &cases["rowVacancies"];
    let root = &cases["views"]["absolute"]["root"];
    for hidden in [false, true] {
        let mut reconciler = Reconciler::with_version([], WireVersion::V1);
        reconciler
            .render(declaration(root, &vacancies["named"]))
            .unwrap();
        let target = if hidden { &views["loadingText"] } else { root };
        if hidden {
            reconciler
                .render(declaration(target, &vacancies["named"]))
                .unwrap();
        }
        let messages = reconciler
            .render(declaration(target, &vacancies["namedFilled"]))
            .unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[0]["updateDataModel"],
            json!({"surfaceId":"main", "path":"/rows/A/id", "value":"A"})
        );
        assert_eq!(
            messages[1]["updateDataModel"],
            json!({"surfaceId":"main", "path":"/rows/A/caption", "value":"note"})
        );
    }
    let mut standalone = Reconciler::with_version([], WireVersion::V1);
    let old_field = declaration(&vacancies["standaloneWriter"], &vacancies["named"]);
    standalone.render(old_field.clone()).unwrap();
    assert!(
        standalone
            .render(declaration(
                &vacancies["namedWriter"],
                &vacancies["namedFilled"]
            ))
            .unwrap_err()
            .to_string()
            .contains("edited row identity changed")
    );
    assert!(standalone.render(old_field).unwrap().is_empty());
    let history = &vacancies["retainedMapHistory"];
    let screen = |step: &Value| {
        declaration(
            &vacancies[step[0].as_str().unwrap()],
            &vacancies[step[1].as_str().unwrap()],
        )
    };
    let prefix = history["history"].as_array().unwrap();
    for step in prefix {
        standalone.render(screen(step)).unwrap();
    }
    assert!(
        standalone
            .render(screen(&history["next"]))
            .unwrap_err()
            .to_string()
            .contains(history["error"].as_str().unwrap())
    );
    assert!(
        standalone
            .render(screen(prefix.last().unwrap()))
            .unwrap()
            .is_empty()
    );
    assert!(
        standalone
            .render(screen(&history["display"]))
            .unwrap_err()
            .to_string()
            .contains(history["error"].as_str().unwrap())
    );
    assert!(
        standalone
            .render(screen(&history["label"]))
            .unwrap_err()
            .to_string()
            .contains(history["error"].as_str().unwrap())
    );
    standalone.render(screen(&history["static"])).unwrap();
    for unsafe_order in [true, false] {
        let mut runtime = Reconciler::with_version([], WireVersion::V1);
        let root = &cases["views"]["nested"]["root"];
        let before = declaration(
            root,
            &vacancies[if unsafe_order {
                "nestedNamedBefore"
            } else {
                "nestedNamedSafeBefore"
            }],
        );
        let after = declaration(
            root,
            &vacancies[if unsafe_order {
                "nestedNamedUnsafe"
            } else {
                "nestedNamedSafeAfter"
            }],
        );
        runtime.render(before.clone()).unwrap();
        if unsafe_order {
            assert!(
                runtime
                    .render(after)
                    .unwrap_err()
                    .to_string()
                    .contains("ambiguous intermediate array rows")
            );
            assert!(runtime.render(before).unwrap().is_empty());
        } else {
            let messages = runtime.render(after).unwrap();
            let paths: Vec<_> = messages
                .iter()
                .map(|m| m["updateDataModel"]["path"].as_str().unwrap())
                .collect();
            assert_eq!(paths, ["/rows/0/items/A/id", "/rows/0/items/A/caption"]);
        }
    }
    for synchronized in [false, true] {
        let mut reconciler = Reconciler::with_version([], WireVersion::V1);
        let hidden = &views["loadingText"];
        reconciler
            .render(declaration(root, &vacancies["array"]))
            .unwrap();
        reconciler
            .render(declaration(hidden, &vacancies["array"]))
            .unwrap();
        if synchronized {
            reconciler.sync_data(
                "main",
                vacancies["arrayFilled"].as_object().unwrap().clone(),
            );
        } else {
            reconciler
                .render(declaration(hidden, &vacancies["arrayFilled"]))
                .unwrap();
        }
        assert!(
            !reconciler
                .render(declaration(hidden, &vacancies["arrayReplaced"]))
                .unwrap()
                .is_empty()
        );
    }

    let mut switched = Reconciler::with_version([], WireVersion::V1);
    let writer = declaration(&maps["prospectiveWriter"], &maps["prospectiveBefore"]);
    switched.render(writer.clone()).unwrap();
    let error = switched
        .render(declaration(
            &maps["prospectiveRoot"],
            &vacancies["collectionChanged"],
        ))
        .unwrap_err();
    assert!(error.to_string().contains("integer row ID"));
    assert!(switched.render(writer).unwrap().is_empty());

    let mut parent = Reconciler::with_version([], WireVersion::V1);
    let mut parent_writer = declaration(&maps["prospectiveWriter"], &vacancies["parentBefore"]);
    parent_writer.root.props.get_mut("value").unwrap()["path"] = json!("/parent/rows/0/name");
    let mut parent_view = declaration(&maps["prospectiveRoot"], &vacancies["parentBefore"]);
    parent_view.root.slots[0].data_path = Some("/parent/rows".to_owned());
    parent.render(parent_writer).unwrap();
    parent.render(parent_view.clone()).unwrap();
    parent.sync_data(
        "main",
        vacancies["parentConfirmed"].as_object().unwrap().clone(),
    );
    assert!(parent.render(parent_view).unwrap().is_empty());

    let mut reconciler = Reconciler::with_version([], WireVersion::V1);
    reconciler
        .render(declaration(&maps["readOnlyRoot"], &maps["hidden"]))
        .unwrap();
    let hidden = declaration(&views["loadingText"], &maps["hidden"]);
    reconciler.render(hidden.clone()).unwrap();
    reconciler.sync_data("main", maps["confirmed"].as_object().unwrap().clone());
    let update = reconciler.render(hidden).unwrap();
    assert_eq!(
        update[0]["updateDataModel"],
        json!({"surfaceId":"main", "path":"/n", "value":0})
    );

    let mut reconciler = Reconciler::with_version([], WireVersion::V1);
    let before = declaration(&views["mapWithName"], &maps["beforeRedirect"]);
    reconciler.render(before.clone()).unwrap();
    let error = reconciler
        .render(declaration(&views["redirectMap"], &maps["unsafeRedirect"]))
        .unwrap_err();
    assert!(error.to_string().contains("integer row ID"), "{error}");
    assert!(reconciler.render(before).unwrap().is_empty());
    let safe = declaration(&views["redirectMap"], &maps["safeRedirect"]);
    assert!(!reconciler.render(safe.clone()).unwrap().is_empty());
    assert!(reconciler.render(safe).unwrap().is_empty());

    let sources: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/data-model.json"
    ))
    .unwrap();
    let source = |name: &str| sources.iter().find(|v| v["name"] == name).unwrap();
    let reject = |error: omochi_ui::Error, c: &Value| {
        let omochi_ui::Error::Declaration(reason) = error else {
            panic!("unexpected error for {c}: {error}");
        };
        assert_eq!(reason, c["error"], "{c}");
    };
    for case in cases["rowIds"].as_array().unwrap() {
        let mut declaration: Declaration =
            serde_json::from_value(basic["declaration"].clone()).unwrap();
        declaration
            .data
            .insert("rows".into(), json!([{"id":case["value"]}]));
        let result = Reconciler::with_version([], WireVersion::V1).render(declaration);
        assert_eq!(result.is_ok(), case["valid"] == true, "{case}");
    }
    let patches = |messages: Vec<Value>| {
        messages
            .into_iter()
            .filter_map(|m| {
                m.get("updateDataModel")
                    .map(|p| json!([p["path"], p["value"]]))
            })
            .collect::<Vec<_>>()
    };
    let input = &cases["inputNamedId"];
    let mut form: Declaration = serde_json::from_value(basic["declaration"].clone()).unwrap();
    form.data = input["before"].as_object().unwrap().clone();
    let mut input_runtime = Reconciler::with_version([], WireVersion::V1);
    input_runtime.render(form.clone()).unwrap();
    input_runtime.sync_data(
        &form.surface_id,
        input["client"].as_object().unwrap().clone(),
    );
    assert_eq!(
        json!(patches(input_runtime.render(form).unwrap())),
        input["patches"]
    );

    for c in cases["transitions"].as_array().unwrap() {
        let mut r = Reconciler::with_version([], WireVersion::V1);
        let name = c["source"].as_str().unwrap();
        let view = cases["views"].get(name).unwrap_or_else(|| source(name));
        let mut previous: Declaration =
            serde_json::from_value(basic["declaration"].clone()).unwrap();
        previous.root = draft_view(&view["root"]);
        previous.data = c["before"].as_object().unwrap().clone();
        if let Some(locals) = c.get("locals") {
            previous.locals = serde_json::from_value(locals.clone()).unwrap();
        }
        r.render(previous.clone()).unwrap();
        for i in 0..c["loading"].as_u64().unwrap() {
            let root = draft_view(&c.get("viaRoot").cloned().unwrap_or_else(
                || json!({"key":"root","component":"Text","props":{"text":format!("Loading {i}")}}),
            ));
            if let Some(data) = c["unsafeVia"].as_object() {
                let mut rejected = previous.clone();
                rejected.root = root.clone();
                rejected.data = data.clone();
                reject(r.render(rejected).unwrap_err(), c);
                assert!(r.render(previous.clone()).unwrap().is_empty());
            }
            previous.root = root;
            if let Some(locals) = c.get("viaLocals") {
                previous.locals = serde_json::from_value(locals.clone()).unwrap();
            }
            if let Some(data) = c["via"].as_object() {
                previous.data = data.clone();
            }
            let middle = patches(r.render(previous.clone()).unwrap());
            if let Some(expected) = c.get("loadingPatches") {
                assert_eq!(json!(middle), *expected);
            }
        }
        for step in c["steps"].as_array().into_iter().flatten() {
            previous.root = draft_view(&step["root"]);
            if let Some(data) = step["data"].as_object() {
                previous.data = data.clone();
            }
            assert_eq!(
                json!(patches(r.render(previous.clone()).unwrap())),
                step["patches"]
            );
        }
        for sync in c["syncs"].as_array().into_iter().flatten() {
            let data = sync.as_object().unwrap();
            r.sync_data("main", data.clone());
            previous.data = data.clone();
        }
        let mut confirm = previous.clone();
        let root = view.get("afterRoot").unwrap_or(&view["root"]);
        confirm.root = draft_view(root);
        if let Some(bad) = c["unsafe"].as_object() {
            let mut rejected = confirm.clone();
            if let Some(root) = c.get("unsafeRoot") {
                rejected.root = draft_view(root);
            }
            rejected.data = bad.clone();
            reject(r.render(rejected).unwrap_err(), c);
            assert!(r.render(previous).unwrap().is_empty());
        }
        confirm.data = c["retry"].as_object().unwrap().clone();
        assert_eq!(
            json!(patches(r.render(confirm).unwrap())),
            c["patches"],
            "{c}"
        );
    }
    for c in cases["rows"].as_array().unwrap() {
        let mut r = Reconciler::with_version([], WireVersion::V1);
        let mut edits: Declaration = serde_json::from_value(basic["declaration"].clone()).unwrap();
        edits.root = draft_view(&source("edit a sibling column")["root"]);
        edits.data = json!({"rows":c["before"]}).as_object().unwrap().clone();
        r.render(edits.clone()).unwrap();
        let mut update = edits.clone();
        update.data.insert("rows".into(), c["after"].clone());
        if c["patches"].is_null() {
            reject(r.render(update).unwrap_err(), c);
            assert!(r.render(edits).unwrap().is_empty());
        } else {
            assert_eq!(
                json!(patches(r.render(update).unwrap())),
                c["patches"],
                "{c}"
            );
        }
    }
}
