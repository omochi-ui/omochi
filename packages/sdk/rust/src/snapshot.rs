use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::data_path::{check_binding_path, valid_binding_segment};
use crate::{Error, Result};

pub(crate) const MAX_GAPS: usize = 100_000;

pub const BASIC_V1: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";

/// Materializes one shared A2UI stream so a renderer can join without replaying history.
///
/// Mirrors `packages/sdk/typescript/src/node/snapshot.ts` and
/// `packages/sdk/python/src/omochi_ui/snapshot.py`; `spec/fixtures/snapshot.json` pins the
/// three implementations to the same output. Only messages the Runtime itself produced
/// are applied, so the four 1.0 message kinds are matched structurally.
#[derive(Debug, Default, Clone)]
pub struct A2uiSnapshot {
    next_generation: u64,
    // Insertion order is part of the contract, so surfaces and components are kept in
    // vectors rather than a sorted map.
    surfaces: Vec<(String, SurfaceSnapshot)>,
}

#[derive(Debug, Clone)]
struct SurfaceSnapshot {
    generation: u64,
    create: Value,
    components: Vec<(String, Value)>,
    data: Option<Value>,
    /// A surface whose data model was deleted at the root still needs one replay message.
    has_data: bool,
}

/// Position in an immutable snapshot replay. Each step materializes one message,
/// allowing embedded renderers to apply bounded batches without cloning a full snapshot.
#[derive(Debug, Default)]
pub struct SnapshotCursor {
    surface: usize,
    phase: u8,
}

pub(crate) fn is_array_index(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && (value == "0" || !value.starts_with('0'))
}

fn pointer_parts(path: &str, modern: bool, relative: bool) -> Result<Vec<String>> {
    if path.len() > 8192 {
        return Err(Error::Protocol("path too long".into()));
    }
    if path.is_empty() || path == "/" {
        return Ok(Vec::new());
    }
    let rest = match path.strip_prefix('/') {
        Some(rest) => rest,
        None if relative => path,
        None => {
            return Err(Error::Protocol(format!(
                "data model path must start with \"/\": {path:?}"
            )));
        }
    };
    let parts: Vec<_> = rest
        .split('/')
        .filter(|part| !modern || !part.is_empty())
        .map(|part| part.replace("~1", "/").replace("~0", "~"))
        .collect();
    if parts.len() > 127 || parts.iter().any(|p| p.len() > 1024) {
        return Err(Error::Protocol("path limit exceeded".into()));
    }
    Ok(parts)
}

fn parse_index(part: &str) -> Result<usize> {
    if !is_array_index(part) {
        return Err(Error::Protocol(format!(
            "array data model path segment must be an index: {part:?}"
        )));
    }
    part.parse::<usize>()
        .map_err(|_| Error::Protocol(format!("data model array index is out of range: {part:?}")))
}

/// A write past the end leaves JSON nulls, matching a sparse array on the wire.
fn grow(items: &mut Vec<Value>, index: usize, remaining: &mut usize) -> Result<()> {
    *remaining = remaining
        .checked_sub(index.saturating_sub(items.len()))
        .filter(|_| index < u32::MAX as usize)
        .ok_or_else(|| {
            Error::Protocol("data model array growth exceeds allocation limit".into())
        })?;
    while items.len() <= index {
        items.push(Value::Null);
    }
    Ok(())
}

fn is_container(value: &Value) -> bool {
    value.is_object() || value.is_array()
}

fn descend<'a>(
    current: &'a mut Value,
    part: &str,
    next_is_index: bool,
    remaining: &mut usize,
) -> Result<&'a mut Value> {
    let placeholder = if next_is_index {
        Value::Array(Vec::new())
    } else {
        Value::Object(Map::new())
    };
    match current {
        Value::Array(items) => {
            let index = parse_index(part)?;
            grow(items, index, remaining)?;
            let slot = &mut items[index];
            if !is_container(slot) {
                *slot = placeholder;
            }
            Ok(slot)
        }
        Value::Object(map) => {
            let slot = map.entry(part.to_owned()).or_insert(Value::Null);
            if !is_container(slot) {
                *slot = placeholder;
            }
            Ok(slot)
        }
        _ => Err(Error::Protocol(
            "data model path traverses a non-container value".into(),
        )),
    }
}

fn assign(
    current: &mut Value,
    last: &str,
    value: Option<Value>,
    remaining: &mut usize,
) -> Result<()> {
    match current {
        Value::Array(items) => {
            let index = parse_index(last)?;
            match value {
                Some(next) => {
                    grow(items, index, remaining)?;
                    items[index] = next;
                }
                None => {
                    if index < items.len() {
                        items.remove(index);
                    }
                }
            }
        }
        Value::Object(map) => match value {
            Some(next) => {
                map.insert(last.to_owned(), next);
            }
            None => {
                map.remove(last);
            }
        },
        _ => {
            return Err(Error::Protocol(
                "data model path traverses a non-container value".into(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn update_at_pointer(
    root: Option<Cow<'_, Value>>,
    path: &str,
    value: Option<Value>,
    modern: bool,
    remaining: &mut usize,
) -> Result<Option<Value>> {
    let parts = pointer_parts(path, modern, false)?;
    update_at_parts(root, &parts, value, modern, remaining)
}

fn update_at_parts(
    root: Option<Cow<'_, Value>>,
    parts: &[String],
    value: Option<Value>,
    modern: bool,
    remaining: &mut usize,
) -> Result<Option<Value>> {
    if parts.is_empty() {
        if modern && !value.as_ref().is_some_and(Value::is_object) {
            return Err(Error::Protocol("1.0 requires an object root".into()));
        }
        return Ok(value);
    }
    let check_index = |part: &str| -> Result<usize> {
        let invalid = || Error::Protocol("array index limit exceeded".into());
        if part.len() > 6 {
            return Err(invalid());
        }
        let index = parse_index(part)?;
        if modern && index > 10000 {
            return Err(invalid());
        }

        Ok(index)
    };
    let mut result = match root {
        Some(existing) if is_container(&existing) => existing.into_owned(),
        _ if !modern && is_array_index(&parts[0]) => Value::Array(Vec::new()),
        _ => Value::Object(Map::new()),
    };
    {
        let mut current = &mut result;
        for index in 0..parts.len() - 1 {
            let part = &parts[index];
            let child = if current.is_array() {
                current.get(check_index(part)?)
            } else {
                current.get(part)
            };
            if modern && !child.is_some_and(is_container) {
                if value.is_none() {
                    return Ok(Some(result));
                }
                if child.is_some_and(|v| !v.is_null()) {
                    return Err(Error::Protocol("cannot traverse scalar".into()));
                }
            }
            let next_is_index = is_array_index(&parts[index + 1]);
            current = descend(current, &parts[index], next_is_index, remaining)?;
        }
        let last = parts.last().unwrap();
        if current.is_array() {
            check_index(last)?;
            if modern && value.is_none() {
                return Err(Error::Protocol(
                    "replace the array to delete an item".into(),
                ));
            }
        }
        assign(current, last, value, remaining)?;
    }
    Ok(Some(result))
}

/// Apply validated 1.0 bindings to one detached candidate, sharing the sparse
/// allocation budget across all writes. No intermediate model is published.
#[doc(hidden)]
pub fn overlay_model<'a>(
    mut root: Value,
    edits: impl IntoIterator<Item = (&'a str, &'a Value)>,
) -> Result<Value> {
    let mut remaining = MAX_GAPS;
    for (path, value) in edits {
        let parts = crate::data_path::resolved_v1_parts(path)
            .map_err(|err| Error::Protocol(err.to_string()))?;
        root = update_at_parts(
            Some(Cow::Owned(root)),
            &parts,
            (!value.is_null()).then(|| value.clone()),
            true,
            &mut remaining,
        )?
        .ok_or_else(|| Error::Protocol("missing data model".into()))?;
    }
    depth(&root, 3)?;
    Ok(root)
}

pub(crate) fn depth(value: &Value, n: usize) -> Result<()> {
    if is_container(value) && n >= 127 {
        return Err(Error::Protocol("replay depth exceeded".into()));
    }
    match value {
        Value::Object(o) => {
            for v in o.values() {
                depth(v, n + 1)?
            }
        }
        Value::Array(a) => {
            for v in a {
                depth(v, n + 1)?
            }
        }
        _ => {}
    }
    Ok(())
}
fn basic_expression(value: &Value, expected: &str) -> bool {
    expression(value)
        && match value["@call"].as_str() {
            Some("openUrl") => false,
            _ if expected == "string" => true,
            Some("omochiMergeObjects") => {
                expected == "boolean" && !non_condition_call(value, false, true)
            }
            _ if expected == "boolean" => true,
            Some("@index") => matches!(expected, "number" | "number_or_string"),
            Some("omochiNull") => false,
            Some(name)
                if matches!(expected, "length" | "number_or_string") && string_call(name) =>
            {
                true
            }
            Some(name)
                if string_call(name)
                    || validation_call(name)
                    || matches!(name, "not" | "and" | "or") =>
            {
                false
            }
            _ => true,
        }
}

fn string_value(value: &Value) -> bool {
    value.is_string() || basic_expression(value, "string")
}
fn number_value(value: &Value, role: Option<StrictArgument>) -> bool {
    let expected = if matches!(role, Some(StrictArgument::NumberOrString)) {
        "number_or_string"
    } else {
        "number"
    };
    value.is_number() || basic_expression(value, expected)
}
fn boolean_value(value: &Value) -> bool {
    value.is_boolean() || basic_expression(value, "boolean")
}

fn valid_basic_arguments(args: &Value, name: &str) -> bool {
    let value = &args["value"];
    let number = |key: &str| number_value(&args[key], strict_argument(name, key));
    let only = |keys: &[&str]| {
        args.as_object()
            .is_some_and(|args| args.keys().all(|k| keys.contains(&k.as_str())))
    };
    match name {
        "@index" => args.get("offset").is_none() || number("offset"),
        "required" => only(&["value"]) && args.get("value").is_some(),
        "regex" => {
            only(&["value", "pattern"])
                && string_value(value)
                && args["pattern"]
                    .as_str()
                    .is_some_and(crate::validation_pattern::valid_pattern)
        }
        "length" => {
            only(&["value", "min", "max"])
                && (args.get("min").is_some() || args.get("max").is_some())
                && (value.is_string() || value.is_array() || basic_expression(value, "length"))
                && ["min", "max"].iter().all(|key| {
                    args.get(*key)
                        .is_none_or(|v| v.as_f64().is_some_and(|n| n >= 0. && n.fract() == 0.))
                })
        }
        "numeric" => {
            only(&["value", "min", "max"])
                && (args.get("min").is_some() || args.get("max").is_some())
                && number("value")
                && ["min", "max"]
                    .iter()
                    .all(|key| args.get(*key).is_none_or(Value::is_number))
        }
        "email" | "formatString" => only(&["value"]) && string_value(value),
        "formatNumber" | "formatCurrency" => {
            only(&["value", "currency", "decimals", "grouping"])
                && number("value")
                && (if name == "formatCurrency" {
                    string_value(&args["currency"])
                } else {
                    args.get("currency").is_none()
                })
                && (args.get("decimals").is_none() || number("decimals"))
                && args.get("grouping").is_none_or(boolean_value)
        }
        "formatDate" => {
            only(&["value", "format"]) && !value.is_null() && string_value(&args["format"])
        }
        "pluralize" => {
            only(&["value", "zero", "one", "two", "few", "many", "other"])
                && number("value")
                && string_value(&args["other"])
                && ["zero", "one", "two", "few", "many"]
                    .iter()
                    .all(|k| args.get(*k).is_none_or(string_value))
        }
        "openUrl" => {
            // Match the Basic Catalog's full URI format (ajv-formats), using ASCII syntax.
            static URI: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                regex::Regex::new(concat!(
                    r"\A(?i-u:",
                    r"(?:[a-z][a-z0-9+\-.]*:)(?:/?/(?:(?:[a-z0-9\-._~!$&'()*+,;=:]|%[0-9a-f]{2})*@)?(?:\[(?:(?:(?:(?:[0-9a-f]{1,4}:){6}|",
                    r"::(?:[0-9a-f]{1,4}:){5}|(?:[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){4}|",
                    r"(?:(?:[0-9a-f]{1,4}:){0,1}[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){3}|",
                    r"(?:(?:[0-9a-f]{1,4}:){0,2}[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){2}|",
                    r"(?:(?:[0-9a-f]{1,4}:){0,3}[0-9a-f]{1,4})?::[0-9a-f]{1,4}:|",
                    r"(?:(?:[0-9a-f]{1,4}:){0,4}[0-9a-f]{1,4})?::)(?:[0-9a-f]{1,4}:[0-9a-f]{1,4}|(?:(?:25[0-5]|2[0-4][0-9]|",
                    r"[01]?[0-9][0-9]?)\.){3}(?:25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?))|",
                    r"(?:(?:[0-9a-f]{1,4}:){0,5}[0-9a-f]{1,4})?::[0-9a-f]{1,4}|(?:(?:[0-9a-f]{1,4}:){0,6}[0-9a-f]{1,4})?::)|",
                    r"[Vv][0-9a-f]+\.[a-z0-9\-._~!$&'()*+,;=:]+)\]|(?:(?:25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?)\.){3}(?:25[0-5]|",
                    r"2[0-4][0-9]|[01]?[0-9][0-9]?)|(?:[a-z0-9\-._~!$&'()*+,;=]|",
                    r"%[0-9a-f]{2})*)(?::[0-9]*)?(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*|/(?:(?:[a-z0-9\-._~!$&'()*+,;=:@]|",
                    r"%[0-9a-f]{2})+(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?|(?:[a-z0-9\-._~!$&'()*+,;=:@]|",
                    r"%[0-9a-f]{2})+(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)(?:\?(?:[a-z0-9\-._~!$&'()*+,;=:@/?]|",
                    r"%[0-9a-f]{2})*)?(?:#(?:[a-z0-9\-._~!$&'()*+,;=:@/?]|%[0-9a-f]{2})*)?",
                    r")\z",
                )).expect("valid URI pattern")
            });
            only(&["url"])
                && (args["url"].as_str().is_some_and(|url| URI.is_match(url))
                    || (basic_expression(&args["url"], "string")
                        && args["url"]["@call"].as_str().is_none_or(|name| {
                            string_call(name)
                                || (!non_condition_scalar(name)
                                    && !validation_call(name)
                                    && !matches!(name, "and" | "or" | "not" | "omochiMergeObjects"))
                        })))
        }
        "omochiMergeObjects" => {
            only(&["objects"])
                && !invalid_merge(
                    args,
                    false,
                    MergeScope {
                        basic: true,
                        at_root: false,
                        collections: &HashSet::new(),
                        together: &|_, _| false,
                    },
                    None,
                )
        }
        "and" | "or" => {
            only(&["values"])
                && args["values"]
                    .as_array()
                    .is_some_and(|items| items.len() >= 2 && items.iter().all(boolean_value))
        }
        "not" => only(&["value"]) && boolean_value(value),
        _ => true,
    }
}

const BASIC_ICONS: &str = "
accountCircle add arrowBack arrowForward attachFile calendarToday call camera
check close delete download edit event error fastForward favorite favoriteOff
folder help home info locationOn lock lockOpen mail menu moreVert moreHoriz
notificationsOff notifications pause payment person phone photo play print
refresh rewind search send settings share shoppingCart skipNext skipPrevious
star starHalf starOff stop upload visibility visibilityOff volumeDown volumeMute
volumeOff volumeUp warning
";

fn child_id(value: &Value) -> bool {
    value.as_str().is_some_and(crate::valid_identifier)
}

fn valid_calendar_date(text: &str) -> bool {
    use std::sync::LazyLock;
    static DATE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})$").unwrap());
    let Some(parts) = DATE.captures(text) else {
        return false;
    };
    let year: u32 = parts[1].parse().unwrap();
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match &parts[2] {
        "02" if leap => "29",
        "02" => "28",
        "04" | "06" | "09" | "11" => "30",
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => "31",
        _ => return false,
    };
    year != 0 && &parts[3] != "00" && &parts[3] <= days
}

fn valid_clock_time(text: &str) -> bool {
    use std::sync::LazyLock;
    static TIME: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]+)?(?:[Zz]|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])$").unwrap()
    });
    TIME.is_match(text)
}

fn valid_date_time(text: &str, separators: &[u8]) -> bool {
    text.as_bytes()
        .get(10)
        .is_some_and(|separator| separators.contains(separator))
        && valid_calendar_date(&text[..10])
        && valid_clock_time(&text[11..])
}

fn valid_clock_bound(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return basic_expression(value, "string");
    };
    valid_calendar_date(text) || valid_clock_time(text) || valid_date_time(text, b"Tt ")
}

fn valid_children(value: &Value) -> bool {
    match value {
        Value::Array(ids) => ids.iter().all(child_id),
        Value::Object(obj) => {
            obj.len() == 2 && child_id(&value["componentId"]) && value["path"].is_string()
        }
        _ => false,
    }
}

fn valid_basic_properties(kind: &str, node: &Value) -> bool {
    let optional = |key: &str, choices: &[&str]| {
        node.get(key)
            .is_none_or(|v| v.as_str().is_some_and(|s| choices.contains(&s)))
    };
    if node.get("weight").is_some_and(|v| !v.is_number()) {
        return false;
    }
    if ![
        "text",
        "label",
        "placeholder",
        "url",
        "posterUrl",
        "description",
    ]
    .iter()
    .all(|k| node.get(*k).is_none_or(string_value))
    {
        return false;
    }
    let value = &node["value"];
    match kind {
        "Text" => optional("variant", &["caption", "body"]),
        "Image" => {
            optional("fit", &["contain", "cover", "fill", "none", "scaleDown"])
                && optional(
                    "variant",
                    &[
                        "icon",
                        "avatar",
                        "smallFeature",
                        "mediumFeature",
                        "largeFeature",
                        "header",
                    ],
                )
        }
        "Row" | "Column" | "List" => {
            valid_children(&node["children"])
                && optional("align", &["start", "center", "end", "stretch"])
                && if kind == "List" {
                    optional("direction", &["horizontal", "vertical"])
                } else {
                    optional(
                        "justify",
                        &[
                            "start",
                            "center",
                            "end",
                            "stretch",
                            "spaceAround",
                            "spaceBetween",
                            "spaceEvenly",
                        ],
                    )
                }
        }
        "Card" => child_id(&node["child"]),
        "Button" => {
            child_id(&node["child"]) && optional("variant", &["default", "primary", "borderless"])
        }
        "Modal" => child_id(&node["trigger"]) && child_id(&node["content"]),
        "Divider" => optional("axis", &["horizontal", "vertical"]),
        "TextField" => {
            string_value(value)
                && optional("variant", &["longText", "number", "shortText", "obscured"])
        }
        "DateTimeInput" => {
            string_value(value)
                && ["enableDate", "enableTime"]
                    .iter()
                    .all(|k| node.get(*k).is_none_or(Value::is_boolean))
                && ["min", "max"]
                    .iter()
                    .all(|k| node.get(*k).is_none_or(valid_clock_bound))
        }
        "CheckBox" => boolean_value(value),
        "Slider" => {
            number_value(value, None)
                && node["max"].is_number()
                && node.get("min").is_none_or(Value::is_number)
                && node.get("steps").is_none_or(|v| {
                    v.as_f64().is_some_and(|n| {
                        n.fract() == 0.0 && (1.0..=9_007_199_254_740_991.0).contains(&n)
                    })
                })
        }
        "Tabs" => node["tabs"].as_array().is_some_and(|tabs| {
            !tabs.is_empty()
                && tabs.iter().all(|tab| {
                    tab.as_object().is_some_and(|o| o.len() == 2)
                        && string_value(&tab["title"])
                        && child_id(&tab["child"])
                })
        }),
        "ChoicePicker" => {
            (basic_expression(value, "array")
                || value
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string)))
                && optional("variant", &["multipleSelection", "mutuallyExclusive"])
                && optional("displayStyle", &["checkbox", "chips"])
                && node.get("filterable").is_none_or(Value::is_boolean)
                && node["options"].as_array().is_some_and(|options| {
                    options.iter().all(|opt| {
                        opt.as_object().is_some_and(|o| o.len() == 2)
                            && string_value(&opt["label"])
                            && opt["value"].is_string()
                    })
                })
        }
        "Icon" => {
            let icon = &node["name"];
            icon.as_str()
                .is_some_and(|name| BASIC_ICONS.split_ascii_whitespace().any(|s| s == name))
                || (icon.as_object().is_some_and(|o| o.len() == 1)
                    && string_value(&icon["svgPath"]))
                || (icon.get("@path").is_some() && expression(icon))
        }
        _ => true,
    }
}
fn expression_children<'a>(
    value: &'a Value,
    object: &'a Map<String, Value>,
) -> &'a Map<String, Value> {
    // Argument names, like context keys, are literal.
    if object.contains_key("@call") {
        value["args"].as_object().unwrap_or(object)
    } else {
        object
    }
}

fn calls(value: &Value, catalog: &Value, action: bool) -> bool {
    match value {
        Value::Object(o) => {
            (catalog != BASIC_V1
                || value["@call"].as_str().is_none_or(|name| {
                    (action || name != "openUrl") && valid_basic_arguments(&value["args"], name)
                }))
                && (if o.contains_key("@call") || o.contains_key("@path") {
                    expression(value)
                } else {
                    o.keys().all(|k| !k.starts_with('@') || k.starts_with("@@"))
                })
                && o.get("@path")
                    .and_then(Value::as_str)
                    .is_none_or(|path| check_binding_path(path).is_ok())
                && (!o.contains_key("@call") || o.get("catalogId").is_none_or(|id| id == catalog))
                && expression_children(value, o)
                    .values()
                    .all(|v| calls(v, catalog, false))
        }
        Value::Array(a) => a.iter().all(|v| calls(v, catalog, false)),
        _ => true,
    }
}
pub(crate) fn expression(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if let Some(path) = obj.get("@path") {
        return path.is_string() && obj.len() == 1;
    }
    if value["@call"] == "@index"
        && obj.get("args").is_some_and(|args| {
            !args.as_object().is_some_and(|args| {
                args.iter().all(|(k, v)| {
                    k == "offset"
                        && (v.is_number() || (v["@call"] != "omochiMergeObjects" && expression(v)))
                })
            })
        })
    {
        return false;
    }
    obj.get("@call")
        .and_then(Value::as_str)
        .is_some_and(|name| {
            crate::valid_identifier(name) || (name == "@index" && !obj.contains_key("catalogId"))
        })
        && obj.get("args").is_none_or(|args| {
            args.as_object()
                .is_some_and(|o| o.keys().all(|k| crate::valid_identifier(k)))
        })
        && obj.get("catalogId").is_none_or(Value::is_string)
        && obj
            .keys()
            .all(|k| matches!(k.as_str(), "@call" | "args" | "catalogId"))
}

fn valid_action(action: &Value) -> bool {
    let Some(obj) = action.as_object().filter(|o| o.len() == 1) else {
        return false;
    };
    if let Some(call) = obj.get("functionCall") {
        return call.get("@call").is_some() && expression(call);
    }
    let Some(event) = obj.get("event").and_then(Value::as_object) else {
        return false;
    };
    event.get("name").is_some_and(Value::is_string)
        && event
            .keys()
            .all(|k| matches!(k.as_str(), "name" | "context" | "userMessage"))
        && event.get("context").is_none_or(|context| {
            context.as_object().is_some_and(|fields| {
                fields.values().all(|entry| {
                    !entry.is_null()
                        && entry.as_object().is_none_or(|obj| {
                            expression(entry)
                                || obj
                                    .keys()
                                    .all(|key| !key.starts_with('@') || key.starts_with("@@"))
                        })
                })
            })
        })
        && event.get("userMessage").is_none_or(string_value)
}

fn valid_basic(node: &Value) -> bool {
    let kind = node["component"].as_str().unwrap_or_default();
    const COMMON: &[&str] = &[
        "id",
        "component",
        "@catalogId",
        "@metadata",
        "@accessibility",
        "weight",
    ];
    let (required, optional): (&[&str], &[&str]) = match kind {
        "Text" => (&["text"], &["variant"]),
        "Image" => (&["url"], &["description", "fit", "variant"]),
        "Icon" => (&["name"], &[]),
        "Video" => (&["url"], &["posterUrl"]),
        "AudioPlayer" => (&["url"], &["description"]),
        "Row" => (&["children"], &["align", "justify"]),
        "Column" => (&["children"], &["align", "justify"]),
        "List" => (&["children"], &["align", "direction"]),
        "Card" => (&["child"], &[]),
        "Tabs" => (&["tabs"], &[]),
        "Modal" => (&["trigger", "content"], &[]),
        "Divider" => (&[], &["axis"]),
        "Button" => (&["child", "action"], &["variant", "@checks"]),
        "TextField" => (&["label", "value"], &["placeholder", "variant", "@checks"]),
        "CheckBox" => (&["label", "value"], &["@checks"]),
        "ChoicePicker" => (
            &["options", "value"],
            &["label", "variant", "displayStyle", "filterable", "@checks"],
        ),
        "Slider" => (&["value", "max"], &["label", "min", "steps", "@checks"]),
        "DateTimeInput" => (
            &["value"],
            &["label", "enableDate", "enableTime", "min", "max", "@checks"],
        ),
        _ => return false,
    };
    required.iter().all(|key| !node[*key].is_null())
        && node.as_object().is_some_and(|fields| {
            fields.keys().all(|key| {
                let key = &key.as_str();
                COMMON.contains(key) || required.contains(key) || optional.contains(key)
            })
        })
        && valid_basic_properties(kind, node)
        && (kind != "Button" || valid_action(&node["action"]))
}

fn string_call(name: &str) -> bool {
    matches!(
        name,
        "formatString" | "formatNumber" | "formatCurrency" | "formatDate" | "pluralize"
    )
}

pub(crate) fn non_condition_scalar(name: &str) -> bool {
    string_call(name) || matches!(name, "@index" | "openUrl" | "omochiNull")
}

pub(crate) fn validation_call(name: &str) -> bool {
    matches!(name, "required" | "regex" | "length" | "numeric" | "email")
}

fn can_be_boolean(value: &Value, basic: bool) -> bool {
    value.is_boolean()
        || value.get("@path").is_some()
        || value["@call"].as_str().is_some_and(|name| {
            !matches!(name, "@index" | "omochiMergeObjects")
                && (!basic || !non_condition_scalar(name) && !validation_call(name))
        })
}

// Keep scope separate and split before decoding so escaped slashes stay in keys.
pub(crate) fn merge_path(path: &str, at_root: bool) -> Vec<String> {
    let scope = if at_root || path.starts_with('/') {
        "/"
    } else {
        "."
    };
    let mut parts = vec![scope.to_owned()];
    if path != "." {
        parts.extend(
            path.split('/')
                .filter(|part| !part.is_empty())
                .map(|part| part.replace("~1", "/").replace("~0", "~")),
        );
    }
    parts
}

// Flatten shallow merges. Paths and extension calls may supply valid at runtime.
fn invalid_operand(value: &Value, scope: MergeScope<'_>) -> bool {
    match value["@call"].as_str() {
        Some("omochiMergeObjects") => invalid_merge(&value["args"], true, scope, None),
        // A non-merge consumer can impose constraints across its arguments.
        Some(_) => invalid_merge(
            &serde_json::json!({"objects":[{"valid":true,"expression":value}]}),
            true,
            scope,
            None,
        ),
        None => false,
    }
}

pub(crate) fn non_condition_call(condition: &Value, at_root: bool, basic: bool) -> bool {
    if condition["@call"] == "@index" {
        return true;
    }
    if basic && condition["@call"] != "omochiMergeObjects" {
        return condition["@call"]
            .as_str()
            .is_some_and(non_condition_scalar);
    }
    invalid_operand(
        condition,
        MergeScope {
            basic,
            at_root,
            collections: &HashSet::new(),
            together: &|_, _| false,
        },
    )
}

type MountGroup = HashSet<Vec<String>>;
type MountTest<'a> = dyn Fn(&MountGroup, &dyn Fn(&MountGroup) -> bool) -> bool + 'a;

fn mounts_together(together: &MountTest<'_>, groups: &[MountGroup]) -> bool {
    let relevant = groups.iter().flatten().cloned().collect();
    together(&relevant, &|paths| {
        groups.iter().all(|group| !group.is_disjoint(paths))
    })
}

#[derive(Default)]
struct MergeBindings {
    excluded_by: HashMap<Vec<String>, MountGroup>,
    reads: MountGroup,
    types: HashMap<Vec<String>, u8>,
    forbidden: MountGroup,
    required: Vec<MountGroup>,
    exclusive: Vec<MountGroup>,
}

// A required pair needs at least one provider. Every merge, including
// ordinary object merges, can have at most one. Adjacent indices represent
// a variable and its negation in the implication graph.
fn prune_incompatible_providers(
    groups: &mut [MountGroup],
    required: usize,
    excluded_by: &HashMap<Vec<String>, MountGroup>,
) -> bool {
    if !groups[..required].iter().any(|group| group.len() >= 2) {
        return true;
    }
    fn variable(edges: &mut Vec<Vec<usize>>) -> usize {
        edges.extend([Vec::new(), Vec::new()]);
        edges.len() - 2
    }
    fn imply(edges: &mut [Vec<usize>], a: usize, b: usize) {
        edges[a].push(b);
        edges[b ^ 1].push(a ^ 1);
    }
    let mut ids = HashMap::new();
    let mut edges = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        if group.len() < 2 {
            continue;
        }
        let paths: Vec<_> = group
            .iter()
            .map(|path| {
                *ids.entry(path.clone())
                    .or_insert_with(|| variable(&mut edges))
            })
            .collect();
        if i < required && paths.len() == 2 {
            imply(&mut edges, paths[0] ^ 1, paths[1]);
        }
        // Prefix flags keep the number of exclusions linear.
        let mut prior = paths[0];
        for (j, &current) in paths.iter().enumerate().skip(1) {
            imply(&mut edges, prior, current ^ 1);
            if j + 1 < paths.len() {
                let prefix = variable(&mut edges);
                imply(&mut edges, prior, prefix);
                imply(&mut edges, current, prefix);
                prior = prefix;
            }
        }
    }
    // Iterative Kosaraju. The contrapositive of every edge is already
    // present, so complementing both ends gives the transpose.
    let mut order = Vec::new();
    let mut seen = vec![false; edges.len()];
    for start in 0..edges.len() {
        let mut stack = vec![(start, false)];
        while let Some((node, leaving)) = stack.pop() {
            if leaving {
                order.push(node);
            } else if !seen[node] {
                seen[node] = true;
                stack.push((node, true));
                stack.extend(edges[node].iter().map(|&next| (next, false)));
            }
        }
    }
    let mut components = vec![None; edges.len()];
    for start in order.into_iter().rev() {
        let mut stack = vec![start];
        while let Some(node) = stack.pop() {
            if components[node].is_some() {
                continue;
            }
            if components[node ^ 1] == Some(start) {
                return false;
            }
            components[node] = Some(start);
            stack.extend(edges[node ^ 1].iter().map(|&next| next ^ 1));
        }
    }
    // Force a provider per larger group on top of the binary solution.
    // Split independent components so conflicts cannot replay unrelated choices.
    let mut owner = vec![None; edges.len()];
    let mut partitions: Vec<Vec<Vec<usize>>> = Vec::new();
    for group in &groups[..required] {
        if group.len() < 3 {
            continue;
        }
        let paths: Vec<_> = group.iter().map(|path| ids[path]).collect();
        let root = paths[0];
        let partition = owner[root].unwrap_or_else(|| {
            let id = partitions.len();
            partitions.push(Vec::new());
            let mut stack = vec![root];
            while let Some(node) = stack.pop() {
                if owner[node].is_none() {
                    owner[node] = Some(id);
                    stack.extend(&edges[node]);
                    stack.push(node ^ 1);
                }
            }
            id
        });
        partitions[partition].push(paths);
    }
    if !partitions
        .iter()
        .all(|choices| can_supply(&edges, choices, None))
    {
        return false;
    }
    if !excluded_by.is_empty() {
        let mut viable = HashMap::new();
        for group in &mut groups[..required] {
            if group.len() < 2 {
                continue;
            }
            let mut found = false;
            group.retain(|path| {
                if found {
                    return true;
                }
                let start = ids[path];
                let possible = *viable.entry(start).or_insert_with(|| {
                    let choices = owner[start].map_or(&[][..], |i| &partitions[i][..]);
                    can_supply(&edges, choices, Some(start))
                });
                found = possible && !excluded_by.contains_key(path);
                possible
            });
        }
    }
    true
}

fn can_supply(edges: &[Vec<usize>], choices: &[Vec<usize>], start: Option<usize>) -> bool {
    // Every implication has a single cause. Track the decision that forced
    // each literal, so a failed group skips all unrelated choices.
    let mut selected = HashMap::new();
    let mut trail = Vec::new();
    let force = |provider: usize,
                 level: usize,
                 selected: &mut HashMap<usize, usize>,
                 trail: &mut Vec<usize>| {
        let mut stack = vec![provider];
        while let Some(node) = stack.pop() {
            if let Some(&cause) = selected.get(&(node ^ 1)) {
                return Some(cause);
            }
            if let std::collections::hash_map::Entry::Vacant(entry) = selected.entry(node) {
                entry.insert(level);
                trail.push(node);
                stack.extend(&edges[node]);
            }
        }
        None
    };
    if start.is_some_and(|id| force(id, 0, &mut selected, &mut trail).is_some()) {
        return false;
    }
    struct Decision<'a> {
        index: usize,
        checkpoint: usize,
        paths: std::slice::Iter<'a, usize>,
        conflicts: HashSet<usize>,
    }
    let mut decisions = Vec::new();
    let mut index = 0;
    loop {
        while index < choices.len() && choices[index].iter().any(|id| selected.contains_key(id)) {
            index += 1;
        }
        let Some(group) = choices.get(index) else {
            return true;
        };
        decisions.push(Decision {
            index,
            checkpoint: trail.len(),
            paths: group.iter(),
            conflicts: HashSet::new(),
        });
        loop {
            let level = decisions.len();
            let frame = decisions.last_mut().unwrap();
            let Some(&id) = frame.paths.next() else {
                let Some(&latest) = frame.conflicts.iter().max() else {
                    return false;
                };
                let mut conflicts = std::mem::take(&mut frame.conflicts);
                conflicts.remove(&latest);
                decisions.truncate(latest);
                decisions.last_mut().unwrap().conflicts.extend(conflicts);
                continue;
            };
            for node in trail.drain(frame.checkpoint..) {
                selected.remove(&node);
            }
            let Some(cause) = force(id, level, &mut selected, &mut trail) else {
                index = frame.index + 1;
                break;
            };
            if cause > 0 && cause < level {
                frame.conflicts.insert(cause);
            }
        }
    }
}

impl MergeBindings {
    fn incompatible(&mut self, together: &MountTest<'_>) -> bool {
        if !self.excluded_by.is_empty() {
            let groups: Vec<_> = self.required.iter().chain(&self.exclusive).collect();
            let mut uses: HashMap<_, Vec<usize>> = HashMap::new();
            for (index, group) in groups.iter().enumerate() {
                for path in *group {
                    uses.entry(path).or_default().push(index);
                }
            }
            let mut seen = HashSet::new();
            for first in 0..self.required.len() {
                let mut required = Vec::new();
                let mut exclusive = Vec::new();
                let mut paths = HashSet::new();
                let mut pending = vec![first];
                while let Some(index) = pending.pop() {
                    if !seen.insert(index) {
                        continue;
                    }
                    let group = groups[index];
                    if index < self.required.len() {
                        required.push(group.clone());
                    } else {
                        exclusive.push(group.clone());
                    }
                    for path in group {
                        if paths.insert(path) {
                            pending.extend(&uses[path]);
                        }
                    }
                }
                let mut exclusions: HashMap<_, MountGroup> = HashMap::new();
                for provider in paths {
                    for mount in self.excluded_by.get(provider).into_iter().flatten() {
                        exclusions
                            .entry(mount.clone())
                            .or_default()
                            .insert(provider.clone());
                    }
                }
                let relevant: MountGroup = exclusions.keys().cloned().collect();
                if !relevant.is_empty()
                    && together(&relevant, &|mounts| {
                        let added = mounts.iter().flat_map(|mount| &exclusions[mount]);
                        MergeBindings {
                            forbidden: self.forbidden.iter().chain(added).cloned().collect(),
                            required: required.clone(),
                            exclusive: exclusive.clone(),
                            ..Default::default()
                        }
                        .incompatible(&|_, _| false)
                    })
                {
                    return true;
                }
            }
        }
        // When a check has one choice left, exclude its peers in every merge.
        let count = self.required.len();
        let groups = &mut self.required;
        groups.append(&mut self.exclusive);
        let mut uses: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
        let mut pending = Vec::new();
        for (i, group) in groups.iter_mut().enumerate() {
            group.retain(|p| !self.forbidden.contains(p));
            for path in group.iter() {
                uses.entry(path.clone()).or_default().push(i);
            }
            if i < count && group.len() == 1 {
                pending.extend(group.iter().cloned());
            }
        }
        while let Some(path) = pending.pop() {
            for i in uses.remove(&path).unwrap_or_default() {
                let peers: Vec<_> = groups[i].iter().filter(|p| **p != path).cloned().collect();
                for peer in peers {
                    for j in uses.remove(&peer).unwrap_or_default() {
                        groups[j].remove(&peer);
                        if j < count && groups[j].len() == 1 {
                            pending.extend(groups[j].iter().cloned());
                        }
                    }
                }
            }
        }
        if !prune_incompatible_providers(groups, count, &self.excluded_by) {
            return true;
        }
        groups[..count].iter().any(|candidates| {
            let mut mounts = Vec::new();
            for path in candidates {
                let Some(group) = self.excluded_by.get(path) else {
                    return false;
                };
                mounts.push(group.clone());
            }
            mounts.is_empty() || mounts_together(together, &mounts)
        })
    }
}

// Only strict consumers narrow a binding. DynamicString and DynamicBoolean
// also accept coercible values, unlike a validation result's valid field.
const OBJECT: u8 = 1;
const ARRAY: u8 = 2;
const STRING: u8 = 4;
const NUMBER: u8 = 8;
const BOOLEAN: u8 = 16;

fn require_type(types: &mut HashMap<Vec<String>, u8>, path: &[String], allowed: u8) -> bool {
    if let Some(current) = types.get_mut(path) {
        *current &= allowed;
        return *current != 0;
    }
    let common = if path == ["/"] {
        OBJECT & allowed
    } else {
        allowed
    };
    types.insert(path.to_vec(), common);
    common != 0
}

pub(crate) enum StrictArgument {
    Number,
    NumberOrString,
    Length,
    Url,
}

pub(crate) fn strict_argument(name: &str, key: &str) -> Option<StrictArgument> {
    match (name, key) {
        ("openUrl", "url") => Some(StrictArgument::Url),
        ("length", "value") => Some(StrictArgument::Length),
        ("formatNumber" | "formatCurrency", "decimals") => Some(StrictArgument::Number),
        ("@index", "offset")
        | ("formatNumber" | "formatCurrency" | "numeric" | "pluralize", "value") => {
            Some(StrictArgument::NumberOrString)
        }
        _ => None,
    }
}

pub(crate) fn boolean_argument(name: &str) -> Option<&'static str> {
    match name {
        "not" => Some("value"),
        "and" | "or" => Some("values"),
        "formatNumber" | "formatCurrency" => Some("grouping"),
        _ => None,
    }
}

fn boolean_operands(value: &Value) -> &[Value] {
    match value["@call"].as_str().and_then(boolean_argument) {
        Some("values") => value["args"]["values"]
            .as_array()
            .map_or(&[], Vec::as_slice),
        Some(key) => std::slice::from_ref(&value["args"][key]),
        None => &[],
    }
}

#[derive(Clone, Copy)]
struct MergeScope<'a> {
    basic: bool,
    at_root: bool,
    collections: &'a MountGroup,
    together: &'a MountTest<'a>,
}

fn invalid_merge(
    args: &Value,
    validation: bool,
    scope: MergeScope<'_>,
    shared: Option<&mut MergeBindings>,
) -> bool {
    let MergeScope {
        basic,
        at_root,
        collections,
        together,
    } = scope;
    let Some(parts) = args["objects"].as_array() else {
        return true;
    };
    let mut pending: Vec<_> = parts.iter().collect();
    let mut keys = HashSet::new();
    // Repeated paths must be empty, and a boolean cannot also be an operand.
    let mut paths = HashMap::new();
    let mut valid = None;
    let mut extension = false;
    while let Some(item) = pending.pop() {
        let Some(object) = item.as_object() else {
            return true;
        };
        match item["@call"].as_str() {
            Some("omochiMergeObjects") => {
                let Some(objects) = item["args"]["objects"].as_array() else {
                    return true;
                };
                pending.extend(objects);
            }
            Some(name) if basic && validation_call(name) => {
                if !keys.insert("valid") {
                    return true;
                }
            }
            Some(name)
                if name == "@index"
                    || basic
                        && (non_condition_scalar(name) || matches!(name, "and" | "or" | "not")) =>
            {
                return true;
            }
            Some(_) => extension = true,
            None => {
                if let Some(path) = item["@path"].as_str() {
                    *paths.entry(merge_path(path, at_root)).or_insert(0usize) += 1;
                    continue;
                }
                for (wire, value) in object {
                    let key = if wire.starts_with("@@") {
                        &wire[1..]
                    } else {
                        wire
                    };
                    if validation && key == "valid" {
                        valid = value["@path"]
                            .as_str()
                            .map(|path| merge_path(path, at_root));
                    }
                    if !keys.insert(key)
                        || (validation && key == "valid" && !can_be_boolean(value, basic))
                    {
                        return true;
                    }
                }
            }
        }
    }
    // Every operand is resolved recursively, including call arguments.
    let root = shared.is_none();
    let mut local = MergeBindings::default();
    let bindings = shared.unwrap_or(&mut local);
    let mut nested = Vec::new();
    let mut checks = HashSet::new();
    if paths
        .keys()
        .any(|path| !require_type(&mut bindings.types, path, OBJECT))
        || valid
            .as_ref()
            .is_some_and(|path| !require_type(&mut bindings.types, path, BOOLEAN))
    {
        return true;
    }
    if root {
        pending.push(&args["objects"]);
    }
    while let Some(item) = pending.pop() {
        match item {
            Value::Object(o) => {
                if let Some(name) = item["@call"].as_str()
                    && (basic || name == "@index")
                    && let Some(args) = item["args"].as_object()
                {
                    for (key, arg) in args {
                        if let Some(path) = arg["@path"].as_str()
                            && let Some(role) = strict_argument(name, key)
                        {
                            let allowed = match role {
                                // Resolved numeric fields may be strings, unlike wire literals.
                                StrictArgument::Number => NUMBER,
                                StrictArgument::NumberOrString => NUMBER | STRING,
                                StrictArgument::Length => STRING | ARRAY,
                                StrictArgument::Url => STRING,
                            };
                            if !require_type(
                                &mut bindings.types,
                                &merge_path(path, at_root),
                                allowed,
                            ) {
                                return true;
                            }
                        }
                    }
                }
                if basic {
                    checks.extend(boolean_operands(item).iter().map(std::ptr::from_ref));
                }
                if item["@call"] == "omochiMergeObjects" {
                    nested.push((&item["args"], checks.contains(&std::ptr::from_ref(item))));
                }
                if let Some(path) = item["@path"].as_str() {
                    bindings.reads.insert(merge_path(path, at_root));
                } else {
                    pending.extend(o.values());
                }
            }
            Value::Array(array) => pending.extend(array),
            _ => {}
        }
    }
    for (child, check) in nested {
        if invalid_merge(child, check, scope, Some(bindings)) {
            return true;
        }
    }
    let (reads, types) = (&bindings.reads, &mut bindings.types);
    // Each ancestor operand must provide the next key of every descendant
    // read. Repeated reads through one operand still supply that key once.
    let mut forced = HashMap::new();
    let mut conditional: HashMap<&str, HashMap<&[String], &[String]>> = HashMap::new();
    let lengths: HashSet<_> = paths.keys().map(Vec::len).collect();
    for source in reads.iter().chain(collections) {
        // Mounting a template requires a nonempty collection.
        let collection = collections.contains(source);
        if collection
            && (paths.get(source).is_some_and(|n| *n > 1)
                || !require_type(types, source, OBJECT | ARRAY))
        {
            return true;
        }
        for i in 1..source.len() {
            let parent = &source[..i];
            if root && types.contains_key(parent) {
                let allowed = if is_array_index(&source[i]) {
                    OBJECT | ARRAY
                } else {
                    OBJECT
                };
                if !require_type(types, parent, allowed) {
                    return true;
                }
            }
            if !lengths.contains(&i) {
                continue;
            }
            if let Some(count) = paths.get(parent) {
                let key = source[i].as_str();
                if *count > 1
                    || (validation
                        && key == "valid"
                        && (source.len() > i + 1 || !require_type(types, source, BOOLEAN)))
                    || keys.contains(key)
                    || forced.get(key).is_some_and(|seen| *seen != parent)
                {
                    return true;
                }
                if reads.contains(source) {
                    forced.insert(key, parent);
                } else {
                    // Independent mounts of a shared child need not have both keys.
                    let providers = conditional.entry(key).or_default();
                    if providers.iter().any(|(prior, other)| {
                        *other != parent
                            && mounts_together(
                                together,
                                &[
                                    HashSet::from([source.clone()]),
                                    HashSet::from([prior.to_vec()]),
                                ],
                            )
                    }) {
                        return true;
                    }
                    providers.insert(source, parent);
                }
            }
        }
    }
    let provider = forced.get("valid");
    for (path, count) in &paths {
        if *count > 1 || keys.contains("valid") || provider.is_some_and(|p| *p != path.as_slice()) {
            bindings.forbidden.insert(path.clone());
        }
        for (mount, owner) in conditional.get("valid").into_iter().flatten() {
            if *owner != path.as_slice() {
                bindings
                    .excluded_by
                    .entry(path.clone())
                    .or_default()
                    .insert(mount.to_vec());
            }
        }
    }
    if provider.is_some() || (validation && !extension && !keys.contains("valid")) {
        bindings.required.push(paths.into_keys().collect());
    } else if paths.len() > 1 {
        bindings.exclusive.push(paths.into_keys().collect());
    }
    root && bindings.incompatible(together)
}

fn component_expressions(
    node: &Value,
    basic: bool,
    mut visit: impl FnMut(&Value, bool) -> bool,
) -> bool {
    node.as_object()
        .unwrap()
        .iter()
        .all(|(key, value)| match key.as_str() {
            "@accessibility" | "@checks" => visit(value, false),
            "action" if basic => {
                visit(&value["functionCall"], true)
                    && visit(&value["event"]["userMessage"], false)
                    && value["event"]["context"]
                        .as_object()
                        .is_none_or(|entries| entries.values().all(|entry| visit(entry, false)))
            }
            "text" | "url" | "description" | "name" | "posterUrl" | "tabs" | "label" | "value"
            | "placeholder" | "options" | "min" | "max"
                if basic =>
            {
                visit(value, false)
            }
            _ => true,
        })
}

pub(crate) fn valid_common(node: &Value, catalog: &Value) -> bool {
    if !node["id"].as_str().is_some_and(crate::valid_identifier)
        || !node["component"]
            .as_str()
            .is_some_and(crate::valid_identifier)
        || node["component"] == "Surface"
        || node.get("@catalogId").is_some_and(|id| id != catalog)
        || node
            .get("@metadata")
            .is_some_and(|m| !crate::valid_metadata(m))
        || node.get("@accessibility").is_some_and(|access| {
            !access.as_object().is_some_and(|fields| {
                fields.iter().all(|(k, v)| match k.as_str() {
                    "live" => matches!(v.as_str(), Some("off" | "assertive" | "polite")),
                    "label" | "description" if catalog == BASIC_V1 => string_value(v),
                    "hidden" if catalog == BASIC_V1 => boolean_value(v),
                    "label" | "description" => v.is_string() || expression(v),
                    "hidden" => v.is_boolean() || expression(v),
                    _ => false,
                })
            })
        })
        || node.get("@checks").is_some_and(|checks| {
            !checks.as_array().is_some_and(|items| {
                items.iter().all(|c| {
                    expression(&c["condition"])
                        && !non_condition_call(
                            &c["condition"],
                            node["id"] == "root",
                            catalog == BASIC_V1,
                        )
                        && c.get("message").is_none_or(Value::is_string)
                        && c.as_object().is_some_and(|o| {
                            o.keys()
                                .all(|k| matches!(k.as_str(), "message" | "condition"))
                        })
                })
            })
        })
    {
        return false;
    }
    let basic = catalog == BASIC_V1;
    (!basic || valid_basic(node))
        && component_expressions(node, basic, |value, action| calls(value, catalog, action))
}

pub(crate) fn ordinary_children(node: &Map<String, Value>) -> impl Iterator<Item = &str> {
    ["child", "trigger", "content"]
        .into_iter()
        .filter_map(|key| node.get(key))
        .chain(
            node.get("children")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        )
        .chain(
            node.get("tabs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|tab| &tab["child"]),
        )
        .filter_map(Value::as_str)
}

fn read_template_model<'a>(data: Option<&'a Value>, parts: &[String]) -> Option<&'a Value> {
    parts.iter().fold(data, |value, part| {
        let value = value?;
        if value.is_array() {
            value.get(
                part.parse::<usize>()
                    .ok()
                    .filter(|_| is_array_index(part))?,
            )
        } else {
            value.get(part)
        }
    })
}

fn relative_binding_depth(node: &Value) -> Result<usize> {
    fn visit(value: &Value, depth: &mut usize) -> std::io::Result<()> {
        if let Some(object) = value.as_object() {
            if let Some(path) = value["@path"]
                .as_str()
                .filter(|path| *path != "." && !path.starts_with('/'))
            {
                *depth = (*depth).max(check_binding_path(path)?.len());
            }
            for item in expression_children(value, object).values() {
                visit(item, depth)?;
            }
        } else if let Some(items) = value.as_array() {
            for item in items {
                visit(item, depth)?;
            }
        }
        Ok(())
    }
    let mut depth = 0;
    let mut result = Ok(());
    component_expressions(node, true, |value, _| {
        result = visit(value, &mut depth);
        result.is_ok()
    });
    result.map_err(|error| Error::Protocol(error.to_string()))?;
    Ok(depth)
}

pub(crate) fn validate_template_paths(
    nodes: &HashMap<&str, &Value>,
    data: Option<&Value>,
) -> Result<()> {
    fn add<'a>(
        pending: &mut Vec<(&'a str, Vec<String>)>,
        count: &mut usize,
        key: &'a str,
        base: Vec<String>,
    ) -> Result<()> {
        *count += 1;
        if *count > 10_000 {
            return Err(Error::Protocol(
                "Basic template expansion limit exceeded".into(),
            ));
        }
        pending.push((key, base));
        Ok(())
    }
    let invalid = || Error::Protocol("invalid resolved template path".into());
    let mut pending = Vec::new();
    let mut count = 0;
    add(&mut pending, &mut count, "root", Vec::new())?;
    let mut depths = HashMap::new();
    while let Some((key, base)) = pending.pop() {
        let Some(node) = nodes.get(key) else { continue };
        if !base.is_empty() {
            let depth = match depths.entry(key) {
                std::collections::hash_map::Entry::Occupied(depth) => *depth.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    *entry.insert(relative_binding_depth(node)?)
                }
            };
            if base.len() + depth > 127 {
                return Err(Error::Protocol("invalid resolved binding path".into()));
            }
        }
        let node = node.as_object().unwrap();
        for child in ordinary_children(node) {
            add(&mut pending, &mut count, child, base.clone())?;
        }
        let Some(children) = node.get("children").and_then(Value::as_object) else {
            continue;
        };
        let path = children["path"].as_str().unwrap();
        let child = children["componentId"].as_str().unwrap();
        let mut resolved = if path.starts_with('/') {
            Vec::new()
        } else {
            base
        };
        if path != "." {
            resolved.extend(
                check_binding_path(path).map_err(|error| Error::Protocol(error.to_string()))?,
            );
        }
        if resolved.len() > 127 {
            return Err(invalid());
        }
        let rows = read_template_model(data, &resolved);
        let mut push = |key: &str| -> Result<()> {
            if !key.is_empty() {
                if resolved.len() >= 127 || !valid_binding_segment(key) {
                    return Err(invalid());
                }
                let mut row = resolved.clone();
                row.push(key.to_owned());
                add(&mut pending, &mut count, child, row)?;
            }
            Ok(())
        };
        match rows {
            Some(Value::Array(rows)) => {
                for index in 0..rows.len() {
                    push(&index.to_string())?;
                }
            }
            Some(Value::Object(rows)) => {
                for key in rows.keys() {
                    push(key)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn validate_template_data_updates(
    nodes: &HashMap<&str, &Value>,
    data: &mut Option<Value>,
    updates: &[&Value],
) -> Result<bool> {
    let mut changed = false;
    let scalar = |value: &Value| !value.is_null() && !is_container(value);
    let has_template = nodes.values().any(|node| node["children"].is_object());
    for update in updates {
        let path = update["path"].as_str().unwrap();
        let value = &update["value"];
        if scalar(value)
            && read_template_model(data.as_ref(), &pointer_parts(path, true, false)?)
                .is_some_and(scalar)
        {
            continue;
        }
        let mut remaining = MAX_GAPS;
        let candidate = update_at_pointer(
            data.as_ref().map(Cow::Borrowed),
            path,
            (!value.is_null()).then(|| value.clone()),
            true,
            &mut remaining,
        )?;
        if has_template {
            validate_template_paths(nodes, candidate.as_ref())?;
        }
        *data = candidate;
        changed = true;
    }
    Ok(changed)
}

pub(crate) fn template_updates_commute(data: Option<&Value>, left: &str, right: &str) -> bool {
    if left == "/" || right == "/" {
        return false;
    }
    let (Ok(left), Ok(right)) = (
        pointer_parts(left, true, false),
        pointer_parts(right, true, false),
    ) else {
        return false;
    };
    left.iter()
        .zip(&right)
        .position(|(a, b)| a != b)
        .is_some_and(|at| read_template_model(data, &left[..at]).is_some_and(Value::is_object))
}

pub(crate) fn order_template_components(
    nodes: &HashMap<&str, &Value>,
    data: Option<&Value>,
    updates: &mut [Value],
) -> Result<()> {
    fn same_traversal(before: &Value, after: &Value) -> Result<bool> {
        Ok(ordinary_children(before.as_object().unwrap())
            .eq(ordinary_children(after.as_object().unwrap()))
            && before["children"].as_object() == after["children"].as_object()
            && relative_binding_depth(before)? == relative_binding_depth(after)?)
    }
    fn validate<'a>(
        mut candidate: HashMap<&'a str, &'a Value>,
        data: Option<&Value>,
        order: &'a [Value],
    ) -> Result<()> {
        let mut pending = false;
        for node in order {
            let id = node["id"].as_str().unwrap();
            let previous = candidate.get(id).copied();
            let changed = match previous {
                Some(previous) => !same_traversal(previous, node)?,
                None => false,
            };
            // New definitions only grow the traversal. Validate the staged
            // prefix before a change that can remove mounted paths.
            if changed && pending {
                validate_template_paths(&candidate, data)?;
            }
            candidate.insert(id, node);
            if changed {
                validate_template_paths(&candidate, data)?;
                pending = false;
            } else {
                pending |= previous.is_none();
            }
        }
        if pending {
            validate_template_paths(&candidate, data)?;
        }
        Ok(())
    }
    let Err(cause) = validate(nodes.clone(), data, updates) else {
        return Ok(());
    };
    let mut candidate = nodes.clone();
    let mut remaining = Vec::new();
    let mut deferred = Vec::new();
    for (index, node) in updates.iter().enumerate() {
        let prior = nodes.get(node["id"].as_str().unwrap());
        // A leaf with no decrease in required depth can only tighten
        // validation. Its strictest prefix is the final model.
        let leaf = |value: &Value| {
            ordinary_children(value.as_object().unwrap())
                .next()
                .is_none()
                && !value["children"].is_object()
        };
        let defer = if let Some(prior) = prior {
            same_traversal(prior, node)?
                || leaf(prior)
                    && leaf(node)
                    && relative_binding_depth(prior)? <= relative_binding_depth(node)?
        } else {
            leaf(node)
        };
        if defer {
            deferred.push(index);
        } else {
            remaining.push(index);
        }
    }
    remaining.reverse();
    let mut accepted: Vec<(usize, Option<&Value>, usize)> = Vec::with_capacity(remaining.len());
    let restore = |candidate: &mut HashMap<_, _>, index: usize, previous| {
        let id = updates[index]["id"].as_str().unwrap();
        if let Some(previous) = previous {
            candidate.insert(id, previous);
        } else {
            candidate.remove(id);
        }
    };
    // Prefer parent-first order. If a legal choice leaves no safe
    // continuation, undo it and try the next independent definition.
    let mut position = 0;
    // Remaining order is stable. Bound the size of each memoized subset.
    let mut failed = std::collections::HashSet::new();
    let mut probes = remaining.len() + 10_000;
    while !remaining.is_empty() {
        if position == remaining.len() || (position == 0 && failed.contains(&remaining)) {
            if remaining.len() <= 64 {
                failed.insert(remaining.clone());
            }
            let Some((index, previous, prior_position)) = accepted.pop() else {
                return Err(cause);
            };
            restore(&mut candidate, index, previous);
            remaining.insert(prior_position, index);
            position = prior_position + 1;
            continue;
        }
        if probes == 0 {
            return Err(Error::Protocol(
                "component ordering search limit exceeded".into(),
            ));
        }
        probes -= 1;
        let index = remaining[position];
        let node = &updates[index];
        let id = node["id"].as_str().unwrap();
        let previous = candidate.insert(id, node);
        if validate_template_paths(&candidate, data).is_ok() {
            accepted.push((index, previous, position));
            remaining.remove(position);
            position = 0;
        } else {
            restore(&mut candidate, index, previous);
            position += 1;
        }
    }
    for &index in &deferred {
        let node = &updates[index];
        candidate.insert(node["id"].as_str().unwrap(), node);
    }
    validate_template_paths(&candidate, data)?;
    let ordered: Vec<_> = accepted
        .into_iter()
        .map(|(index, _, _)| index)
        .chain(deferred)
        .collect();
    let mut original: Vec<_> = updates.iter_mut().map(std::mem::take).collect();
    for (slot, index) in updates.iter_mut().zip(ordered) {
        *slot = std::mem::take(&mut original[index]);
    }
    Ok(())
}

// Revisit boolean consumers once the enclosing template paths are known.
fn validate_scoped_calls(
    node: &Map<String, Value>,
    hinted_checks: &[Value],
    at_root: bool,
    collections: &MountGroup,
    together: impl Fn(&MountGroup, &dyn Fn(&MountGroup) -> bool) -> bool,
) -> std::result::Result<(), &'static str> {
    if matches!(
        node["component"].as_str(),
        Some("TextField" | "CheckBox" | "ChoicePicker" | "Slider" | "DateTimeInput")
    ) && node
        .get("value")
        .and_then(|value| value["@path"].as_str())
        .is_some_and(|path| merge_path(path, at_root) == ["/"])
    {
        return Err("input cannot replace the model root");
    }
    if let Some(path) = node
        .get("children")
        .and_then(|children| children["path"].as_str())
    {
        check_binding_path(path).map_err(|_| "invalid data binding path")?;
    }
    let scope = MergeScope {
        basic: true,
        at_root,
        collections,
        together: &together,
    };
    let invalid = |value: &Value| invalid_operand(value, scope);
    if hinted_checks.iter().any(invalid)
        || (node["component"] == "CheckBox" && node.get("value").is_some_and(invalid))
        || node
            .get("@accessibility")
            .is_some_and(|v| invalid(&v["hidden"]))
        || node
            .get("@checks")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|c| invalid(&c["condition"])))
    {
        return Err("invalid check condition");
    }
    let mut pending = Vec::new();
    for (key, value) in node {
        match key.as_str() {
            "@metadata" => (),
            "action" => {
                if let Some(function_call) = value.get("functionCall") {
                    if invalid_merge(
                        &serde_json::json!({"objects":[{"functionCall":function_call}]}),
                        false,
                        scope,
                        None,
                    ) {
                        return Err("invalid action function arguments");
                    }
                    pending.push((function_call, true));
                }
                pending.push((&value["event"]["userMessage"], true));
                if let Some(event) = value.get("event") {
                    // Context keys are data. A missing message binding is
                    // optional, but a call must succeed on the same click.
                    let context = event.get("context").and_then(Value::as_object);
                    let entries = context.into_iter().flat_map(Map::values);
                    pending.extend(entries.clone().map(|entry| (entry, true)));
                    let values: Vec<_> = entries
                        .chain(
                            event
                                .get("userMessage")
                                .filter(|message| message["@call"].is_string()),
                        )
                        .collect();
                    if invalid_merge(
                        &serde_json::json!({"objects":[{"values":values}]}),
                        false,
                        scope,
                        None,
                    ) {
                        return Err("invalid merge input");
                    }
                }
            }
            _ => pending.push((value, false)),
        }
    }
    while let Some((value, mut within_call)) = pending.pop() {
        match value {
            Value::Object(o) => {
                if let Some(path) = o.get("@path").and_then(Value::as_str) {
                    check_binding_path(path).map_err(|_| "invalid data binding path")?;
                }
                if at_root && value["@call"] == "@index" {
                    return Err("@index outside a template");
                }
                if !within_call && value["@call"].is_string() {
                    if invalid_merge(
                        &serde_json::json!({"objects":[{"expression":value}]}),
                        false,
                        scope,
                        None,
                    ) {
                        return Err("invalid function arguments");
                    }
                    within_call = true;
                }
                if value["@call"] == "omochiMergeObjects"
                    && invalid_merge(&value["args"], false, scope, None)
                {
                    return Err("invalid merge input");
                }
                if value["@call"].as_str().and_then(boolean_argument).is_some() && invalid(value) {
                    return Err("invalid check condition");
                }
                pending.extend(o.values().map(|item| (item, within_call)));
            }
            Value::Array(items) => pending.extend(items.iter().map(|item| (item, within_call))),
            _ => (),
        }
    }
    Ok(())
}

// Last definition wins across batches. Only traverse validated Basic child
// sites, including definitions that could become reachable in a later update.
pub(crate) fn validate_basic_tree<'a>(
    nodes: impl Iterator<Item = &'a Map<String, Value>>,
    hinted_checks: impl Fn(&str) -> &'a [Value],
) -> std::result::Result<(), &'static str> {
    let nodes: HashMap<_, _> = nodes
        .map(|node| (node["id"].as_str().unwrap(), node))
        .collect();
    let mut active = HashSet::new();
    let mut done = HashSet::new();
    let mut order = Vec::new();
    let mut pending = Vec::new();
    for &root in nodes.keys() {
        pending.push((root, false));
        while let Some((id, leaving)) = pending.pop() {
            if leaving {
                active.remove(id);
                done.insert(id);
                order.push(id);
                continue;
            }
            let Some(node) = nodes.get(id) else { continue };
            if done.contains(id) {
                continue;
            }
            if !active.insert(id) {
                return Err("cyclic Basic child reference");
            }
            pending.push((id, true));
            pending.extend(ordinary_children(node).map(|child| (child, false)));
            if let Some(template) = node.get("children").and_then(|v| v["componentId"].as_str()) {
                pending.push((template, false));
            }
        }
    }
    // Parent-first order combines every path to a shared definition.
    let mut ordinary = HashSet::from(["root"]);
    let mut owners: HashMap<&str, HashSet<Vec<String>>> = HashMap::from([("root", HashSet::new())]);
    type Edge<'a> = (&'a str, Option<Vec<String>>);
    let mut parents: HashMap<&str, Vec<Edge>> = HashMap::new();
    for id in order.into_iter().rev() {
        let node = nodes[id];
        let Some(collections) = owners.remove(id) else {
            validate_scoped_calls(node, hinted_checks(id), false, &HashSet::new(), |_, _| {
                false
            })?;
            continue;
        };
        let at_root = ordinary.contains(id);
        // Follow real mount chains and cache equivalent relevant paths.
        let together = |relevant: &MountGroup, matches: &dyn Fn(&MountGroup) -> bool| {
            let mut pending = vec![(id, Vec::new())];
            let mut seen = HashSet::new();
            let mut evaluated = HashSet::new();
            while let Some((child, paths)) = pending.pop() {
                if !seen.insert((child, paths.clone())) {
                    continue;
                }
                if !paths.is_empty()
                    && evaluated.insert(paths.clone())
                    && matches(&paths.iter().cloned().collect())
                {
                    return true;
                }
                for (parent, path) in parents.get(child).into_iter().flatten() {
                    let mut next = paths.clone();
                    if let Some(path) = path
                        && relevant.contains(path)
                        && let Err(index) = next.binary_search(path)
                    {
                        next.insert(index, path.clone());
                    }
                    pending.push((*parent, next));
                }
            }
            false
        };
        if at_root {
            validate_scoped_calls(node, hinted_checks(id), true, &HashSet::new(), |_, _| false)?;
        }
        if !at_root || !collections.is_empty() {
            validate_scoped_calls(node, hinted_checks(id), false, &collections, together)?;
        }
        for child in ordinary_children(node) {
            if at_root {
                ordinary.insert(child);
            }
            parents.entry(child).or_default().push((id, None));
            owners
                .entry(child)
                .or_default()
                .extend(collections.iter().cloned());
        }
        if let Some(children) = node.get("children").and_then(Value::as_object) {
            let child = children["componentId"].as_str().unwrap();
            let paths = owners.entry(child).or_default();
            let nested = !collections.is_empty();
            paths.extend(collections);
            let path = children["path"].as_str().unwrap();
            let collection = (at_root || path.starts_with('/')).then(|| merge_path(path, true));
            paths.extend(collection.iter().cloned());
            let edges = parents.entry(child).or_default();
            // A relative collection is absolute only on an ordinary root mount.
            if at_root && !path.starts_with('/') {
                edges.push(("root", collection));
                if nested {
                    edges.push((id, None));
                }
            } else {
                edges.push((id, collection));
            }
        }
    }
    Ok(())
}

fn validate_nodes(
    nodes: &[Value],
    catalog: &Value,
    retained: &[(String, Value)],
    mut validate: impl FnMut(usize, &Value) -> std::result::Result<(), String>,
) -> Result<()> {
    let invalid = || Error::Protocol("invalid components".into());
    let mut seen = std::collections::HashSet::new();
    if nodes.is_empty() {
        return Err(invalid());
    }
    for (index, node) in nodes.iter().enumerate() {
        // Account for the service frame, message, body and components array.
        depth(node, 4)?;
        // Preserve the renderer's field-specific error path before the generic
        // catalog check rejects the same definition.
        validate(index, node).map_err(Error::Protocol)?;
        let id = node["id"].as_str().ok_or_else(invalid)?;
        if !seen.insert(id) || !valid_common(node, catalog) {
            return Err(invalid());
        }
    }
    if catalog == BASIC_V1 {
        validate_basic_tree(
            retained
                .iter()
                .map(|(_, node)| node)
                .chain(nodes)
                .filter_map(Value::as_object),
            |_| &[],
        )
        .map_err(|reason| Error::Protocol(reason.into()))?;
    }
    Ok(())
}

const KINDS: [&str; 4] = [
    "createSurface",
    "updateComponents",
    "updateDataModel",
    "deleteSurface",
];

#[cfg(feature = "runtime")]
fn body<'a>(message: &'a Value, key: &str) -> Option<&'a Map<String, Value>> {
    message.get(key).and_then(Value::as_object)
}

#[cfg(feature = "runtime")]
pub(crate) fn validate_message_surface_id(message: &Value) -> Result<()> {
    for key in [
        "createSurface",
        "updateComponents",
        "updateDataModel",
        "deleteSurface",
    ] {
        if message.get(key).is_some() {
            surface_id(message, key)?;
        }
    }
    Ok(())
}

pub fn validate_client(
    message: &Map<String, Value>,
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
        || !action
            .get("timestamp")
            .and_then(Value::as_str)
            .is_some_and(|timestamp| valid_date_time(timestamp, b"Tt"))
        || action.get("userMessage").is_some_and(|v| !v.is_string())
        || action.get("catalogId").is_some_and(|v| v != catalog)
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(feature = "runtime")]
fn surface_id<'a>(message: &'a Value, key: &str) -> Result<&'a str> {
    body(message, key)
        .and_then(|object| object.get("surfaceId"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error::Protocol(format!("{key} must contain a nonempty string surfaceId")))
}

impl A2uiSnapshot {
    /// Number of successful creates, including deleted surfaces. Subscribers
    /// advance their delivery cursor once per ordered create after replay.
    pub fn generation_watermark(&self) -> u64 {
        self.next_generation
    }

    /// Resolve a client frame against the active surface before dispatch.
    pub fn client_generation(&self, message: &Value) -> Option<u64> {
        let id = message.get("action").or_else(|| message.get("error"))?["surfaceId"].as_str()?;
        Some(self.surfaces[self.index_of(id)?].1.generation)
    }
    pub fn is_expired_client(&self, message: &Value) -> bool {
        self.is_expired_client_on(message, None)
    }

    /// Only ignore well-formed notifications or actions with no live owner.
    /// A renderer may report an error before identifying a surface.
    pub fn is_expired_client_on(&self, message: &Value, route: Option<&str>) -> bool {
        let Some(frame) = message.as_object() else {
            return false;
        };
        let Some(id) = frame
            .get("action")
            .or_else(|| frame.get("error"))
            .and_then(|v| v["surfaceId"].as_str())
        else {
            return false;
        };
        let scoped = match route {
            Some(route) => format!("{route}/{id}"),
            None => id.to_owned(),
        };
        if (id.is_empty() && !frame.contains_key("error")) || self.version(&scoped).is_some() {
            return false;
        }
        let Some(body) = frame.get("action").or_else(|| frame.get("error")) else {
            return false;
        };
        let catalog = body
            .get("catalogId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        message["version"] == "1.0" && validate_client(frame, |_| true, catalog).is_ok()
    }
    pub fn check_client(&self, message: &Value, route: Option<&str>) -> Result<()> {
        let invalid = || Error::Protocol("invalid A2UI client message".into());
        let frame = message.as_object().ok_or_else(invalid)?;
        if frame.contains_key("action") == frame.contains_key("error") {
            return Err(invalid());
        }
        let id = frame
            .get("action")
            .or_else(|| frame.get("error"))
            .and_then(|body| body["surfaceId"].as_str())
            .ok_or_else(invalid)?;
        let scoped = match route {
            Some(route) => format!("{route}/{id}"),
            None => id.to_owned(),
        };
        let version = message["version"].as_str().ok_or_else(invalid)?;
        if self.version(&scoped).is_some_and(|v| v != version) {
            return Err(invalid());
        }
        match version {
            "1.0" => {
                let surface = &self.surfaces[self.index_of(&scoped).ok_or_else(invalid)?].1;
                let catalog = surface.create["createSurface"]["catalogId"]
                    .as_str()
                    .ok_or_else(invalid)?;
                validate_client(frame, |s| s == id, catalog)?;
                if let Some(action) = frame.get("action") {
                    let source = action["sourceComponentId"].as_str().ok_or_else(invalid)?;
                    let (_, node) = surface
                        .components
                        .iter()
                        .find(|(key, _)| key == source)
                        .ok_or_else(invalid)?;
                    if node.get("@catalogId").is_some_and(|id| id != catalog) {
                        return Err(invalid());
                    }
                }
                Ok(())
            }
            _ => Err(invalid()),
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Validate each effective definition in wire order and return an updated
    /// snapshot. A rejected batch never clones the retained surface model.
    pub fn with_validated_components(
        &self,
        surface_id: &str,
        batch: &[Value],
        validate: impl FnMut(usize, &Value) -> std::result::Result<(), String>,
    ) -> Result<Self> {
        let index = self.surface_index(surface_id)?;
        let updates = self.surfaces[index].1.prepare_components(batch, validate)?;
        let mut next = self.clone();
        next.surfaces[index].1.commit_components(updates);
        Ok(next)
    }

    /// Borrow an accepted model without replaying or copying its components.
    #[doc(hidden)]
    pub fn data_model(&self, id: &str) -> Option<&Value> {
        self.surfaces[self.index_of(id)?].1.data.as_ref()
    }

    pub fn version(&self, id: &str) -> Option<&str> {
        self.surfaces[self.index_of(id)?].1.create["version"].as_str()
    }

    pub fn apply(&mut self, message: &Value) -> Result<()> {
        let invalid = || Error::Protocol("invalid A2UI surface message".into());
        let version = message["version"].as_str().ok_or_else(invalid)?;
        let modern = match version {
            "1.0" => true,
            _ => return Err(invalid()),
        };
        let mut kinds = KINDS.into_iter().filter(|k| message.get(k).is_some());
        let kind = kinds.next().ok_or_else(invalid)?;
        if kinds.next().is_some() {
            return Err(invalid());
        }
        let update = message[kind].as_object().ok_or_else(invalid)?;
        let id = update
            .get("surfaceId")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        if id.is_empty() {
            return Err(Error::Protocol("expected nonempty string surfaceId".into()));
        }
        if self.version(id).is_some_and(|v| v != version) {
            return Err(Error::Protocol("A2UI version mismatch".into()));
        }
        if modern {
            let allowed: &[&str] = match kind {
                "createSurface" => &[
                    "surfaceId",
                    "catalogId",
                    "sendDataModel",
                    "components",
                    "dataModel",
                    "metadata",
                ],
                "updateComponents" => &["surfaceId", "components"],
                "updateDataModel" => &["surfaceId", "path", "value"],
                _ => &["surfaceId"],
            };
            if message.as_object().unwrap().len() != 2
                || update.keys().any(|key| !allowed.contains(&key.as_str()))
            {
                return Err(invalid());
            }
        }
        match kind {
            "createSurface" => {
                if self.index_of(id).is_some() {
                    return Err(Error::Protocol(format!("surface already exists: {id:?}")));
                }
                let mut surface = SurfaceSnapshot {
                    generation: self.next_generation.checked_add(1).ok_or_else(invalid)?,
                    create: message.clone(),
                    components: vec![],
                    data: None,
                    has_data: false,
                };
                if modern {
                    let create = surface.create[kind].as_object_mut().unwrap();
                    if !create.get("catalogId").is_some_and(Value::is_string)
                        || create.get("sendDataModel").is_some_and(|v| !v.is_boolean())
                        || create
                            .get("metadata")
                            .is_some_and(|v| !crate::valid_metadata(v))
                        || create.get("dataModel").is_some_and(|v| !v.is_object())
                    {
                        return Err(invalid());
                    }
                    if let Some(metadata) = create.get("metadata") {
                        depth(metadata, 3)?;
                    }
                    if let Some(nodes) = create.remove("components") {
                        let nodes = nodes.as_array().ok_or_else(invalid)?;
                        validate_nodes(nodes, &create["catalogId"], &[], |_, _| Ok(()))?;
                        surface.components = nodes
                            .iter()
                            .map(|v| (v["id"].as_str().unwrap().to_owned(), v.clone()))
                            .collect();
                    }
                    surface.data = create.remove("dataModel");
                    if let Some(data) = &surface.data {
                        depth(data, 3)?;
                    }
                    surface.has_data = surface.data.is_some();
                    if create["catalogId"] == BASIC_V1 {
                        surface.validate_template_paths(&[], surface.data.as_ref())?;
                    }
                }
                self.next_generation = surface.generation;
                self.surfaces.push((id.to_owned(), surface));
            }
            "updateComponents" => {
                let surface = self.surface_mut(id)?;
                let batch = update
                    .get("components")
                    .and_then(Value::as_array)
                    .ok_or_else(invalid)?;
                let updates = surface.prepare_components(batch, |_, _| Ok(()))?;
                surface.commit_components(updates);
            }
            "updateDataModel" => {
                let path = match update.get("path") {
                    None => "/",
                    Some(v) => v.as_str().ok_or_else(invalid)?,
                };
                let mut value = update.get("value").cloned();
                if modern {
                    if value.is_none() {
                        return Err(invalid());
                    }
                    value = value.filter(|v| !v.is_null());
                }
                let surface = self.surface_mut(id)?;
                let mut remaining = MAX_GAPS;
                let candidate = update_at_pointer(
                    surface.data.as_ref().map(Cow::Borrowed),
                    path,
                    value,
                    modern,
                    &mut remaining,
                )?;
                if modern {
                    if let Some(v) = &candidate {
                        depth(v, 3)?;
                    }
                }
                surface.validate_template_paths(&[], candidate.as_ref())?;
                surface.data = candidate;
                surface.has_data = true;
            }
            _ => self.surfaces.retain(|(existing, _)| existing != id),
        }
        Ok(())
    }

    pub fn messages(&self) -> Vec<Value> {
        let mut cursor = SnapshotCursor::default();
        std::iter::from_fn(|| self.next_message(&mut cursor)).collect()
    }

    pub fn next_message(&self, cursor: &mut SnapshotCursor) -> Option<Value> {
        loop {
            let (id, surface) = self.surfaces.get(cursor.surface)?;
            let phase = cursor.phase;
            cursor.phase += 1;
            match phase {
                0 => return Some(surface.create.clone()),
                1 if !surface.components.is_empty() => {
                    return Some(serde_json::json!({
                        "version":surface.create["version"],
                        "updateComponents": {"surfaceId": id, "components": surface.components.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>()}
                    }));
                }
                2 if surface.has_data => {
                    let mut body = Map::new();
                    body.insert("surfaceId".into(), id.clone().into());
                    body.insert("path".into(), "/".into());
                    if let Some(data) = &surface.data {
                        body.insert("value".into(), data.clone());
                    }
                    return Some(
                        serde_json::json!({"version":surface.create["version"],"updateDataModel":body}),
                    );
                }
                3 => {
                    cursor.surface += 1;
                    cursor.phase = 0;
                }
                _ => {}
            }
        }
    }

    pub fn surface_ids(&self) -> Vec<String> {
        self.surfaces.iter().map(|(id, _)| id.clone()).collect()
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.surfaces
            .iter()
            .position(|(existing, _)| existing == id)
    }

    fn surface_index(&self, id: &str) -> Result<usize> {
        self.index_of(id)
            .ok_or_else(|| Error::Protocol(format!("unknown surface: {id:?}")))
    }

    fn surface_mut(&mut self, id: &str) -> Result<&mut SurfaceSnapshot> {
        let index = self.surface_index(id)?;
        Ok(&mut self.surfaces[index].1)
    }
}

impl SurfaceSnapshot {
    fn validate_template_paths(
        &self,
        updates: &[(String, Value)],
        data: Option<&Value>,
    ) -> Result<()> {
        if self.create["version"] == "1.0" && self.create["createSurface"]["catalogId"] == BASIC_V1
        {
            validate_template_paths(
                &self
                    .components
                    .iter()
                    .chain(updates)
                    .map(|(id, node)| (id.as_str(), node))
                    .collect(),
                data,
            )?;
        }
        Ok(())
    }

    fn prepare_components(
        &self,
        batch: &[Value],
        mut validate: impl FnMut(usize, &Value) -> std::result::Result<(), String>,
    ) -> Result<Vec<(String, Value)>> {
        if self.create["version"] == "1.0" {
            validate_nodes(
                batch,
                &self.create["createSurface"]["catalogId"],
                &self.components,
                validate,
            )?;
            // Each 1.0 definition has a unique ID and an explicit type.
            let updates: Vec<_> = batch
                .iter()
                .map(|node| (node["id"].as_str().unwrap().to_owned(), node.clone()))
                .collect();
            self.validate_template_paths(&updates, self.data.as_ref())?;
            return Ok(updates);
        }
        // Only the first definition of an ID in this batch can inherit from the
        // retained surface. Later replacements inherit from the staged entry.
        let mut needed = HashSet::new();
        for input in batch.iter().rev() {
            if let Some(id) = input["id"].as_str() {
                if input.get("component").is_none() {
                    needed.insert(id);
                } else {
                    needed.remove(id);
                }
            }
        }
        let mut retained_types = HashMap::new();
        for (id, wire) in &self.components {
            if needed.is_empty() {
                break;
            }
            if needed.remove(id.as_str()) {
                if let Some(kind) = wire["component"].as_str() {
                    retained_types.insert(id.as_str(), kind);
                }
            }
        }

        let mut updates: Vec<(String, Value)> = Vec::new();
        let mut positions = HashMap::new();
        for (i, input) in batch.iter().enumerate() {
            let id = match input["id"].as_str() {
                Some(id) => id,
                None => {
                    validate(i, input).map_err(Error::Protocol)?;
                    return Err(Error::Protocol("component must contain a string id".into()));
                }
            };
            let index = *positions.entry(id).or_insert(updates.len());
            let mut wire = input.clone();
            let mut previous = updates.get_mut(index);
            if wire.get("component").is_none() {
                // Move the type from a superseded entry. Even a long inherited
                // type is copied from retained state at most once for this ID.
                let kind = match previous.as_deref_mut() {
                    Some((_, prior)) => prior
                        .get_mut("component")
                        .filter(|v| v.is_string())
                        .map(Value::take),
                    None => retained_types
                        .get(id)
                        .map(|&kind| Value::String(kind.into())),
                };
                if let Some(kind) = kind {
                    wire["component"] = kind;
                }
            }
            validate(i, &wire).map_err(Error::Protocol)?;
            match previous {
                Some(slot) => slot.1 = wire,
                None => updates.push((id.into(), wire)),
            }
        }
        Ok(updates)
    }

    fn commit_components(&mut self, updates: Vec<(String, Value)>) {
        for (component_id, component) in updates {
            match self
                .components
                .iter_mut()
                .find(|(id, _)| id == &component_id)
            {
                Some(slot) => slot.1 = component,
                None => self.components.push((component_id, component)),
            }
        }
    }
}
