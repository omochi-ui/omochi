//! Transport-independent, embeddable v0.9 Basic Catalog panel.
use chrono::{SecondsFormat, Utc};
use omochi_ui::{A2uiSnapshot, data_path};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

const BASIC: &str = "https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json";

#[derive(Deserialize)]
#[serde(tag = "component")]
enum Component {
    Column { children: Vec<String> },
    Text { text: TextValue },
    Button { child: String, action: EventAction },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TextValue {
    Literal(String),
    Reference { path: String },
}

#[derive(Deserialize)]
struct EventAction {
    event: Event,
}

#[derive(Deserialize)]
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
}

#[derive(Default)]
pub struct Panel {
    surfaces: BTreeMap<String, Surface>,
}

fn lookup<'a>(model: &'a Value, path: &str) -> Result<&'a Value, String> {
    if path.is_empty() || path == "/" {
        return Ok(model);
    }
    if !path.starts_with('/') {
        return Err(format!("expected absolute data reference: {path}"));
    }
    Ok(model.pointer(path).unwrap_or(&Value::Null))
}

fn resolve(expr: &Value, model: &Value) -> Result<Value, String> {
    match expr {
        Value::Object(object) if object.contains_key("call") => {
            Err("function expressions are outside the native panel subset".into())
        }
        Value::Object(object) if object.contains_key("path") => {
            let path = object["path"]
                .as_str()
                .ok_or("expected string data reference")?;
            Ok(lookup(model, path)?.clone())
        }
        Value::Object(object) => Ok(Value::Object(
            object
                .iter()
                .map(|(k, v)| Ok((k.clone(), resolve(v, model)?)))
                .collect::<Result<_, String>>()?,
        )),
        Value::Array(array) => array.iter().map(|v| resolve(v, model)).collect(),
        value => Ok(value.clone()),
    }
}

impl TextValue {
    fn display(&self, model: &Value) -> Result<String, String> {
        match self {
            Self::Literal(s) => Ok(s.clone()),
            Self::Reference { path } => match lookup(model, path)? {
                Value::String(s) => Ok(s.clone()),
                Value::Null => Ok(String::new()), // model may arrive after components
                _ => Err(format!("expected string at {path}")),
            },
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
        let mut model = Value::Null;
        for msg in surface.snapshot.messages() {
            if let Some(value) = msg.pointer("/updateDataModel/value") {
                model = value.clone();
            }
            if let Some(batch) = msg
                .pointer("/updateComponents/components")
                .and_then(Value::as_array)
            {
                for value in batch {
                    let id = value["id"].as_str().ok_or("missing component id")?;
                    let component: Component = serde_json::from_value(value.clone())
                        .map_err(|e| format!("component {id}: {e}"))?;
                    components.insert(id.to_owned(), component);
                }
            }
        }
        if !components.contains_key("root") {
            return Ok(surface);
        }
        let mut pending = vec!["root"];
        let mut seen = HashSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                return Err(format!("repeated component in tree: {id}"));
            }
            match components
                .get(id)
                .ok_or_else(|| format!("unknown component: {id}"))?
            {
                Component::Column { children } => {
                    pending.extend(children.iter().rev().map(String::as_str))
                }
                Component::Text { text } => surface.items.push(Item::Text {
                    text: text.display(&model)?,
                }),
                Component::Button { child, action } => {
                    let Some(Component::Text { text }) = components.get(child) else {
                        return Err(format!("button {id} needs a Text child"));
                    };
                    let event = &action.event;
                    let context: Map<String, Value> = event
                        .context
                        .iter()
                        .map(|(key, expr)| Ok((key.clone(), resolve(expr, &model)?)))
                        .collect::<Result<_, String>>()?;
                    surface
                        .events
                        .insert(id.to_owned(), (event.name.clone(), Value::Object(context)));
                    surface.items.push(Item::Button {
                        id: id.to_owned(),
                        label: text.display(&model)?,
                    });
                }
            }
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
        let kinds = [
            "createSurface",
            "updateComponents",
            "updateDataModel",
            "deleteSurface",
        ];
        let mut present = kinds.into_iter().filter(|kind| message.get(kind).is_some());
        let kind = present.next().ok_or("missing server message")?;
        if present.next().is_some() {
            return Err("ambiguous server message".into());
        }
        let body = &message[kind];
        let id = body["surfaceId"]
            .as_str()
            .ok_or("expected string surfaceId")?;
        if kind == "deleteSurface" {
            self.surfaces.remove(id);
            return Ok(());
        }
        if kind == "createSurface" && body["catalogId"] != BASIC {
            return Err("expected v0.9 Basic Catalog".into());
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

    pub fn action(&self, surface: &str, id: &str) -> Option<Value> {
        let (name, context) = self.surfaces.get(surface)?.events.get(id)?;
        Some(
            json!({"version":"v0.9","action":{"name":name,"surfaceId":surface,"sourceComponentId":id,
            "timestamp":Utc::now().to_rfc3339_opts(SecondsFormat::Millis,true),"context":context}}),
        )
    }
}
