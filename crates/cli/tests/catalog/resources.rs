use super::*;

#[test]
fn external_refs_follow_the_bundled_file_resource_directory() {
    let dir = tempfile::tempdir().unwrap();
    let schemas = dir.path().join("schemas");
    std::fs::create_dir(&schemas).unwrap();
    std::fs::write(dir.path().join("target.json"), r#"{"type":"string"}"#).unwrap();
    std::fs::write(schemas.join("target.json"), common_ref("Child").to_string()).unwrap();
    let catalog = json!({
        "$defs": {"card": {
            "$id":"schemas/card.json",
            "properties":{"target":{"$ref":"target.json"}}
        }},
        "components": {
            "Card":{"$ref":"schemas/card.json"},
            "Direct":{"properties":{"target":{"$ref":"target.json"}}}
        }
    });
    let resolved = resolve(&catalog, &dir.path().join("catalog.json")).unwrap();
    let components = &resolved["components"];
    assert_eq!(
        components["Card"]["properties"]["target"],
        common_ref("Child")
    );
    assert_eq!(
        components["Direct"]["properties"]["target"]["type"],
        "string"
    );
    let model = model(resolved, None, String::new()).unwrap();
    for lang in [Language::Ts, Language::Py, Language::Rs] {
        let code = render(&model, lang).unwrap();
        assert_eq!(code.matches(r#""target", "child""#).count(), 1, "{code}");
    }
}

#[test]
fn expression_constraints_follow_nested_conjuncts_but_not_union_alternatives() {
    for (name, wire, sdk) in [
        ("DataBinding", "@path", "path"),
        ("FunctionCall", "@call", "call"),
    ] {
        let reference = common_ref(name);
        let constraint = json!({"properties":{(wire):{"type":"string"}}, "required":[wire]});
        let layered = json!({"allOf":[constraint, {"allOf":[reference]}]});
        assert_eq!(
            ty(&layered, Language::Ts).unwrap(),
            format!(r#"{{ "{sdk}": string }} & {name}"#)
        );
        let alternative = json!({"type":"object","required":[wire]});
        let union = json!({"oneOf":[reference, alternative]});
        assert_eq!(
            ty(&union, Language::Ts).unwrap(),
            format!(r#"{name} | {{ "{wire}": unknown }}"#)
        );
    }
}

#[test]
fn expression_constraints_follow_properties_split_across_object_layers() {
    let opts = json!({"allOf":[
        {"type":"object","properties":{
            "source":common_ref("DataBinding"),
            "summary":{"properties":{"@call":{"enum":["getName"]}},"required":["@call"]}
        }},
        {"type":"object","properties":{
            "source":{"type":"object","properties":{"@path":{"enum":["/name"]}},"required":["@path"]},
            "summary":common_ref("FunctionCall")
        }}
    ]});
    let expected = r#"{ "source"?: DataBinding; "summary"?: { "call": "getName" } } & { "source"?: { "path": "/name" }; "summary"?: FunctionCall }"#;
    assert_eq!(ty(&opts, Language::Ts).unwrap(), expected);
    let mut sites = Sites::new();
    wire_sites(&opts, "opts", &mut sites).unwrap();
    assert_eq!(sites["opts.source"], "expression");
    assert_eq!(sites["opts.summary"], "expression");
}
