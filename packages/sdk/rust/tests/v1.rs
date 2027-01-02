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
            ("metadata", "literal"),
            ("targets.*", "child"),
            ("accessibility", "literal"),
            ("accessibility.label", "child"),
            ("checks", "literal"),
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
