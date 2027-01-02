use crate::{CatalogSites, Error, JsonObject, Node, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;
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
        Value::Object(obj) if is_call(obj) => {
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

#[derive(Default)]
struct IndexScope {
    uses_index: bool,
    children: Vec<String>,
    templates: Vec<String>,
}

fn validate_calls(value: &Value, catalog: &str, scope: &mut IndexScope) -> Result<()> {
    match value {
        Value::Object(o) => {
            if let Some(call) = value["@call"].as_str() {
                if o.get("catalogId").is_some_and(|v| v != catalog) {
                    return Err(Error::Declaration("function catalog mismatch".into()));
                }
                if call == "@index" && !o.contains_key("catalogId") {
                    if !value["args"].as_object().is_some_and(|args| {
                        args.iter().all(|(key, offset)| {
                            key == "offset"
                                && (offset.is_number()
                                    || offset["@path"].is_string()
                                    || offset["@call"].is_string())
                        })
                    }) {
                        return Err(Error::Declaration("invalid @index arguments".into()));
                    }
                    scope.uses_index = true;
                } else if !crate::valid_identifier(call) {
                    return Err(Error::Declaration("invalid function name".into()));
                }
                if value["args"]
                    .as_object()
                    .is_some_and(|args| args.keys().any(|k| !crate::valid_identifier(k)))
                {
                    return Err(Error::Declaration("invalid argument name".into()));
                }
            }
            for v in o.values() {
                validate_calls(v, catalog, scope)?
            }
        }
        Value::Array(a) => {
            for v in a {
                validate_calls(v, catalog, scope)?
            }
        }
        _ => {}
    }
    Ok(())
}

fn child(value: &mut Value, scope: &mut IndexScope, template: bool) -> Result<()> {
    if let Some(id) = value.as_str() {
        if id.is_empty() {
            return Err(Error::Declaration("invalid component key".into()));
        }
        let encoded = component_id(id);
        if template {
            scope.templates.push(encoded.clone());
        } else {
            scope.children.push(encoded.clone());
        }
        *value = encoded.into();
    }
    Ok(())
}

fn segment(key: &str) -> String {
    key.replace('~', "~0").replace('.', "~1").replace('*', "~2")
}

fn strict_expression_site(role: &str) -> bool {
    matches!(
        role,
        "binding"
            | "nullable-binding"
            | "binding-value"
            | "call"
            | "nullable-call"
            | "call-value"
            | "expression-object"
            | "nullable-expression-object"
            | "expression-value"
    )
}

fn is_call(obj: &JsonObject) -> bool {
    obj.get("call").is_some_and(Value::is_string)
        && obj.get("args").is_some_and(Value::is_object)
        && obj
            .keys()
            .all(|key| matches!(key.as_str(), "call" | "args" | "returnType" | "catalogId"))
}

fn check_bindings(path: &str, value: &Value, roles: &[(&str, &str)]) -> Result<()> {
    let binding = value
        .as_object()
        .is_some_and(|obj| obj.len() == 1 && value["path"].is_string());
    let call = value.as_object().is_some_and(is_call);
    if call
        && roles
            .iter()
            .any(|(site, role)| *role == "check-condition" && *site == format!("{path}.~5"))
        && value.get("returnType").is_some_and(|hint| {
            !matches!(hint.as_str(), Some("boolean" | "validationResult" | "any"))
        })
    {
        return Err(Error::Declaration("invalid function return type".into()));
    }
    if let Some((_, role)) = roles
        .iter()
        .find(|(site, role)| *site == path && strict_expression_site(role))
    {
        match value.as_object() {
            Some(_) => {
                let invalid = if binding {
                    role.contains("call")
                } else {
                    role.contains("binding") || !call
                };
                if invalid {
                    return Err(Error::Declaration(
                        "invalid binding or function call".into(),
                    ));
                }
            }
            None if role.ends_with("-value")
                || (value.is_null() && role.starts_with("nullable-")) => {}
            None => return Err(Error::Declaration("invalid expression value".into())),
        }
    }
    if binding
        && roles.iter().any(|(site, role)| {
            *site == path && (*role == "expression" || strict_expression_site(role))
        })
    {
        return Ok(());
    }
    let role_below = |prefix: &str| {
        roles.iter().any(|(site, role)| {
            site.starts_with(prefix) && (strict_expression_site(role) || *role == "check-condition")
        })
    };
    let mut prefix = format!("{path}.");
    if !role_below(&prefix) {
        return Ok(());
    }
    if let Some(items) = value.as_array() {
        for item in items {
            check_bindings(&format!("{prefix}*"), item, roles)?;
        }
    } else if let Some(fields) = value.as_object() {
        let record_prefix = format!("{prefix}~4.");
        if !call && role_below(&record_prefix) {
            prefix = record_prefix;
        }
        let selected = call
            .then(|| format!("{prefix}~6.{}.", segment(fields["call"].as_str().unwrap())))
            .filter(|selected| role_below(selected));
        for (key, item) in fields {
            for prefix in std::iter::once(&prefix).chain(selected.iter()) {
                let exact = format!("{prefix}{}", segment(key));
                let extra = format!("{prefix}~3");
                let field = if roles.iter().any(|(site, _)| *site == extra)
                    && !roles.iter().any(|(site, _)| *site == exact)
                {
                    &extra
                } else {
                    &exact
                };
                check_bindings(field, item, roles)?;
            }
        }
    }
    Ok(())
}

fn encode(
    path: &str,
    value: &mut Value,
    component: &str,
    catalog: &str,
    roles: &[(&str, &str)],
    scope: &mut IndexScope,
) -> Result<()> {
    let kind = roles
        .iter()
        .find(|(field, _)| *field == path)
        .map(|(_, kind)| *kind);
    if kind == Some("fields") {
        check_bindings(path, value, roles)?;
        if let Some(fields) = value.as_object_mut() {
            for argument in fields.values_mut() {
                *argument = expression(argument);
                validate_calls(argument, catalog, scope)?;
            }
        }
        return Ok(());
    }
    let site = format!("{component}.{path}");
    if kind.is_some_and(|kind| kind == "expression" || strict_expression_site(kind))
        || matches!(
            path,
            "@accessibility.label"
                | "@accessibility.description"
                | "@accessibility.hidden"
                | "@checks.*.condition"
                | "accessibility.label"
                | "accessibility.description"
                | "accessibility.hidden"
                | "checks.*.condition"
        ) && !roles
            .iter()
            .any(|(field, _)| Some(*field) == path.split('.').next())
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
        check_bindings(path, value, roles)?;
        *value = expression(value);
        return validate_calls(value, catalog, scope);
    }
    if kind == Some("children") {
        if let Some(items) = value.as_array_mut() {
            for item in items {
                child(item, scope, false)?;
            }
            return Ok(());
        }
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
        return child(
            value,
            scope,
            catalog == BASIC_V1 && path == "children.componentId",
        );
    }
    match value {
        Value::Object(o) => {
            for (k, v) in o {
                if kind == Some("children") && k == "componentId" {
                    child(v, scope, true)?;
                    continue;
                }
                let mut field = format!("{path}.{}", segment(k));
                if catalog == BASIC_V1 && path == "action.event.context" {
                    field = format!("{path}.*");
                } else if !roles.is_empty() {
                    let extra = format!("{path}.~3");
                    if roles.iter().any(|(site, _)| *site == extra)
                        && !roles.iter().any(|(site, _)| *site == field)
                    {
                        field = extra;
                    }
                }
                encode(&field, v, component, catalog, roles, scope)?
            }
        }
        Value::Array(a) => {
            for v in a {
                encode(&format!("{path}.*"), v, component, catalog, roles, scope)?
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
    scope: &mut IndexScope,
) -> Result<JsonObject> {
    props
        .iter()
        .map(|(name, v)| {
            let roles = if catalog == BASIC_V1 {
                &[][..]
            } else {
                sites.get(component).copied().unwrap_or_default()
            };
            let custom_field = |key: &str| roles.iter().any(|(field, _)| *field == key);
            let common = matches!(
                name.as_str(),
                "@accessibility" | "@checks" | "@metadata" | "@catalogId"
            ) && (custom_field(&name[1..]) || !props.contains_key(&name[1..]));
            if matches!(name.as_str(), "id" | "component") || name.starts_with('@') && !common {
                return Err(Error::Declaration("reserved component property".into()));
            }
            let custom = custom_field(name);
            if (name == "@catalogId" || name == "catalogId" && !custom) && v != catalog {
                return Err(Error::Declaration("component catalog mismatch".into()));
            }
            let mut value = v.clone();
            encode(&segment(name), &mut value, component, catalog, roles, scope)?;
            if custom {
                return Ok((name.clone(), value));
            }
            let key = match name.as_str() {
                "metadata" | "accessibility" | "checks" | "catalogId" => format!("@{name}"),
                _ => name.clone(),
            };
            Ok((key, value))
        })
        .collect()
}
pub fn encode_tree(node: &mut Node, catalog: &str, sites: &CatalogSites) -> Result<()> {
    let mut scopes = BTreeMap::new();
    visit(node, catalog, sites, &mut scopes)?;
    // A back edge to the current path is a cycle. A finished node may
    // still be referenced by other parents, even across template edges.
    let mut active = std::collections::BTreeSet::new();
    let mut done = std::collections::BTreeSet::new();
    for start in scopes.keys() {
        let mut stack = vec![(start, false)];
        while let Some((id, exit)) = stack.pop() {
            if done.contains(id) {
                continue;
            }
            if exit {
                active.remove(id);
                done.insert(id);
                continue;
            }
            let scope = scopes
                .get(id)
                .ok_or_else(|| Error::Declaration(format!("undefined child reference {id}")))?;
            if !active.insert(id) {
                return Err(Error::Declaration(format!("cyclic child reference {id}")));
            }
            stack.push((id, true));
            stack.extend(
                scope
                    .children
                    .iter()
                    .chain(&scope.templates)
                    .map(|child| (child, false)),
            );
        }
    }
    // Ordinary child IDs can alias template nodes. Follow only paths
    // that never cross a template edge, visiting each ID once.
    let mut pending = vec![node.key.clone()];
    let mut visited = std::collections::BTreeSet::new();
    while let Some(id) = pending.pop() {
        if visited.insert(id.clone()) {
            let scope = scopes
                .remove(&id)
                .ok_or_else(|| Error::Declaration(format!("undefined child reference {id}")))?;
            if scope.uses_index {
                return Err(Error::Declaration("@index outside a template".into()));
            }
            pending.extend(scope.children);
        }
    }
    Ok(())
}

fn visit(
    node: &mut Node,
    catalog: &str,
    sites: &CatalogSites,
    scopes: &mut BTreeMap<String, IndexScope>,
) -> Result<()> {
    if node.key.is_empty() {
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
        crate::wire::set_pointer(&mut node.props, &slot.path, Value::Null)?;
    }
    let mut scope = IndexScope::default();
    node.props = properties(&node.props, &node.component, catalog, sites, &mut scope)?;
    for slot in &mut node.slots {
        for child in &mut slot.nodes {
            visit(child, catalog, sites, scopes)?;
            if slot.kind == "template"
                || (catalog == BASIC_V1
                    && matches!(node.component.as_str(), "List" | "Column" | "Row")
                    && slot.path == "/children/componentId")
            {
                scope.templates.push(child.key.clone());
            } else {
                scope.children.push(child.key.clone());
            }
        }
    }
    if scopes.insert(node.key.clone(), scope).is_some() {
        return Err(Error::Declaration(format!(
            "duplicate component key {}",
            node.key
        )));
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
