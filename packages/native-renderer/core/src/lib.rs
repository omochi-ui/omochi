//! Transport-independent, embeddable v0.9 Basic Catalog panel.
use chrono::{SecondsFormat, Utc};
use indexmap::IndexMap;
use omochi_ui::{A2uiSnapshot, data_path};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

// Shared subtrees can expand into many rows from a small component list.
const MAX_COMPONENT_VISITS: usize = 100_000;
const BASIC: &str = "https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json";

#[derive(Deserialize)]
#[serde(tag = "component")]
enum Component {
    Column {
        children: Vec<String>,
    },
    Text {
        text: TextValue,
    },
    Button {
        child: String,
        action: EventAction,
        #[serde(default)]
        checks: Vec<Value>,
    },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum TextValue {
    Literal(String),
    Reference { path: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventAction {
    event: Event,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    name: String,
    #[serde(default)]
    context: Map<String, Value>,
}

/// Ordered leaves of nested vertical Columns, with data references resolved.
#[derive(Debug)]
pub enum Item {
    Text { text: String },
    Button { id: String, label: String },
}

#[derive(Default)]
struct Surface {
    snapshot: A2uiSnapshot,
    items: Vec<Item>,
    events: HashMap<String, (String, Value)>,
    action_model: Option<Value>,
}

#[derive(Default)]
pub struct Panel {
    surfaces: IndexMap<String, Surface>,
}

fn lookup<'a>(model: Option<&'a Value>, path: &str) -> Result<Option<&'a Value>, String> {
    if path.is_empty() || path == "/" {
        return Ok(model);
    }
    if !path.starts_with('/') {
        return Err(format!("expected absolute data reference: {path}"));
    }
    Ok(model.and_then(|root| root.pointer(path)))
}

/// Resolve each expression even if a sibling is pending, so syntax errors still reject the update.
fn resolve_values<'a>(
    values: impl IntoIterator<Item = &'a mut Value>,
    model: Option<&Value>,
) -> Result<bool, String> {
    let mut ready = true;
    for value in values {
        ready &= resolve(value, model)?;
    }
    Ok(ready)
}

fn resolve(expr: &mut Value, model: Option<&Value>) -> Result<bool, String> {
    match expr {
        Value::Object(object) if object.contains_key("call") => {
            Err("function expressions are outside the native panel subset".into())
        }
        Value::Object(object) if object.contains_key("path") => {
            if object.len() != 1 {
                return Err("unexpected field in data reference".into());
            }
            let path = object["path"]
                .as_str()
                .ok_or("expected string data reference")?;
            if let Some(value) = lookup(model, path)? {
                *expr = value.clone();
                Ok(true)
            } else {
                Ok(false)
            }
        }
        Value::Object(object) => resolve_values(object.values_mut(), model),
        Value::Array(array) => resolve_values(array, model),
        _ => Ok(true),
    }
}

impl TextValue {
    fn display(&self, model: Option<&Value>) -> Result<String, String> {
        match self {
            Self::Literal(s) => Ok(s.clone()),
            // Component and model deltas can arrive in separate messages.
            Self::Reference { path } => Ok(lookup(model, path)?
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()),
        }
    }
}

fn validate_theme(value: &Value) -> Result<(), String> {
    let theme = value.as_object().ok_or("expected theme object")?;
    if let Some(color) = theme.get("primaryColor") {
        let hex = color.as_str().and_then(|color| color.strip_prefix('#'));
        if !hex.is_some_and(|digits| {
            digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return Err("theme.primaryColor must be a six-digit hexadecimal color".into());
        }
    }
    if let Some(icon) = theme.get("iconUrl") {
        let uri = icon.as_str().ok_or("theme.iconUrl must be a string")?;
        fluent_uri::Uri::parse(uri).map_err(|_| "theme.iconUrl must be an absolute URI")?;
    }
    if theme
        .get("agentDisplayName")
        .is_some_and(|name| !name.is_string())
    {
        return Err("theme.agentDisplayName must be a string".into());
    }
    Ok(())
}

// The renderer uses the layout, label and action fields. The Basic Catalog also
// permits presentation attributes, whose wire types still apply when a host
// uses its own presentation.
fn validate_attributes(value: &Value) -> Result<(), String> {
    let object = value.as_object().ok_or("expected component object")?;
    let kind = value["component"]
        .as_str()
        .ok_or("expected component type")?;
    for (key, value) in object {
        let valid = match (kind, key.as_str()) {
            (_, "id" | "component")
            | ("Column", "children")
            | ("Text", "text")
            | ("Button", "child" | "action" | "checks") => true,
            (_, "weight") => value.is_number(),
            (_, "accessibility") => {
                let attributes = value.as_object().ok_or("expected accessibility object")?;
                // AccessibilityAttributes allows extensions in addition to these two fields.
                for key in ["label", "description"] {
                    if let Some(value) = attributes.get(key) {
                        let text: TextValue =
                            serde_json::from_value(value.clone()).map_err(|_| {
                                format!("expected string or data reference in accessibility.{key}")
                            })?;
                        if let TextValue::Reference { path } = text {
                            lookup(None, &path)?;
                        }
                    }
                }
                true
            }
            ("Column", "align") => {
                matches!(value.as_str(), Some("center" | "end" | "start" | "stretch"))
            }
            ("Column", "justify") => matches!(
                value.as_str(),
                Some(
                    "center"
                        | "end"
                        | "start"
                        | "stretch"
                        | "spaceBetween"
                        | "spaceAround"
                        | "spaceEvenly"
                )
            ),
            ("Text", "variant") => matches!(
                value.as_str(),
                Some("h1" | "h2" | "h3" | "h4" | "h5" | "caption" | "body")
            ),
            ("Button", "variant") => {
                matches!(value.as_str(), Some("default" | "primary" | "borderless"))
            }
            _ => return Err(format!("unexpected {kind} field: {key}")),
        };
        if !valid {
            return Err(format!("invalid {kind}.{key}"));
        }
    }
    Ok(())
}

impl Component {
    fn from_wire(value: &Value) -> Result<Self, String> {
        validate_attributes(value)?;
        let mut component: Self =
            serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        // An absent model leaves expressions intact while checking their syntax.
        match &mut component {
            Self::Text {
                text: TextValue::Reference { path },
            } => {
                lookup(None, path)?;
            }
            Self::Button { action, checks, .. } => {
                if !checks.is_empty() {
                    return Err("button checks are outside the native panel subset".into());
                }
                resolve_values(action.event.context.values_mut(), None)?;
            }
            _ => {}
        }
        Ok(component)
    }
}

impl Surface {
    fn compile(
        snapshot: A2uiSnapshot,
        mut components: HashMap<String, Component>,
    ) -> Result<Self, String> {
        let mut surface = Self {
            snapshot,
            ..Default::default()
        };
        let mut model = Some(json!({}));
        let mut send_data_model = false;
        for msg in surface.snapshot.messages() {
            if msg["createSurface"]["sendDataModel"] == true {
                send_data_model = true;
            }
            if let Some(update) = msg.get("updateDataModel") {
                model = update.get("value").cloned();
            }
            if let Some(batch) = msg
                .pointer("/updateComponents/components")
                .and_then(Value::as_array)
            {
                for value in batch {
                    let id = value["id"].as_str().ok_or("missing component id")?;
                    if !components.contains_key(id) {
                        // Previously accepted definitions are already validated.
                        let component = serde_json::from_value(value.clone())
                            .map_err(|e| format!("component {id}: {e}"))?;
                        components.insert(id.to_owned(), component);
                    }
                }
            }
        }
        enum Visit<'a> {
            Enter(&'a str),
            LeaveColumn(&'a str),
        }
        let mut pending = vec![Visit::Enter("root")];
        let mut ancestors = HashSet::new();
        let mut remaining = MAX_COMPONENT_VISITS - 1;
        while let Some(visit) = pending.pop() {
            let id = match visit {
                Visit::Enter(id) => id,
                Visit::LeaveColumn(id) => {
                    ancestors.remove(id);
                    continue;
                }
            };
            let Some(component) = components.get(id) else {
                // The definition can arrive in a later updateComponents message.
                continue;
            };
            match component {
                Component::Column { children } => {
                    if !ancestors.insert(id) {
                        return Err(format!("cycle in component tree: {id}"));
                    }
                    remaining = remaining
                        .checked_sub(children.len())
                        .ok_or("expanded panel exceeds component limit")?;
                    pending.push(Visit::LeaveColumn(id));
                    pending.extend(children.iter().rev().map(|id| Visit::Enter(id)));
                }
                Component::Text { text } => surface.items.push(Item::Text {
                    text: text.display(model.as_ref())?,
                }),
                Component::Button { child, action, .. } => {
                    let Some(label) = components.get(child) else {
                        continue;
                    };
                    let Component::Text { text } = label else {
                        return Err(format!("button {id} needs a Text child"));
                    };
                    let event = &action.event;
                    let mut context = event.context.clone();
                    if resolve_values(context.values_mut(), model.as_ref())? {
                        surface
                            .events
                            .insert(id.to_owned(), (event.name.clone(), Value::Object(context)));
                    }
                    surface.items.push(Item::Button {
                        id: id.to_owned(),
                        label: text.display(model.as_ref())?,
                    });
                }
            }
        }
        if send_data_model {
            surface.action_model = Some(model.unwrap_or_else(|| json!({})));
        }
        Ok(surface)
    }
}

impl Panel {
    pub fn apply_json(&mut self, message: &str) -> Result<(), String> {
        let value = serde_json::from_str(message).map_err(|e| e.to_string())?;
        self.apply(&value)
    }

    /// Validate and materialize a single message atomically. On error keep the last usable panel.
    pub fn apply(&mut self, message: &Value) -> Result<(), String> {
        if message["version"] != "v0.9" {
            return Err("expected A2UI v0.9".into());
        }
        let kinds: [(&str, &[&str]); 4] = [
            (
                "createSurface",
                &["surfaceId", "catalogId", "theme", "sendDataModel"],
            ),
            ("updateComponents", &["surfaceId", "components"]),
            ("updateDataModel", &["surfaceId", "path", "value"]),
            ("deleteSurface", &["surfaceId"]),
        ];
        let envelope = message
            .as_object()
            .ok_or("expected a server message object")?;
        if envelope.len() != 2 {
            return Err("expected only version and one server message".into());
        }
        let (kind, fields) = kinds
            .into_iter()
            .find(|(kind, _)| envelope.contains_key(*kind))
            .ok_or("missing server message")?;
        let body = &message[kind];
        let object = body.as_object().ok_or("expected a server message body")?;
        if let Some(key) = object.keys().find(|key| !fields.contains(&key.as_str())) {
            return Err(format!("unexpected {kind} field: {key}"));
        }
        let id = body["surfaceId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("expected nonempty string surfaceId")?;
        if kind == "deleteSurface" {
            self.surfaces.shift_remove(id);
            return Ok(());
        }
        if kind == "createSurface" {
            if body["catalogId"] != BASIC {
                return Err("expected v0.9 Basic Catalog".into());
            }
            if let Some(theme) = object.get("theme") {
                validate_theme(theme)?;
            }
            if object.get("sendDataModel").is_some_and(|v| !v.is_boolean()) {
                return Err("expected boolean sendDataModel".into());
            }
        }
        let mut components = HashMap::new();
        if kind == "updateComponents" {
            let batch = body["components"]
                .as_array()
                .ok_or("expected component array")?;
            if batch.is_empty() {
                return Err("expected at least one component".into());
            }
            for value in batch {
                let id = value["id"].as_str().ok_or("expected string component id")?;
                let component =
                    Component::from_wire(value).map_err(|e| format!("component {id}: {e}"))?;
                components.insert(id.to_owned(), component);
            }
        }
        data_path::validate(message).map_err(|e| e.to_string())?;
        let mut snapshot = self
            .surfaces
            .get(id)
            .map(|s| s.snapshot.clone())
            .unwrap_or_default();
        snapshot.apply(message).map_err(|e| e.to_string())?;
        self.surfaces
            .insert(id.to_owned(), Surface::compile(snapshot, components)?);
        Ok(())
    }

    pub fn surface_ids(&self) -> Vec<String> {
        self.surfaces.keys().cloned().collect()
    }

    pub fn items(&self, surface: &str) -> &[Item] {
        self.surfaces
            .get(surface)
            .map(|s| s.items.as_slice())
            .unwrap_or_default()
    }

    /// A button is enabled when all action context references exist in the current model.
    pub fn can_activate(&self, surface: &str, id: &str) -> bool {
        self.surfaces
            .get(surface)
            .is_some_and(|s| s.events.contains_key(id))
    }

    pub fn action(&self, surface: &str, id: &str) -> Option<Value> {
        let (name, context) = self.surfaces.get(surface)?.events.get(id)?;
        let mut message = json!({"version":"v0.9","action":{"name":name,"surfaceId":surface,"sourceComponentId":id,
            "timestamp":Utc::now().to_rfc3339_opts(SecondsFormat::Millis,true),"context":context}});
        let models: BTreeMap<_, _> = self
            .surfaces
            .iter()
            .filter_map(|(id, surface)| surface.action_model.as_ref().map(|model| (id, model)))
            .collect();
        if !models.is_empty() {
            message["metadata"] =
                json!({"a2uiClientDataModel":{"version":"v0.9","surfaces":models}});
        }
        Some(message)
    }
}
