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
            format!(r#"ExpressionChoice<{{ "{sdk}": string }} & {name}>"#)
        );
        let alternative = json!({"type":"object","required":[wire]});
        let union = json!({"oneOf":[reference, alternative]});
        assert_eq!(
            ty(&union, Language::Ts).unwrap(),
            format!(r#"ExpressionChoice<{name}, {{ "{wire}": unknown }}>"#)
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
    let expected = r#"{ "source"?: ExpressionChoice<DataBinding>; "summary"?: ExpressionChoice<{ "call": "getName" }> } & { "source"?: ExpressionChoice<{ "path": "/name" }>; "summary"?: ExpressionChoice<FunctionCall> }"#;
    assert_eq!(ty(&opts, Language::Ts).unwrap(), expected);
    let mut sites = Sites::new();
    wire_sites(&opts, "opts", &mut sites).unwrap();
    assert_eq!(sites["opts.source"], "expression");
    assert_eq!(sites["opts.summary"], "expression");
}

#[test]
fn bundled_and_direct_refs_share_local_bases_under_symbolic_ids() {
    let dir = tempfile::tempdir().unwrap();
    let schemas = dir.path().join("schemas");
    std::fs::create_dir(&schemas).unwrap();
    std::fs::write(dir.path().join("target.json"), r#"{"type":"string"}"#).unwrap();
    std::fs::write(schemas.join("target.json"), common_ref("Child").to_string()).unwrap();
    std::fs::write(schemas.join("alias.json"), r#"{"$ref":"target.json"}"#).unwrap();
    let mut catalog = json!({
        "$defs": {"card": {
            "$id":"schemas/card.json",
            "$defs":{"inner":{"$id":"more/inner.json","$ref":"../alias.json"}},
            "type":"object","properties":{"target":{"$ref":"target.json"}}
        }},
        "components": {"Panel":{"properties":{
            "direct":{"$ref":"schemas/target.json"},
            "nested":{"$ref":"schemas/card.json","properties":{"other":{"$ref":"target.json"}}},
            "pointer":{"$ref":"#/$defs/card/properties/target"},
            "inner":{"$ref":"schemas/more/inner.json"},
            "deep":{"$ref":"#/$defs/card/$defs/inner"}
        }}}
    });
    let path = dir.path().join("catalog.json");
    for base in [
        None,
        Some("https://example.org/remote/catalog.json"),
        Some("urn:test:catalog"),
    ] {
        if let Some(id) = base {
            catalog["$id"] = json!(id);
        }
        let resolved = resolve(&catalog, &path).unwrap();
        let props = &resolved["components"]["Panel"]["properties"];
        for key in ["direct", "inner", "deep", "pointer"] {
            assert_eq!(props[key], common_ref("Child"), "{base:?} {key}");
        }
        assert_eq!(
            props["nested"]["allOf"][0]["properties"]["target"],
            common_ref("Child")
        );
        assert_eq!(
            props["nested"]["allOf"][1]["properties"]["other"]["type"],
            "string"
        );
    }
    // A missing nested target must not silently select the root file.
    std::fs::remove_file(schemas.join("target.json")).unwrap();
    assert!(resolve(&catalog, &path).is_err());
}

#[test]
fn nullable_expression_constraints_follow_all_non_null_branches() {
    for (name, wire, key) in [
        ("DataBinding", "@path", "path"),
        ("FunctionCall", "@call", "call"),
    ] {
        for keyword in ["oneOf", "anyOf"] {
            let constraint =
                json!({"type":"object","properties":{(wire):{"enum":["only"]}},"required":[wire]});
            let nullable = json!({keyword:[common_ref(name),{"enum":[null]}]});
            let mut adjacent = constraint.clone();
            adjacent[keyword] = nullable[keyword].clone();
            for schema in [
                adjacent,
                json!({"allOf":[nullable,constraint]}),
                json!({"allOf":[constraint,nullable]}),
                json!({"allOf":[{keyword:[common_ref(name),{"allOf":[common_ref(name),{"type":"object"}]},{"enum":[null]}]},constraint]}),
            ] {
                let ty = ty(&schema, Language::Ts).unwrap();
                assert!(ty.contains(&format!(r#""{key}": "only""#)), "{ty}");
                assert!(!ty.contains(wire), "{ty}");
                let mut sites = Sites::new();
                wire_sites(&schema, "field", &mut sites).unwrap();
                assert_eq!(sites["field"], "expression");
            }
        }
    }
}

#[test]
fn generated_outputs_track_transitive_refs_without_writes_during_check() {
    let dir = tempfile::tempdir().unwrap();
    let schemas = dir.path().join("schemas");
    std::fs::create_dir(&schemas).unwrap();
    let input = dir.path().join("catalog.json");
    let target = schemas.join("target.json");
    std::fs::write(&target, common_ref("Child").to_string()).unwrap();
    let catalog = json!({
        "$id":"https://example.org/catalog.json",
        "$defs":{"card":{"$id":"schemas/card.json","$ref":"target.json"}},
        "components":{"Card":{"properties":{"target":{"$ref":"schemas/card.json"}}}}
    });
    std::fs::write(&input, catalog.to_string()).unwrap();
    let [ts, py, rs] = ["ts", "py", "rs"].map(|ext| dir.path().join(format!("catalog.{ext}")));
    let generate_all = |check| {
        generate(Options {
            catalog: input.clone(),
            name: None,
            check,
            typescript: Some(ts.clone()),
            python: Some(py.clone()),
            rust: Some(rs.clone()),
        })
    };
    let contents = || {
        [&ts, &py, &rs]
            .map(std::fs::read_to_string)
            .map(Result::unwrap)
    };
    generate_all(false).unwrap();
    let before = contents();
    assert!(before.iter().all(|s| s.contains(r#""target", "child""#)));
    generate_all(true).unwrap();
    generate_all(false).unwrap();
    assert_eq!(before, contents());
    std::fs::write(&target, r#"{"type":"string"}"#).unwrap();
    assert!(generate_all(true).is_err());
    assert_eq!(before, contents());
    generate_all(false).unwrap();
    let plain = contents();
    assert!(plain.iter().all(|s| !s.contains(r#""target", "child""#)));
    std::fs::remove_file(&rs).unwrap();
    assert!(generate_all(true).is_err());
    assert!(!rs.exists());
    generate_all(false).unwrap();

    let mut duplicate = catalog.clone();
    duplicate["$defs"]["alias"] = json!({"$id":"schemas/./card.json"});
    for (source, expected) in [
        (duplicate, "duplicate schema resource"),
        (
            json!({"components":{"Card":{"properties":{"target":{"$ref":"https://example.org/missing.json"}}}}}),
            "missing.json",
        ),
        (
            json!({"components":{"Card":{"properties":{"target":{"oneOf":[common_ref("Child"),{"type":"string"}]}}}}}),
            "ambiguous oneOf",
        ),
        (
            json!({"components":{"Card":{"properties":{"target":{"anyOf":[common_ref("DataBinding"),{"type":"object","properties":{"@path":{"type":"string"}}}]}}}}}),
            "ambiguous anyOf",
        ),
    ] {
        std::fs::write(&input, source.to_string()).unwrap();
        let error = format!("{:#}", generate_all(false).unwrap_err());
        assert!(error.contains(expected), "{error}");
        if expected != "duplicate schema resource" {
            assert!(
                error.contains("Card") && error.contains("target"),
                "{error}"
            );
        }
        assert_eq!(plain, contents());
    }
}

#[test]
fn constraints_follow_a_shared_field_across_alternative_containers() {
    let entry = json!({"type":"object","properties":{"item":common_ref("DataBinding")}});
    let tagged = json!({"type":"object","properties":{"item":common_ref("DataBinding"),"tag":{"enum":["x"]}}});
    let limit = json!({"type":"object","properties":{"item":{"type":"object","properties":{"@path":{"enum":["/name"]}},"required":["@path"]}}});
    for branches in [json!([entry, tagged]), json!([tagged, entry])] {
        let schema = json!({"allOf":[{"anyOf":branches}, limit]});
        let prop = Property::analyze("opts".to_owned(), schema, true, false).unwrap();
        let kind = prop.kind.render(Language::Ts);
        assert!(kind.contains(r#""path": "/name""#), "{kind}");
        assert_eq!(prop.sites["opts.item"], "expression");
    }
}

#[test]
fn adjacent_unions_share_their_common_expression_role() {
    let binding = common_ref("DataBinding");
    let roles = json!({"anyOf":[binding,{"allOf":[binding,{"type":"object"}]}]});
    let limit = |value: &str| json!({"type":"object","required":["@path"],"properties":{"@path":{"enum":[value]}}});
    let paths = json!({"anyOf":[limit("/a"),limit("/b")]});
    for all in [json!([roles, paths]), json!([paths, roles])] {
        let schema = json!({"allOf":all});
        let prop = Property::analyze("selection".into(), schema, true, false).unwrap();
        let kind = prop.kind.render(Language::Ts);
        assert!(
            kind.contains(r#""path": "/a""#) && kind.contains(r#""path": "/b""#),
            "{kind}"
        );
        assert_eq!(prop.sites["selection"], "expression");
    }
}

#[test]
fn required_dictionary_keys_use_the_entry_schema() {
    let schema = json!({"type":"object","required":["chosen"],"additionalProperties":common_ref("DataBinding")});
    let prop = Property::analyze("entry".into(), schema, true, false).unwrap();
    assert_eq!(
        prop.kind.render(Language::Ts),
        r#"{ "chosen": ExpressionChoice<DataBinding>; [key: string]: ExpressionChoice<DataBinding> }"#
    );
    assert_eq!(prop.sites["entry.~3"], "expression");
}

#[test]
fn external_alias_can_reference_a_bundled_resource() {
    let dir = tempfile::tempdir().unwrap();
    let schemas = dir.path().join("schemas");
    std::fs::create_dir(&schemas).unwrap();
    std::fs::write(
        schemas.join("alias.json"),
        r##"{"$ref":"card.json#/$defs/target"}"##,
    )
    .unwrap();
    let input = json!({
        "$id":"https://example.org/catalog.json",
        "$defs":{"card":{"$id":"schemas/card.json","$defs":{"target":common_ref("Child")}}},
        "properties":{"alias":{"$ref":"schemas/alias.json"}}
    });
    let data = resolve(&input, &dir.path().join("catalog.json")).unwrap();
    assert_eq!(data["properties"]["alias"], common_ref("Child"));
}
