use crate::{Error, JsonObject, Node, Result};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt::Write;

pub const BASIC_V1: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";

fn component_id(key: &str) -> String {
    if key == "root" {
        return key.into();
    }
    let mut id = String::from("x");
    for byte in key.bytes() {
        write!(id, "{byte:02x}").unwrap();
    }
    id
}

fn expression(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(expression).collect()),
        Value::Object(obj) if obj.len() == 1 && value["path"].is_string() => {
            json!({"@path":value["path"]})
        }
        Value::Object(obj)
            if value["call"].is_string()
                && value["args"].is_object()
                && obj.keys().all(|k| {
                    matches!(k.as_str(), "call" | "args" | "returnType" | "catalogId")
                }) =>
        {
            let mut result = json!({"@call":value["call"]});
            if let Some(args) = value["args"].as_object() {
                result["args"] = Value::Object(
                    args.iter()
                        .map(|(k, v)| (k.clone(), expression(v)))
                        .collect(),
                );
            }
            if let Some(id) = obj.get("catalogId") {
                result["catalogId"] = id.clone();
            }
            result
        }
        Value::Object(obj) => Value::Object(
            obj.iter()
                .map(|(k, v)| {
                    (
                        if k.starts_with('@') {
                            format!("@{k}")
                        } else {
                            k.clone()
                        },
                        expression(v),
                    )
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn validate_calls(value: &Value, catalog: &str, in_template: bool) -> Result<()> {
    match value {
        Value::Object(o) => {
            if !in_template && value["@call"] == "@index" {
                return Err(Error::Declaration("@index outside a template".into()));
            }
            if o.contains_key("@call") && o.get("catalogId").is_some_and(|v| v != catalog) {
                return Err(Error::Declaration("function catalog mismatch".into()));
            }
            for v in o.values() {
                validate_calls(v, catalog, in_template)?
            }
        }
        Value::Array(a) => {
            for v in a {
                validate_calls(v, catalog, in_template)?
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) type CatalogSites =
    std::collections::BTreeMap<&'static str, &'static [(&'static str, &'static str)]>;

fn child(value: &mut Value) -> Result<()> {
    if let Some(id) = value.as_str() {
        if id.is_empty() {
            return Err(Error::Declaration("invalid component key".into()));
        }
        *value = component_id(id).into();
    }
    Ok(())
}

fn encode(
    path: &str,
    value: &mut Value,
    component: &str,
    catalog: &str,
    kind: Option<&str>,
    in_template: bool,
) -> Result<()> {
    let site = format!("{component}.{path}");
    if kind == Some("expression")
        || matches!(
            path,
            "accessibility.label"
                | "accessibility.description"
                | "accessibility.hidden"
                | "checks.*.condition"
        )
        || catalog == BASIC_V1
            && matches!(
                site.as_str(),
                "Text.text"
                    | "Image.url"
                    | "Image.description"
                    | "Icon.name"
                    | "Video.url"
                    | "Video.posterUrl"
                    | "AudioPlayer.url"
                    | "AudioPlayer.description"
                    | "Tabs.tabs.*.title"
                    | "Button.action.functionCall"
                    | "Button.action.event.userMessage"
                    | "Button.action.event.context.*"
                    | "TextField.label"
                    | "TextField.value"
                    | "TextField.placeholder"
                    | "CheckBox.label"
                    | "CheckBox.value"
                    | "ChoicePicker.label"
                    | "ChoicePicker.value"
                    | "ChoicePicker.options.*.label"
                    | "Slider.label"
                    | "Slider.value"
                    | "DateTimeInput.label"
                    | "DateTimeInput.value"
                    | "DateTimeInput.min"
                    | "DateTimeInput.max"
            )
    {
        *value = expression(value);
        return validate_calls(value, catalog, in_template);
    }
    if kind == Some("children") {
        if let Some(items) = value.as_array_mut() {
            for item in items {
                child(item)?;
            }
        } else if let Some(id) = value.get_mut("componentId") {
            child(id)?;
        }
        return Ok(());
    }
    if kind == Some("child")
        || catalog == BASIC_V1
            && matches!(
                site.as_str(),
                "Row.children.*"
                    | "Column.children.*"
                    | "List.children.*"
                    | "Row.children.componentId"
                    | "Column.children.componentId"
                    | "List.children.componentId"
                    | "Card.child"
                    | "Tabs.tabs.*.child"
                    | "Modal.trigger"
                    | "Modal.content"
                    | "Button.child"
            )
    {
        return child(value);
    }
    match value {
        Value::Object(o) => {
            for (k, v) in o {
                let key = if path == "action.event.context" {
                    "*"
                } else {
                    k
                };
                encode(
                    &format!("{path}.{key}"),
                    v,
                    component,
                    catalog,
                    None,
                    in_template,
                )?
            }
        }
        Value::Array(a) => {
            for v in a {
                encode(
                    &format!("{path}.*"),
                    v,
                    component,
                    catalog,
                    None,
                    in_template,
                )?
            }
        }
        _ => {}
    }
    Ok(())
}
fn properties(
    props: &JsonObject,
    component: &str,
    catalog: &str,
    sites: &CatalogSites,
    in_template: bool,
) -> Result<JsonObject> {
    props
        .iter()
        .map(|(name, v)| {
            if matches!(name.as_str(), "id" | "component") || name.starts_with('@') {
                return Err(Error::Declaration("reserved component property".into()));
            }
            if name == "catalogId" && v != catalog {
                return Err(Error::Declaration("component catalog mismatch".into()));
            }
            let mut value = v.clone();
            let kind = if catalog == BASIC_V1 {
                None
            } else {
                sites.get(component).and_then(|entries| {
                    entries
                        .iter()
                        .find(|(key, _)| *key == name.as_str())
                        .map(|(_, kind)| *kind)
                })
            };
            encode(name, &mut value, component, catalog, kind, in_template)?;
            let key = match name.as_str() {
                "metadata" | "accessibility" | "checks" | "catalogId" => format!("@{name}"),
                _ => name.clone(),
            };
            Ok((key, value))
        })
        .collect()
}
pub fn encode_tree(
    node: &mut Node,
    seen: &mut BTreeSet<String>,
    catalog: &str,
    sites: &CatalogSites,
    in_template: bool,
) -> Result<()> {
    if node.key.is_empty() || !seen.insert(node.key.clone()) {
        return Err(Error::Declaration(format!(
            "invalid or duplicate component key {}",
            node.key
        )));
    }
    node.key = component_id(&node.key);
    let catalog = if catalog == crate::STANDARD_CATALOG {
        BASIC_V1
    } else {
        catalog
    };
    for slot in &node.slots {
        let head = slot
            .path
            .split('/')
            .nth(1)
            .unwrap_or_default()
            .replace("~1", "/")
            .replace("~0", "~");
        if matches!(head.as_str(), "id" | "component" | "@catalogId") {
            return Err(Error::Declaration("reserved slot".into()));
        }
    }
    node.props = properties(&node.props, &node.component, catalog, sites, in_template)?;
    for slot in &mut node.slots {
        for child in &mut slot.nodes {
            encode_tree(
                child,
                seen,
                catalog,
                sites,
                in_template || slot.kind == "template",
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_and_expressions() {
        let ids: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/a2ui-v1/component-ids.json"
        ))
        .unwrap();
        for case in ids {
            assert_eq!(component_id(case["key"].as_str().unwrap()), case["id"]);
        }
        let values: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/a2ui-v1/expressions.json"
        ))
        .unwrap();
        for case in values {
            assert_eq!(expression(&case["input"]), case["expected"]);
        }
    }
}
