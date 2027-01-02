use crate::validation_pattern::valid_pattern;
use crate::{CatalogSites, Error, JsonObject, Node, Result};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write;

pub use crate::snapshot::BASIC_V1;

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

fn is_call(obj: &JsonObject) -> bool {
    obj.get("call").is_some_and(Value::is_string)
        && obj.get("args").is_some_and(Value::is_object)
        && obj
            .keys()
            .all(|k| matches!(k.as_str(), "call" | "args" | "returnType" | "catalogId"))
}

// A computed template or an embedded call can read any draft.
fn format_paths(value: &Value) -> Vec<String> {
    // Match ECMAScript whitespace, including BOM but excluding NEXT LINE.
    let space = |c: char| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace());
    let Some(template) = value.as_str() else {
        return vec!["/".into()];
    };
    let mut paths = Vec::new();
    for part in template.replace(r"\${", "").split("${").skip(1) {
        let Some((token, _)) = part.split_once('}') else {
            return vec!["/".into()];
        };
        let path = token.trim_matches(space);
        // Computed templates and unsupported argument syntax read the root.
        if let Some(call) = path.strip_suffix(')') {
            let Some((name, args)) = call.split_once('(') else {
                return vec!["/".into()];
            };
            let name = name.trim_end_matches(space);
            if name == "formatString" || extension(name) {
                return vec!["/".into()];
            }
            for arg in args.split(',') {
                let Some((key, binding)) = arg.split_once(':') else {
                    return vec!["/".into()];
                };
                if !crate::valid_identifier(key.trim_matches(space)) {
                    return vec!["/".into()];
                }
                paths.push(binding.trim_matches(space).to_owned());
            }
        } else {
            paths.push(path.to_owned());
        }
    }
    for path in &paths {
        if path.is_empty()
            || !path
                .chars()
                .all(|c| unicode_ident::is_xid_continue(c) || "./-".contains(c))
        {
            return vec!["/".into()];
        }
    }
    paths
}

fn expression(value: &Value, scope: &mut IndexScope, on_press: bool) -> Value {
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| expression(item, scope, on_press))
                .collect(),
        ),
        Value::Object(obj) if obj.len() == 1 && value["path"].is_string() => {
            if on_press {
                scope
                    .submitted
                    .push(value["path"].as_str().unwrap().to_owned());
            }
            json!({"@path":value["path"]})
        }
        Value::Object(obj) if is_call(obj) => {
            scope.needs_merge |= value["call"] == "omochiMergeObjects";
            let mut result = json!({"@call":value["call"]});
            if on_press && value["call"] == "formatString" {
                scope
                    .submitted
                    .extend(format_paths(&value["args"]["value"]));
            }
            if let Some(args) = value["args"].as_object() {
                result["args"] = Value::Object(
                    args.iter()
                        .map(|(k, v)| (k.clone(), expression(v, scope, on_press)))
                        .collect(),
                );
            }
            if let Some(project) = scope.project_hints
                && value["call"] == "omochiMergeObjects"
                && let Some(sources) = value["args"]["objects"].as_array()
            {
                // Include guaranteed keys at their own merge, retaining all argument reads.
                for source in sources {
                    if source.as_object().is_some_and(is_call)
                        && source["call"].as_str().is_some_and(project)
                        && source["returnType"] == "validationResult"
                    {
                        result["args"]["objects"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"valid":true}));
                    }
                }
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
                        expression(v, scope, on_press),
                    )
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}

#[derive(Clone, Default)]
pub(crate) struct IndexScope {
    button_context: bool,
    pub(crate) needs_merge: bool,
    capabilities_only: bool,
    uses_index: bool,
    pub(crate) binding: Option<String>,
    pub(crate) submitted: Vec<String>,
    pub(crate) children: Vec<String>,
    pub(crate) templates: Vec<(String, String)>,
    rejects_root_check: bool,
    pub(crate) hinted_checks: Vec<Value>,
    project_hints: Option<fn(&str) -> bool>,
    providers: usize,
}

fn validate_calls(value: &Value, catalog: &str, scope: &mut IndexScope) -> Result<()> {
    match value {
        Value::Object(o) => {
            if let Some(call) = value["@call"].as_str() {
                if o.get("catalogId").is_some_and(|v| v != catalog) {
                    return Err(Error::Declaration("function catalog mismatch".into()));
                }
                if call == "@index" && !o.contains_key("catalogId") {
                    if !crate::snapshot::expression(value) {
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
            if catalog == BASIC_V1
                && value["@call"] == "regex"
                && !value["args"]["pattern"].as_str().is_some_and(valid_pattern)
            {
                return Err(Error::Declaration("invalid regex check".into()));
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

fn child(value: &mut Value, scope: &mut IndexScope, template: Option<String>) -> Result<()> {
    if scope.capabilities_only {
        return Ok(());
    }
    if let Some(id) = value.as_str() {
        if id.is_empty() {
            return Err(Error::Declaration("invalid component key".into()));
        }
        let encoded = component_id(id);
        if let Some(path) = template {
            scope.templates.push((encoded.clone(), path));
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

#[derive(PartialEq)]
enum Role {
    Action,
    Input,
    Condition,
    Boolean,
    Source,
    Object,
    Valid,
    Length,
    Number,
    NumberOrString,
    Array,
    Url,
}

fn argument_role(name: &str, key: &str) -> Role {
    if crate::snapshot::boolean_argument(name) == Some(key) {
        return Role::Boolean;
    }
    use crate::snapshot::StrictArgument;
    match crate::snapshot::strict_argument(name, key) {
        Some(StrictArgument::Length) => Role::Length,
        Some(StrictArgument::Url) => Role::Url,
        Some(StrictArgument::Number) => Role::Number,
        Some(StrictArgument::NumberOrString) => Role::NumberOrString,
        None => Role::Input,
    }
}

fn extension(name: &str) -> bool {
    !crate::snapshot::validation_call(name)
        && !crate::snapshot::non_condition_scalar(name)
        && !matches!(name, "and" | "or" | "not" | "omochiMergeObjects")
}

// Distinguish arbitrary object sources from validation result sources.
fn validate_hints(value: &Value, catalog: &str, scope: &mut IndexScope, role: Role) -> Result<()> {
    use Role::*;
    let Some(obj) = value.as_object() else {
        if matches!(role, Source | Object) {
            return Err(Error::Declaration("invalid merge operand".into()));
        }
        if let Some(items) = value.as_array() {
            for item in items {
                validate_hints(item, catalog, scope, Input)?;
            }
        }
        return Ok(());
    };
    if !is_call(obj) {
        for (key, item) in obj {
            validate_hints(
                item,
                catalog,
                scope,
                if role == Source && key == "valid" {
                    Valid
                } else {
                    Input
                },
            )?;
        }
        return Ok(());
    }
    let name = value["call"].as_str().unwrap();
    let args = value["args"].as_object().unwrap();
    let hint = value["returnType"].as_str();
    if role != Action && (hint == Some("void") || catalog == BASIC_V1 && name == "openUrl") {
        return Err(Error::Declaration(
            "void call outside Action.functionCall".into(),
        ));
    }
    if role == Condition
        && value.get("returnType").is_some()
        && !matches!(hint, Some("boolean" | "validationResult" | "any"))
        && !(name == "omochiMergeObjects" && hint == Some("object"))
    {
        return Err(Error::Declaration("invalid function return type".into()));
    }
    if name == "omochiMergeObjects" {
        let items = args
            .get("objects")
            .and_then(Value::as_array)
            .filter(|_| args.len() == 1)
            .ok_or_else(|| Error::Declaration("invalid merge objects arguments".into()))?;
        for source in items {
            validate_hints(
                source,
                catalog,
                scope,
                if matches!(role, Condition | Source) || (catalog == BASIC_V1 && role == Boolean) {
                    Source
                } else {
                    Object
                },
            )?;
        }
        return Ok(());
    }
    for (key, item) in args {
        let expected = if catalog == BASIC_V1 || name == "@index" {
            argument_role(name, key)
        } else {
            Input
        };
        if expected == Boolean
            && key == "values"
            && let Some(items) = item.as_array()
        {
            for operand in items {
                validate_hints(operand, catalog, scope, Boolean)?;
            }
        } else {
            validate_hints(item, catalog, scope, expected)?;
        }
    }
    let hint = if name == "@index" {
        Some("number")
    } else if catalog == BASIC_V1 && !extension(name) {
        return Ok(());
    } else {
        hint
    };
    if (role == Url
        && (value.get("returnType").is_some() || name == "@index")
        && !matches!(hint, Some("string" | "any")))
        || matches!(
            (&role, hint),
            (Number, Some("string"))
                | (
                    Number | NumberOrString,
                    Some("boolean" | "object" | "validationResult" | "array")
                )
                | (
                    Array,
                    Some("boolean" | "object" | "validationResult" | "number" | "string")
                )
                | (
                    Condition | Source | Object | Valid,
                    Some("string" | "number" | "array")
                )
                | (Source | Object, Some("boolean"))
                | (Valid, Some("object" | "validationResult"))
                | (
                    Length,
                    Some("number" | "boolean" | "object" | "validationResult")
                )
        )
    {
        return Err(Error::Declaration("invalid function return type".into()));
    }
    if (role == Source || (catalog == BASIC_V1 && role == Object))
        && hint == Some("validationResult")
    {
        scope.providers += 1;
    }
    Ok(())
}

fn validate_check_call(value: &Value, catalog: &str) -> Result<()> {
    if crate::snapshot::non_condition_call(value, false, catalog == BASIC_V1) {
        return Err(Error::Declaration(
            "invalid check condition return type".into(),
        ));
    }
    Ok(())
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

fn check_bindings(
    path: &str,
    value: &Value,
    roles: &[(&str, &str)],
    catalog: &str,
    scope: &mut IndexScope,
) -> Result<()> {
    let binding = value
        .as_object()
        .is_some_and(|obj| obj.len() == 1 && value["path"].is_string());
    let call = value.as_object().is_some_and(is_call);
    if call
        && roles
            .iter()
            .any(|(site, role)| *role == "check-condition" && *site == format!("{path}.~5"))
    {
        let mut check = IndexScope::default();
        validate_hints(value, catalog, &mut check, Role::Condition)?;
        if check.providers > 0 {
            check.project_hints = Some(if catalog == BASIC_V1 {
                extension
            } else {
                |name| name != "omochiMergeObjects"
            });
        }
        let condition = expression(value, &mut check, false);
        validate_check_call(&condition, catalog)?;
        scope.rejects_root_check |=
            crate::snapshot::non_condition_call(&condition, true, catalog == BASIC_V1);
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
            check_bindings(&format!("{prefix}*"), item, roles, catalog, scope)?;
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
                check_bindings(field, item, roles, catalog, scope)?;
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
        .map(|(_, kind)| *kind)
        .or_else(|| {
            (catalog != BASIC_V1
                && scope.button_context
                && !roles.contains(&("action", "literal"))
                && path == "action.event.context")
                .then_some("fields")
        });
    if kind == Some("fields") {
        if !scope.capabilities_only {
            check_bindings(path, value, roles, catalog, scope)?;
        }
        if let Some(fields) = value.as_object_mut() {
            for argument in fields.values_mut() {
                if !scope.capabilities_only {
                    validate_hints(argument, catalog, scope, Role::Input)?;
                }
                *argument = expression(argument, scope, !scope.capabilities_only);
                if !scope.capabilities_only {
                    validate_calls(argument, catalog, scope)?;
                }
            }
        }
        return Ok(());
    }
    let site = format!("{component}.{path}");
    let common = matches!(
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
        .any(|(field, _)| Some(*field) == path.split('.').next());
    if kind.is_some_and(|kind| kind == "expression" || strict_expression_site(kind))
        || common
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
        if scope.capabilities_only {
            expression(value, scope, false);
            return Ok(());
        }
        // Only generated Action sites pair these names with a context.
        let in_action = |suffix: &str| {
            path.strip_suffix(suffix).is_some_and(|base| {
                if catalog == BASIC_V1 {
                    return component == "Button" && base == "action";
                }
                let context = format!("{base}.event.context");
                roles.contains(&(context.as_str(), "fields"))
            })
        };
        let action = in_action(".functionCall");
        let check_path = format!("{path}.~5");
        let check = roles.contains(&(check_path.as_str(), "check-condition"))
            || path == "@checks.*.condition"
            || path == "checks.*.condition" && !roles.iter().any(|(field, _)| *field == "checks");
        let role = if action {
            Role::Action
        } else if check {
            Role::Condition
        } else if site == "CheckBox.value"
            || matches!(path, "@accessibility.hidden" | "accessibility.hidden")
        {
            Role::Boolean
        } else if catalog == BASIC_V1 && site == "Slider.value" {
            Role::Number
        } else if catalog == BASIC_V1 && site == "ChoicePicker.value" {
            Role::Array
        } else {
            Role::Input
        };
        let before = scope.providers;
        let check_result = matches!(role, Role::Condition | Role::Boolean);
        validate_hints(value, catalog, scope, role)?;
        let mut projected = None;
        if scope.providers != before {
            let mut projection = IndexScope {
                project_hints: Some(if catalog == BASIC_V1 {
                    extension
                } else {
                    |name| name != "omochiMergeObjects"
                }),
                ..Default::default()
            };
            let result = expression(value, &mut projection, false);
            if catalog == BASIC_V1 {
                scope.hinted_checks.push(if check_result {
                    result
                } else {
                    json!({"@call": "omochiMergeObjects","args":{"objects":[{"valid":true,"expression":result}]}})
                });
            } else {
                projected = Some(result);
            }
        }
        let encoded = expression(
            value,
            scope,
            catalog == BASIC_V1 || common || action || in_action(".event.userMessage"),
        );
        if path == "value" {
            scope.binding = encoded["@path"].as_str().map(str::to_owned);
        }
        if check {
            let condition = projected.as_ref().unwrap_or(&encoded);
            validate_check_call(condition, catalog)?;
            scope.rejects_root_check |=
                crate::snapshot::non_condition_call(condition, true, catalog == BASIC_V1);
        }
        check_bindings(path, value, roles, catalog, scope)?;
        *value = encoded;
        return validate_calls(value, catalog, scope);
    }
    let child_list = kind == Some("children")
        || catalog == BASIC_V1
            && matches!(
                site.as_str(),
                "Row.children" | "Column.children" | "List.children"
            );
    if child_list && let Some(items) = value.as_array_mut() {
        for item in items {
            child(item, scope, None)?;
        }
        return Ok(());
    }
    if kind == Some("child")
        || catalog == BASIC_V1
            && matches!(
                site.as_str(),
                "Card.child"
                    | "Tabs.tabs.*.child"
                    | "Modal.trigger"
                    | "Modal.content"
                    | "Button.child"
            )
    {
        return child(value, scope, None);
    }
    match value {
        Value::Object(o) => {
            let mut row_path = child_list.then(|| {
                o.get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            });
            for (k, v) in o {
                if child_list && k == "componentId" {
                    child(v, scope, row_path.take())?;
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
fn field_roles(
    catalog: &str,
    component: &str,
    sites: &CatalogSites,
) -> &'static [(&'static str, &'static str)] {
    if catalog == BASIC_V1 {
        &[]
    } else {
        sites.get(component).copied().unwrap_or_default()
    }
}

// Infer requirements at the encoder's expression sites before wire validation.
pub(crate) fn uses_object_merge(root: &Node, catalog: &str, sites: &CatalogSites) -> bool {
    let mut scope = IndexScope {
        capabilities_only: true,
        ..Default::default()
    };
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        scope.button_context = node.button_context;
        let roles = field_roles(catalog, &node.component, sites);
        for (name, value) in &node.props {
            encode(
                &segment(name),
                &mut value.clone(),
                &node.component,
                catalog,
                roles,
                &mut scope,
            )
            .expect("capability discovery does not validate");
            if scope.needs_merge {
                return true;
            }
        }
        pending.extend(node.slots.iter().flat_map(|slot| &slot.nodes));
    }
    false
}

fn properties(
    props: &JsonObject,
    component: &str,
    catalog: &str,
    sites: &CatalogSites,
    scope: &mut IndexScope,
) -> Result<JsonObject> {
    let roles = field_roles(catalog, component, sites);
    let custom_field = |name: &str| roles.iter().any(|(field, _)| *field == name);
    let providers = scope.providers;
    let encoded = props
        .iter()
        .map(|(name, v)| {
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
                return Ok((name.to_owned(), value));
            }
            let key = match name.as_str() {
                "metadata" | "accessibility" | "checks" | "catalogId" => format!("@{name}"),
                _ => name.to_owned(),
            };
            Ok((key, value))
        })
        .collect::<Result<JsonObject>>()?;
    if providers != scope.providers
        && catalog == BASIC_V1
        && component == "Button"
        && let Some(event) = props.get("action").and_then(|action| action.get("event"))
    {
        let mut projection = IndexScope {
            project_hints: Some(extension),
            ..Default::default()
        };
        let values = event.get("context").and_then(Value::as_object);
        let mut values: Vec<_> = values
            .into_iter()
            .flat_map(serde_json::Map::values)
            .map(|item| expression(item, &mut projection, false))
            .collect();
        if let Some(message) = event
            .get("userMessage")
            .filter(|message| message.as_object().is_some_and(is_call))
        {
            values.push(expression(message, &mut projection, false));
        }
        scope.hinted_checks.push(json!({
            "@call": "omochiMergeObjects", "args": {"objects": [{"valid": true, "values": values}]}
        }));
    }
    Ok(encoded)
}

fn dynamic(v: &Value) -> bool {
    v["@path"].is_string() || v["@call"].is_string()
}

fn basic(component: &str, props: &mut JsonObject) -> Result<()> {
    // Web Core rejects null expressions. A missing input resolves to null.
    if component == "Button" {
        if let Some(context) = props
            .get_mut("action")
            .and_then(|action| action.pointer_mut("/event/context"))
            .and_then(Value::as_object_mut)
            .filter(|ctx| ctx.get("input") == Some(&Value::Null))
        {
            context.remove("input");
        }
    }
    let extension = match component {
        "Text"
            if matches!(
                props.get("variant").and_then(Value::as_str),
                Some("h1" | "h2" | "h3" | "h4" | "h5")
            ) =>
        {
            Some(("omochiHeading", "variant"))
        }
        "List" if props.contains_key("listStyle") => Some(("omochiListStyle", "listStyle")),
        _ => None,
    };
    if let Some((key, field)) = extension {
        let value = props.remove(field).unwrap();
        let extensions = props
            .entry("@metadata")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .and_then(|map| {
                map.entry("extensions")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
            })
            .ok_or_else(|| Error::Declaration("invalid metadata".into()))?;
        if extensions.insert(key.into(), value).is_some() {
            return Err(Error::Declaration(format!("duplicate extension {key}")));
        }
    }
    if let Some(value) = props.get("value").filter(|value| !dynamic(value)) {
        let valid = match component {
            "TextField" | "DateTimeInput" => value.is_string(),
            "CheckBox" => value.is_boolean(),
            "Slider" => value.is_number(),
            "ChoicePicker" => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
            _ => true,
        };
        if !valid {
            return Err(Error::Declaration(format!("invalid {component} value")));
        }
    }
    if component == "TextField" {
        let value = props
            .get("value")
            .filter(|v| !v.is_null())
            .ok_or_else(|| Error::Declaration("TextField requires value".into()))?
            .clone();
        if let Some(pattern) = props.remove("validationRegexp") {
            let checks = props
                .entry("@checks")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .filter(|_| {
                    value["@path"].is_string() && pattern.as_str().is_some_and(valid_pattern)
                })
                .ok_or_else(|| Error::Declaration("invalid TextField check".into()))?;
            checks.push(
                json!({"condition":{"@call":"regex","args":{"value":value,"pattern":pattern}}}),
            );
        }
    }
    if props.contains_key("isValid") || props.contains_key("validationErrors") {
        let invalid =
            || Error::Declaration("invalid isValid/validationErrors, use checks instead".into());
        let errors = props
            .remove("validationErrors")
            .unwrap_or_else(|| json!([]));
        let errors = errors
            .as_array()
            .filter(|v| v.iter().all(Value::is_string))
            .ok_or_else(invalid)?;
        let valid = props
            .remove("isValid")
            .unwrap_or(Value::Bool(errors.is_empty()))
            .as_bool()
            .filter(|v| !v || errors.is_empty())
            .ok_or_else(invalid)?;
        let checks = props
            .entry("@checks")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(invalid)?;
        let condition = json!({"@call":"not","args":{"value":!valid}});
        if errors.is_empty() {
            checks.push(json!({"condition":condition}));
        } else {
            checks.extend(
                errors
                    .iter()
                    .map(|message| json!({"condition":condition,"message":message})),
            );
        }
    }

    if props.contains_key("@checks")
        && !matches!(
            component,
            "Button" | "TextField" | "CheckBox" | "ChoicePicker" | "Slider" | "DateTimeInput"
        )
    {
        return Err(Error::Declaration(
            "component does not support checks".into(),
        ));
    }
    if let Some(access) = props.get("@accessibility") {
        if !access.as_object().is_some_and(|o| {
            o.iter().all(|(k, v)| match k.as_str() {
                "live" => matches!(v.as_str(), Some("off" | "polite" | "assertive")),
                "hidden" => v.is_boolean() || dynamic(v),
                "label" | "description" => v.is_string() || dynamic(v),
                _ => false,
            })
        }) {
            return Err(Error::Declaration("invalid accessibility".into()));
        }
    }
    for key in ["enableDate", "enableTime", "filterable"] {
        if props.get(key).is_some_and(|v| !v.is_boolean()) {
            return Err(Error::Declaration("invalid boolean".into()));
        }
    }
    Ok(())
}

fn validate_checks(props: &JsonObject) -> Result<()> {
    if props.get("@checks").is_some_and(|v| {
        !v.as_array().is_some_and(|a| {
            a.iter().all(|c| {
                dynamic(&c["condition"])
                    && c.get("message").is_none_or(Value::is_string)
                    && c.as_object().is_some_and(|o| {
                        o.keys()
                            .all(|k| matches!(k.as_str(), "condition" | "message"))
                    })
            })
        })
    }) {
        return Err(Error::Declaration("invalid check".into()));
    }
    Ok(())
}

pub(crate) fn encode_tree(
    node: &mut Node,
    catalog: &str,
    sites: &CatalogSites,
) -> Result<BTreeMap<String, IndexScope>> {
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
                    .chain(scope.templates.iter().map(|(id, _)| id))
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
                .get(&id)
                .ok_or_else(|| Error::Declaration(format!("undefined child reference {id}")))?;
            if scope.uses_index {
                return Err(Error::Declaration("@index outside a template".into()));
            }
            pending.extend(scope.children.iter().cloned());
            if scope.rejects_root_check {
                return Err(Error::Declaration("invalid root check condition".into()));
            }
        }
    }
    Ok(scopes)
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
    let mut scope = IndexScope {
        button_context: node.button_context,
        ..Default::default()
    };
    node.props = properties(&node.props, &node.component, catalog, sites, &mut scope)?;
    if catalog == BASIC_V1 {
        basic(&node.component, &mut node.props)?;
    }
    validate_checks(&node.props)?;
    for slot in &mut node.slots {
        for child in &mut slot.nodes {
            visit(child, catalog, sites, scopes)?;
            if slot.kind == "template" {
                scope.templates.push((
                    child.key.clone(),
                    slot.data_path.clone().unwrap_or_default(),
                ));
            } else if catalog == BASIC_V1
                && matches!(node.component.as_str(), "List" | "Column" | "Row")
                && slot.path == "/children/componentId"
            {
                let path = node.props["children"]["path"]
                    .as_str()
                    .ok_or_else(|| Error::Declaration("missing template path".into()))?;
                scope.templates.push((child.key.clone(), path.to_owned()));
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
            assert_eq!(
                expression(&case["input"], &mut IndexScope::default(), false),
                case["expected"]
            );
        }
    }
}
