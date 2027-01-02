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

fn is_call(obj: &JsonObject) -> bool {
    obj.get("call").is_some_and(Value::is_string)
        && obj.get("args").is_some_and(Value::is_object)
        && obj
            .keys()
            .all(|k| matches!(k.as_str(), "call" | "args" | "returnType" | "catalogId"))
}

fn has_invalid_call(value: &Value, catalog: &str, action: bool) -> bool {
    match value {
        Value::Object(obj) if is_call(obj) => {
            (!action
                && (value["returnType"] == "void"
                    || (catalog == BASIC_V1 && value["call"] == "openUrl")))
                || (value["call"] == "omochiMergeObjects"
                    && value["args"]["objects"].as_array().is_none_or(|a| {
                        a.iter()
                            .any(|item| invalid_check_hint(item, CheckRole::Object))
                    }))
                || value["args"].as_object().is_some_and(|args| {
                    args.values()
                        .any(|item| has_invalid_call(item, catalog, false))
                })
        }
        Value::Object(obj) => obj
            .values()
            .any(|item| has_invalid_call(item, catalog, false)),
        Value::Array(items) => items
            .iter()
            .any(|item| has_invalid_call(item, catalog, false)),
        _ => false,
    }
}

fn expression(value: &Value, scope: &mut IndexScope) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(|v| expression(v, scope)).collect()),
        Value::Object(obj) if obj.len() == 1 && value["path"].is_string() => {
            json!({"@path":value["path"]})
        }
        Value::Object(obj) if is_call(obj) => {
            scope.needs_merge |= value["call"] == "omochiMergeObjects";
            let mut result = json!({"@call":value["call"]});
            if let Some(args) = value["args"].as_object() {
                result["args"] = Value::Object(
                    args.iter()
                        .map(|(k, v)| (k.clone(), expression(v, scope)))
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
                        expression(v, scope),
                    )
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}

#[derive(Default)]
pub(crate) struct IndexScope {
    button_context: bool,
    pub(crate) needs_merge: bool,
    capabilities_only: bool,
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

fn child(value: &mut Value, scope: &mut IndexScope, template: bool) -> Result<()> {
    if scope.capabilities_only {
        return Ok(());
    }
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

// Check extension hints before expression() strips returnType. Only a
// shallow merge contributes keys to this particular validation result.
#[derive(PartialEq)]
enum CheckRole {
    Condition,
    Object,
    Source,
    Valid,
}

fn invalid_check_hint(value: &Value, role: CheckRole) -> bool {
    use CheckRole::*;
    if !value.is_object() {
        return matches!(role, Source | Object);
    }
    if !value.as_object().is_some_and(is_call) {
        return role == Source && invalid_check_hint(&value["valid"], Valid);
    }
    match value["call"].as_str() {
        Some("@index") => true,
        Some("omochiMergeObjects") if role == Object => false,
        Some("omochiMergeObjects") => {
            role == Valid
                || value["args"]["objects"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| invalid_check_hint(item, Source)))
        }
        _ if role == Object => matches!(
            value["returnType"].as_str(),
            Some("string" | "number" | "array" | "boolean")
        ),
        Some("and" | "or" | "not" | "required" | "regex" | "length" | "numeric" | "email") => false,
        _ => match value["returnType"].as_str() {
            Some("string" | "number" | "array") => true,
            Some("boolean") => role == Source,
            Some("object" | "validationResult") => role == Valid,
            _ => false,
        },
    }
}

// Only direct operands supply keys. A binding or extension is resolved at runtime.
fn may_supply_valid(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if is_call(obj) {
        return value["call"] != "omochiMergeObjects"
            || value["args"]["objects"]
                .as_array()
                .is_some_and(|items| items.iter().any(may_supply_valid));
    }
    obj.contains_key("valid") || (obj.len() == 1 && value["path"].is_string())
}

fn validate_check_call(value: &Value, catalog: &str) -> Result<()> {
    // Basic formatters and @index may supply arguments, but the condition
    // itself must return a boolean or validation result regardless of IR hints.
    if value["call"] == "@index"
        || (value["call"] == "omochiMergeObjects" && !may_supply_valid(value))
        || (value.as_object().is_some_and(is_call)
            && value.get("returnType").is_some_and(|hint| {
                !matches!(hint.as_str(), Some("boolean" | "validationResult" | "any"))
                    && !(value["call"] == "omochiMergeObjects" && hint == "object")
            }))
        || catalog == BASIC_V1
            && match value["call"].as_str() {
                Some(
                    "formatString" | "formatNumber" | "formatCurrency" | "formatDate" | "pluralize",
                ) => true,
                _ => invalid_check_hint(value, CheckRole::Condition),
            }
    {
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

fn check_bindings(path: &str, value: &Value, roles: &[(&str, &str)], catalog: &str) -> Result<()> {
    let binding = value
        .as_object()
        .is_some_and(|obj| obj.len() == 1 && value["path"].is_string());
    let call = value.as_object().is_some_and(is_call);
    if call
        && roles
            .iter()
            .any(|(site, role)| *role == "check-condition" && *site == format!("{path}.~5"))
    {
        validate_check_call(value, catalog)?;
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
            check_bindings(&format!("{prefix}*"), item, roles, catalog)?;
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
                check_bindings(field, item, roles, catalog)?;
            }
        }
    }
    Ok(())
}

// Plain IR v2 has no private node metadata. Ui::button emits a single
// Text label slot with a key derived from its parent, even for custom catalogs.
fn button_context(node: &Node) -> bool {
    let [slot] = node.slots.as_slice() else {
        return false;
    };
    let [label] = slot.nodes.as_slice() else {
        return false;
    };
    node.component == "Button"
        && slot.kind == "single"
        && slot.path == "/child"
        && label.component == "Text"
        && label.key.strip_suffix(":label") == Some(&node.key)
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
            (catalog != BASIC_V1 && scope.button_context && path == "action.event.context")
                .then_some("fields")
        });
    if kind == Some("fields") {
        if !scope.capabilities_only {
            check_bindings(path, value, roles, catalog)?;
        }
        if let Some(fields) = value.as_object_mut() {
            for argument in fields.values_mut() {
                if !scope.capabilities_only && has_invalid_call(argument, catalog, false) {
                    return Err(Error::Declaration("invalid call in action context".into()));
                }
                *argument = expression(argument, scope);
                if !scope.capabilities_only {
                    validate_calls(argument, catalog, scope)?;
                }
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
        if scope.capabilities_only {
            expression(value, scope);
            return Ok(());
        }
        if path == "@checks.*.condition"
            || path == "checks.*.condition" && !roles.iter().any(|(field, _)| *field == "checks")
        {
            validate_check_call(value, catalog)?;
        }
        // Generated Action sites pair functionCall with an event context.
        let action = if catalog == BASIC_V1 {
            site == "Button.action.functionCall"
        } else {
            path.strip_suffix(".functionCall").is_some_and(|base| {
                let context = format!("{base}.event.context");
                roles.contains(&(context.as_str(), "fields"))
            })
        };
        if catalog == BASIC_V1
            && value.as_object().is_some_and(is_call)
            && matches!(
                (site.as_str(), value["returnType"].as_str()),
                (
                    "Slider.value",
                    Some("boolean" | "object" | "validationResult" | "array")
                ) | (
                    "ChoicePicker.value",
                    Some("boolean" | "object" | "validationResult" | "number" | "string")
                )
            )
        {
            return Err(Error::Declaration("invalid function return type".into()));
        }
        if has_invalid_call(value, catalog, action) {
            return Err(Error::Declaration("invalid expression call".into()));
        }
        check_bindings(path, value, roles, catalog)?;
        *value = expression(value, scope);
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
// Walk only the encoder's expression sites, without imposing 1.0 validation
// on builders that can also produce legacy declarations.
pub(crate) fn uses_object_merge(root: &Node, catalog: &str, sites: &CatalogSites) -> bool {
    let catalog = if catalog == crate::STANDARD_CATALOG {
        BASIC_V1
    } else {
        catalog
    };
    let mut scope = IndexScope {
        capabilities_only: true,
        ..Default::default()
    };
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        scope.button_context = button_context(node);
        let roles = if catalog == BASIC_V1 {
            &[][..]
        } else {
            sites
                .get(node.component.as_str())
                .copied()
                .unwrap_or_default()
        };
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
                return Ok((name.to_owned(), value));
            }
            let key = match name.as_str() {
                "metadata" | "accessibility" | "checks" | "catalogId" => format!("@{name}"),
                _ => name.to_owned(),
            };
            Ok((key, value))
        })
        .collect()
}

// Preserve Unicode literals and ranges. Restrict only the shorthand
// escapes to their Web Core definitions, including inside a class.
fn web_pattern(token: &str, expand_classes: bool) -> std::borrow::Cow<'_, str> {
    use regex::Regex;
    use std::sync::LazyLock;
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\.|\[|\]|~").unwrap());
    let mut in_class = false;
    ESCAPE.replace_all(token, |m: &regex::Captures<'_>| match &m[0] {
        "[" | "]" => {
            in_class = &m[0] == "[";
            m[0].to_owned()
        }
        "~" if in_class => r"\x7e".to_owned(),
        r"\b" if in_class => r"\x08".to_owned(),
        escape if !expand_classes => escape.to_owned(),
        r"\w" => "[A-Za-z0-9_]".to_owned(),
        r"\W" => "[^A-Za-z0-9_]".to_owned(),
        r"\d" => "[0-9]".to_owned(),
        r"\D" => "[^0-9]".to_owned(),
        r"\s" => {
            r"[\x09-\x0d \xa0\u1680\u2000-\u200a\u2028-\u2029\u202f\u205f\u3000\ufeff]".to_owned()
        }
        r"\S" => {
            r"[^\x09-\x0d \xa0\u1680\u2000-\u200a\u2028-\u2029\u202f\u205f\u3000\ufeff]".to_owned()
        }
        escape => escape.to_owned(),
    })
}

fn valid_pattern(pattern: &str) -> bool {
    use regex::Regex;
    use std::sync::LazyLock;
    static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|(.))|\[\^?|\]|&&|---?").unwrap()
    });
    static ATOMS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\.|\[(?:\\.|[^\]\\])*\]").unwrap());
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\(\?[:=!]?|(?:[*+?]|\{([0-9]+)(,[0-9]*)?\})\??|.").unwrap()
    });
    if pattern.chars().count() > 256
        || ATOMS
            .find_iter(pattern)
            .any(|m| matches!(m.as_str(), "[]" | "[^]"))
    {
        return false;
    }
    let mut class_start = None;
    let mut in_class = false;
    for token in ESCAPES.captures_iter(pattern) {
        match &token[0] {
            "[" | "[^" if in_class => return false,
            "[" | "[^" => {
                in_class = true;
                class_start = token.get(0).map(|m| m.end());
            }
            "]" if !in_class => return false,
            "]" => in_class = false,
            "&&" | "---" if in_class => return false,
            "--" if in_class && token.get(0).map(|m| m.start()) != class_start => return false,
            escape
                if escape.starts_with(r"\u")
                    && u16::from_str_radix(&escape[2..], 16)
                        .is_ok_and(|cp| (0xd800..=0xdfff).contains(&cp)) =>
            {
                return false;
            }
            _ => {
                if token.get(1).map(|m| m.as_str()).is_some_and(|escape| {
                    !r"bBdDfnrsStvwW^$\.*+?()[]{}|/".contains(escape)
                        && !(escape == "-" && in_class)
                }) {
                    return false;
                }
            }
        }
    }
    // Escaped literals and character classes cannot introduce quantifiers.
    let syntax = ATOMS.replace_all(pattern, "x");
    // Propagate unbounded repeats through every enclosing group.
    let mut groups = vec![false];
    let (mut closed, mut quantified) = (false, false);
    for captures in TOKENS.captures_iter(&syntax) {
        let token = &captures[0];
        let repeat = token.starts_with(['*', '+', '?', '{']);
        match token {
            "(?" | "{" | "}" => return false,
            ")" => {
                if groups.len() == 1 {
                    return false;
                }
                closed = groups.pop().unwrap();
                *groups.last_mut().unwrap() |= closed;
            }
            _ if token.starts_with('(') => groups.push(false),
            _ if repeat => {
                if quantified {
                    return false;
                }
                let max = if token.starts_with('?') {
                    Some(1)
                } else if let Some(min) = captures.get(1) {
                    let Ok(min) = min.as_str().parse::<u16>() else {
                        return false;
                    };
                    match captures.get(2).map(|m| m.as_str()) {
                        None => Some(min),
                        Some(",") => None,
                        Some(bounds) => {
                            let Ok(max) = bounds[1..].parse::<u16>() else {
                                return false;
                            };
                            Some(max)
                        }
                    }
                } else {
                    None
                };
                if closed && max.is_none_or(|n| n > 1) {
                    return false;
                }
                *groups.last_mut().unwrap() |= max.is_none();
            }
            _ => {}
        }
        if token != ")" {
            closed = false;
        }
        quantified = repeat;
    }
    if groups.len() != 1 {
        return false;
    }
    // Parse the syntax without expanding counted repeats into a matcher.
    // Keep \d, \s and \w intact here so the parser rejects them as range
    // endpoints. Expanding them into nested classes would hide invalid ranges.
    // Rust has no lookahead operator. Only individual atoms are compiled below.
    regex_syntax::Parser::new()
        .parse(
            &web_pattern(pattern, false)
                .replace("(?=", "(?:")
                .replace("(?!", "(?:"),
        )
        .is_ok()
        && safe_repeats(pattern)
}
// As in the other SDKs, use interval boundaries as representatives. Only
// single character atoms are ever matched, never the entire user pattern.
fn safe_repeats(pattern: &str) -> bool {
    use regex::Regex;
    use std::{collections::BTreeSet, sync::LazyLock};
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|.)|\[(?:\\.|[^\]\\])*\]|\(\?[:!=]|(?:[+*?]|\{[0-9]+(?:,[0-9]*)?\})\??|.").unwrap()
    });
    static HEX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2})").unwrap());
    // Non-ASCII boundaries of ECMAScript whitespace, including U+FEFF.
    let mut points: BTreeSet<char> = (0..=128)
        .chain([
            0xa0, 0xa1, 0x1680, 0x1681, 0x2000, 0x200b, 0x2028, 0x202a, 0x202f, 0x2030, 0x205f,
            0x2060, 0x3000, 0x3001, 0xfeff, 0xff00,
        ])
        .filter_map(char::from_u32)
        .collect();
    fn web_atom(token: &str) -> Option<Regex> {
        if token == "." {
            return Regex::new(r"[^\n\r\u2028\u2029]").ok();
        }
        Regex::new(&web_pattern(token, true)).ok()
    }
    for n in pattern.chars().map(u32::from).chain(
        HEX.find_iter(pattern)
            .filter_map(|m| u32::from_str_radix(&m.as_str()[2..], 16).ok()),
    ) {
        points.extend([n, n + 1].into_iter().filter_map(char::from_u32));
    }
    #[derive(Default)]
    struct Summary {
        first: BTreeSet<char>,
        chars: BTreeSet<char>,
        empty: bool,
        ambiguous: bool,
        repeated: bool,
    }
    fn group(
        tokens: &mut std::iter::Peekable<impl Iterator<Item = impl AsRef<str>>>,
        points: &BTreeSet<char>,
    ) -> Option<Summary> {
        let mut result = Summary::default();
        let mut terms = 0;
        let mut nested_alternatives = false;
        loop {
            let mut nullable = true;
            let mut branch = BTreeSet::new();
            let mut previous = BTreeSet::new();
            while tokens
                .peek()
                .is_some_and(|t| !matches!(t.as_ref(), ")" | "|"))
            {
                terms += 1;
                let item = tokens.next()?;
                let t = item.as_ref();
                let atom = if t.starts_with('(') {
                    let nested = group(tokens, points)?;
                    tokens.next()?;
                    if matches!(t, "(?=" | "(?!") {
                        continue;
                    }
                    nested
                } else {
                    if matches!(t, "^" | "$" | r"\b" | r"\B") {
                        continue;
                    }
                    let re = web_atom(t)?;
                    let chars: BTreeSet<_> = points
                        .iter()
                        .copied()
                        .filter(|c| re.is_match(c.encode_utf8(&mut [0; 4])))
                        .collect();
                    Summary {
                        first: chars.clone(),
                        chars,
                        ..Default::default()
                    }
                };
                let quantifier = tokens.next_if(|q| q.as_ref().starts_with(['+', '*', '?', '{']));
                let q = quantifier.as_ref().map(AsRef::as_ref).unwrap_or("");
                nested_alternatives = q.is_empty() && atom.ambiguous;
                let unbounded = (q.is_empty() && atom.repeated)
                    || q.starts_with(['+', '*'])
                    || q.contains(",}");
                result.repeated = unbounded;
                if unbounded && (atom.ambiguous || !previous.is_disjoint(&atom.chars)) {
                    return None;
                }
                let bounds = q
                    .strip_prefix('{')
                    .and_then(|s| s.trim_end_matches('?').strip_suffix('}'))
                    .map(|s| s.split_once(',').unwrap_or((s, s)));
                let from_zero = bounds.is_some_and(|(lower, _)| lower.parse::<u32>() == Ok(0));
                let empty_range =
                    from_zero && bounds.is_some_and(|(_, upper)| upper.parse::<u32>() == Ok(0));
                let optional = atom.empty || q.starts_with(['*', '?']) || from_zero;
                if !optional {
                    previous.clear()
                }
                if unbounded {
                    previous.extend(&atom.chars)
                }
                if !empty_range {
                    if nullable {
                        branch.extend(atom.first)
                    }
                    result.chars.extend(atom.chars);
                }
                nullable &= optional;
            }
            result.ambiguous |= !result.first.is_disjoint(&branch);
            result.first.extend(branch);
            result.empty |= nullable;
            if tokens.next_if(|t| t.as_ref() == "|").is_none() {
                break;
            }
            terms += 2;
        }
        result.repeated &= terms == 1;
        result.ambiguous |= terms == 1 && nested_alternatives;
        Some(result)
    }
    group(
        &mut TOKENS.find_iter(pattern).map(|m| m.as_str()).peekable(),
        &points,
    )
    .is_some()
}
fn dynamic(v: &Value) -> bool {
    v["@path"].is_string() || v["@call"].is_string()
}

fn basic(component: &str, props: &mut JsonObject) -> Result<()> {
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
                .get(&id)
                .ok_or_else(|| Error::Declaration(format!("undefined child reference {id}")))?;
            if scope.uses_index {
                return Err(Error::Declaration("@index outside a template".into()));
            }
            pending.extend(scope.children.iter().cloned());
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
    let button_context = button_context(node);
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
        button_context,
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

pub fn validate_client(
    message: &JsonObject,
    owns: impl Fn(&str) -> bool,
    catalog: &str,
) -> Result<()> {
    let invalid = || Error::Protocol("invalid A2UI 1.0 client message".into());
    if message.len() != 2 {
        return Err(invalid());
    }
    if let Some(error) = message.get("error") {
        let code = error["code"].as_str().ok_or_else(invalid)?;
        if !error["message"].is_string()
            || !error["surfaceId"].is_string()
            || error.get("functionCallId").is_some()
            || (matches!(
                code,
                "VALIDATION_FAILED" | "UNALLOWED_CHILD" | "UNALLOWED_PARENT"
            ) && (!error["path"].is_string() || error.as_object().unwrap().len() != 4))
        {
            return Err(invalid());
        }
        return Ok(());
    }
    let action = message
        .get("action")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    let catalog = if catalog == crate::STANDARD_CATALOG {
        BASIC_V1
    } else {
        catalog
    };
    if !action
        .get("surfaceId")
        .and_then(Value::as_str)
        .is_some_and(owns)
        || !action.get("context").is_some_and(Value::is_object)
        || ["name", "sourceComponentId", "timestamp"]
            .iter()
            .any(|k| !action.get(*k).is_some_and(Value::is_string))
        || action.keys().any(|k| {
            !matches!(
                k.as_str(),
                "name"
                    | "sourceComponentId"
                    | "surfaceId"
                    | "context"
                    | "timestamp"
                    | "userMessage"
                    | "catalogId"
                    | "metadata"
            )
        })
        || action
            .get("metadata")
            .is_some_and(|v| !crate::valid_metadata(v))
        || action.get("userMessage").is_some_and(|v| !v.is_string())
        || action.get("catalogId").is_some_and(|v| v != catalog)
    {
        return Err(invalid());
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
                expression(&case["input"], &mut IndexScope::default()),
                case["expected"]
            );
        }
    }
}
