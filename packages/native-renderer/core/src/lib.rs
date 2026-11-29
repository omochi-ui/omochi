//! Transport-independent, embeddable v0.9 Basic Catalog panel.
use chrono::{SecondsFormat, Utc};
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
#[serde(untagged)]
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
    surfaces: BTreeMap<String, Surface>,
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

impl Surface {
    fn compile(snapshot: A2uiSnapshot) -> Result<Self, String> {
        let mut surface = Self {
            snapshot,
            ..Default::default()
        };
        let mut components = HashMap::new();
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
                    let mut component: Component = serde_json::from_value(value.clone())
                        .map_err(|e| format!("component {id}: {e}"))?;
                    // Validate syntax even when the component or its child is not yet visible.
                    // An absent model leaves expressions intact for resolution during rendering.
                    match &mut component {
                        Component::Text {
                            text: TextValue::Reference { path },
                        } => {
                            lookup(None, path)?;
                        }
                        Component::Button { action, checks, .. } => {
                            if !checks.is_empty() {
                                return Err(format!(
                                    "button {id}: checks are outside the native panel subset"
                                ));
                            }
                            resolve_values(action.event.context.values_mut(), None)?;
                        }
                        _ => {}
                    }
                    components.insert(id.to_owned(), component);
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
            .ok_or("expected string surfaceId")?;
        if kind == "deleteSurface" {
            self.surfaces
                .remove(id)
                .ok_or_else(|| format!("unknown surface: {id}"))?;
            return Ok(());
        }
        if kind == "createSurface" {
            if body["catalogId"] != BASIC {
                return Err("expected v0.9 Basic Catalog".into());
            }
            if object.get("theme").is_some_and(|v| !v.is_object())
                || object.get("sendDataModel").is_some_and(|v| !v.is_boolean())
            {
                return Err("expected an object theme and boolean sendDataModel".into());
            }
        }
        if kind == "updateComponents" && body["components"].as_array().is_some_and(Vec::is_empty) {
            return Err("expected at least one component".into());
        }
        data_path::validate(message).map_err(|e| e.to_string())?;
        let mut snapshot = self
            .surfaces
            .get(id)
            .map(|s| s.snapshot.clone())
            .unwrap_or_default();
        snapshot.apply(message).map_err(|e| e.to_string())?;
        self.surfaces
            .insert(id.to_owned(), Surface::compile(snapshot)?);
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
