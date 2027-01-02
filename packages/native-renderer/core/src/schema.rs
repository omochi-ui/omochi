//! Offline validators built from the upstream v0.9.1 schemas (see ../schema/LICENSE).
use serde_json::{Value, json};
use std::{collections::HashMap, sync::LazyLock};

fn bundled(source: &str, name: &str) -> Value {
    fn rebase(value: &mut Value, name: &str) {
        match value {
            Value::Object(map) => {
                if let Some(reference) = map.get_mut("$ref") {
                    let (document, fragment) = reference.as_str().unwrap().split_once('#').unwrap();
                    let target = match document {
                        "" => name,
                        "catalog.json" => "basic",
                        "https://a2ui.org/specification/v0_9/common_types.json" => "common",
                        _ => panic!("unexpected external catalog reference {document}"),
                    };
                    *reference = json!(format!("#/$defs/{target}{fragment}"));
                }
                for child in map.values_mut() {
                    rebase(child, name);
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|child| rebase(child, name)),
            _ => {}
        }
    }
    let mut value: Value = serde_json::from_str(source).unwrap();
    value.as_object_mut().unwrap().remove("$id");
    value.as_object_mut().unwrap().remove("$schema");
    rebase(&mut value, name);
    value
}

// Basic bounds allow a space in addition to T/t, with a full zoned clock.
fn basic_datetime(value: &str) -> bool {
    static SHAPE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
        fancy_regex::Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}[Tt ][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:[Zz]|[+-][0-9]{2}:[0-9]{2})\z").unwrap()
    });
    !value.starts_with("0000")
        && SHAPE.is_match(value).unwrap_or(false)
        && crate::input_clock(value).is_some()
}

#[test]
fn validate_basic_datetime_bounds() {
    for (min, valid) in [
        ("2020-01-03 12:12:00Z", true),
        ("2020-01-03t12:12:00+01:00", true),
        ("2020-02-30 12:12:00Z", false),
        ("2020-01-03 12:12:00", false),
    ] {
        let field = json!({"id":"root","component":"DateTimeInput","enableDate":true,"enableTime":true,"value":"2026-02-04T12:12:00Z","min":min});
        assert_eq!(validate(&field).is_ok(), valid, "{min}");
    }
}

static VALIDATORS: LazyLock<HashMap<String, jsonschema::Validator>> = LazyLock::new(|| {
    let mut basic = bundled(include_str!("../schema/catalog.json"), "basic");
    basic["functions"]["openUrl"]["properties"]["args"]["properties"]["url"] = json!({
        "oneOf": [
            {"type":"string","format":"uri"},
            {"$ref":"#/$defs/common/$defs/DataBinding"},
            {"$ref":"#/$defs/common/$defs/FunctionCall"}
        ]
    });
    let mut common = bundled(include_str!("../schema/common_types.json"), "common");
    // These 1.0 properties survive conversion to the normalized names used
    // by the offline validators. Display-only extensions are added later.
    let string = json!({"$ref":"#/$defs/common/$defs/DynamicString"});
    basic["components"]["Text"]["allOf"][2]["properties"]["variant"]["enum"] =
        json!(["caption", "body"]);
    basic["components"]["Icon"]["allOf"][2]["properties"]["name"]["oneOf"][1]["properties"]["svgPath"] =
        string.clone();
    let text_field = &mut basic["components"]["TextField"]["allOf"][3];
    text_field["properties"]
        .as_object_mut()
        .unwrap()
        .remove("validationRegexp");
    text_field["required"] = json!(["component", "label", "value"]);
    text_field["properties"]["placeholder"] = string.clone();
    basic["components"]["Slider"]["allOf"][3]["properties"]["steps"] =
        json!({"type":"integer","minimum":1});
    basic["components"]["Video"]["allOf"][2]["properties"]["posterUrl"] = string.clone();
    common["$defs"]["Action"]["oneOf"][0]["properties"]["event"]["properties"]["userMessage"] =
        string.clone();
    basic["functions"]["length"]["properties"]["args"]["properties"]["value"] = json!({"anyOf":[string,{"type":"array","items":{"$ref":"#/$defs/common/$defs/DynamicValue"}}]});
    basic["$defs"]["anyFunction"]["oneOf"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "type":"object","required":["call"],"additionalProperties":false,
            "properties":{
                "call":{"const":"@index"},
                "args":{"type":"object","additionalProperties":false,
                        "properties":{"offset":{"$ref":"#/$defs/common/$defs/DynamicNumber"}}}
            }
        }));
    // In 1.0 a rule can use a message from the evaluated ValidationResult.
    common["$defs"]["CheckRule"]["required"] = json!(["condition"]);
    // Preserve the SDK's nested JSON action inputs and object construction helpers.
    let choices = common["$defs"]["DynamicValue"]["oneOf"]
        .as_array_mut()
        .unwrap();
    for choice in choices.iter_mut() {
        if choice["type"] == "array" {
            choice["items"] = json!({"$ref":"#/$defs/common/$defs/DynamicValue"});
        }
    }
    choices.push(json!({"type":"null"}));
    choices.push(json!({"type":"object","not":{"anyOf":[{"required":["path"]},{"required":["call"]}]},"additionalProperties":{"$ref":"#/$defs/common/$defs/DynamicValue"}}));
    // DynamicValue now covers literal objects too. The upstream untyped object
    // alternative would also accept malformed expressions inside SDK helpers.
    common["$defs"]["FunctionCall"]["properties"]["args"]["additionalProperties"] =
        json!({"$ref":"#/$defs/common/$defs/DynamicValue"});
    // Bindings and calls can supply an entire collection, tuple or key.
    // FunctionCall above already validates the expression itself recursively.
    let expression = json!({"type":"object","anyOf":[{"required":["path"]},{"required":["call"]}]});
    let dynamic = |literal: Value| json!({"anyOf":[literal, expression]});
    let key = dynamic(json!({"type":"string"}));
    let pair = dynamic(json!({"type":"array","minItems":2,"maxItems":2,"prefixItems":[key]}));
    let entries = dynamic(json!({"type":"array","items":pair}));
    let objects = dynamic(json!({"type":"array","items":{"type":"object"}}));
    for (name, args) in [
        ("omochiNull", json!({"type":"object"})),
        (
            "omochiObjectFromEntries",
            json!({"type":"object","properties":{"entries":entries},"required":["entries"]}),
        ),
        (
            "omochiMergeObjects",
            json!({
                "type":"object", "additionalProperties":false,
                "properties":{"entries":entries,"objects":objects},
                "oneOf":[{"required":["entries"]},{"required":["objects"]}]
            }),
        ),
    ] {
        basic["$defs"]["anyFunction"]["oneOf"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "properties":{"call":{"const":name},"args":args},
                "required":["call","args"]
            }));
    }
    let names: Vec<_> = basic["components"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let mut schema = json!({"$schema":"https://json-schema.org/draft/2020-12/schema","$defs":{"common":common,"basic":basic}});
    names
        .into_iter()
        .map(|name| {
            schema["$ref"] = json!(format!("#/$defs/basic/components/{name}"));
            let validator = jsonschema::options()
                .should_validate_formats(true)
                .with_format("date-time", basic_datetime)
                .with_format("time", |s| {
                    crate::split_input_datetime(s).0.is_empty() && crate::input_clock(s).is_some()
                })
                .build(&schema)
                .expect("bundled Basic Catalog schema");
            (name, validator)
        })
        .collect()
});

fn validate_paths(component: &Value) -> Result<(), String> {
    fn paths(value: &Value) -> Result<(), String> {
        if let Some(map) = value.as_object() {
            if let Some(p) = map.get("path") {
                let p = p.as_str().ok_or("invalid binding path")?;
                if p.split('~').skip(1).any(|s| !s.starts_with(['0', '1'])) {
                    return Err(format!("invalid JSON pointer escape in {p}"));
                }
                if map.len() != 1 && !map.contains_key("componentId") {
                    return Err("unexpected field in binding".into());
                }
            }
            for value in map.values() {
                paths(value)?;
            }
        } else if let Some(arr) = value.as_array() {
            for value in arr {
                paths(value)?;
            }
        }
        Ok(())
    }
    for (field, value) in component.as_object().unwrap() {
        if field == "action" {
            if let Some(ctx) = value.pointer("/event/context").and_then(Value::as_object) {
                for expr in ctx.values() {
                    paths(expr)?;
                }
            }
            if let Some(message) = value.pointer("/event/userMessage") {
                paths(message)?;
            }
            if let Some(call) = value.get("functionCall") {
                paths(call)?;
            }
        } else if field != "accessibility" {
            paths(value)?;
        } else {
            for field in ["label", "description", "hidden"] {
                if let Some(expr) = value.get(field) {
                    paths(expr)?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn validate(component: &Value) -> Result<(), (String, String)> {
    if component["component"] == "TextField" && component.get("value").is_none() {
        return Err(("/value".into(), "TextField requires value".into()));
    }
    let normalized = normalized_props(component.clone());
    let component = &normalized.fields;
    let kind = component["component"].as_str().unwrap_or("");
    let validator = VALIDATORS.get(kind).ok_or_else(|| {
        (
            "/component".into(),
            format!("unknown Basic Catalog component {kind}"),
        )
    })?;
    validator
        .validate(component)
        .map_err(|e| (e.instance_path().to_string(), e.to_string()))?;
    validate_paths(component).map_err(|message| (String::new(), message))
}

pub(super) struct ViewProps {
    pub fields: Value,
    pub uses_index: bool,
}

/// Translate wire expressions to the native view model. The snapshot retains
/// the original 1.0 keys for replay and validation.
fn normalized_props(mut node: Value) -> ViewProps {
    fn expression(value: &mut Value, uses_index: &mut bool) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(|v| expression(v, uses_index)),
            Value::Object(fields) => {
                *uses_index |= fields.get("@call").and_then(Value::as_str) == Some("@index");
                // The offline function schemas have no catalogId field. Only
                // elide an explicit reference to the active Basic catalog.
                if fields.get("@call").is_some_and(Value::is_string)
                    && fields
                        .get("catalogId")
                        .is_some_and(|id| id == crate::BASIC_CATALOG)
                {
                    fields.remove("catalogId");
                }
                // Protect literal path/call keys from the legacy view evaluator.
                // Decode these and doubled @ keys only when producing the result.
                for (key, mut child) in std::mem::take(fields) {
                    expression(&mut child, uses_index);
                    let name = match key.as_str() {
                        "@path" | "@call" => key[1..].to_owned(),
                        "path" | "call" => format!("@{key}"),
                        _ => key,
                    };
                    fields.insert(name, child);
                }
            }
            _ => {}
        }
    }
    let mut uses_index = false;
    if let Some(props) = node.as_object_mut() {
        props.remove("@catalogId");
        props.remove("@metadata");
        for name in ["accessibility", "checks"] {
            if let Some(v) = props.remove(&format!("@{name}")) {
                props.insert(name.into(), v);
            }
        }
        for (name, value) in props {
            // children.path belongs to the template, not an expression.
            if name == "children" {
                continue;
            }
            // The event context is a field map. Only its values are expressions.
            if name == "action"
                && let Some(event) = value.get_mut("event")
            {
                if let Some(fields) = event.get_mut("context").and_then(Value::as_object_mut) {
                    fields
                        .values_mut()
                        .for_each(|v| expression(v, &mut uses_index));
                }
                if let Some(message) = event.get_mut("userMessage") {
                    expression(message, &mut uses_index);
                }
            } else {
                expression(value, &mut uses_index);
            }
        }
    }
    ViewProps {
        fields: node,
        uses_index,
    }
}

/// Apply Omochi presentation hints only after validating the wire fields.
pub(super) fn view_props(mut node: Value) -> ViewProps {
    let metadata = node["@metadata"].take();
    let mut normalized = normalized_props(node);
    let view = &mut normalized.fields;
    let extensions = &metadata["extensions"];
    match view["component"].as_str() {
        Some("List") => {
            if let Some(style @ ("ordered" | "unordered" | "none")) =
                extensions["omochiListStyle"].as_str()
            {
                view["listStyle"] = json!(style);
            }
        }
        Some("Text") => {
            if let Some(heading @ ("h1" | "h2" | "h3" | "h4" | "h5")) =
                extensions["omochiHeading"].as_str()
            {
                view["variant"] = json!(heading);
            }
            if let Some(markdown) = extensions["omochiMarkdown"].as_bool() {
                view["omochiMarkdown"] = json!(markdown);
            }
        }
        _ => {}
    }
    normalized
}
