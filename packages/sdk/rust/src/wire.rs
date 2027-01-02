use crate::{JsonObject, Node};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const PROTOCOL_VERSION: &str = "v0.9";
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WireVersion {
    #[default]
    V0_9,
    V1,
}
impl WireVersion {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::V0_9 => PROTOCOL_VERSION,
            Self::V1 => "1.0",
        }
    }
}

pub(crate) struct SurfaceWire<'a>(pub &'a str, pub WireVersion);

impl SurfaceWire<'_> {
    pub fn create(&self, catalog: &str) -> Value {
        let catalog = if self.1 == WireVersion::V1 && catalog == crate::STANDARD_CATALOG {
            crate::v1::BASIC_V1
        } else {
            catalog
        };
        let mut create = json!({"surfaceId":self.0,"catalogId":catalog});
        if self.1 == WireVersion::V0_9 {
            create["sendDataModel"] = true.into();
        }
        json!({"version": self.1.as_str(),"createSurface":create})
    }
    pub fn components(&self, values: Vec<Value>) -> Value {
        json!({"version": self.1.as_str(),"updateComponents":{"surfaceId":self.0,"components":values}})
    }
    pub fn data(&self, path: &str, value: Option<Value>) -> crate::Result<Value> {
        let modern = self.1 == WireVersion::V1;
        if modern
            && (value.as_ref().is_some_and(Value::is_null)
                || (path == "/" && !value.as_ref().is_some_and(Value::is_object))
                || path.len() > 8192
                || path.split('/').count() > 125
                || (path != "/"
                    && path.split('/').skip(1).any(|s| {
                        matches!(s, "" | "__proto__" | "prototype" | "constructor")
                            || s.replace("~1", "/").replace("~0", "~").len() > 1024
                    })))
        {
            return Err(crate::Error::Declaration(
                "unrepresentable data patch".into(),
            ));
        }
        if modern {
            if let Some(v) = value.as_ref() {
                crate::snapshot::depth(
                    v,
                    3 + if path == "/" {
                        0
                    } else {
                        path.matches('/').count()
                    },
                )
                .map_err(|_| {
                    crate::Error::Declaration("unrepresentable data patch depth".into())
                })?;
            }
        }
        let mut update = json!({"surfaceId":self.0,"path":path});
        if modern || value.is_some() {
            update["value"] = value.unwrap_or(Value::Null);
        }
        Ok(json!({"version": self.1.as_str(),"updateDataModel":update}))
    }
    pub fn delete(&self) -> Value {
        json!({"version":self.1.as_str(),"deleteSurface":{"surfaceId":self.0}})
    }
}

type Components = (Vec<(String, JsonObject)>, BTreeMap<String, JsonObject>);

pub(crate) fn set_pointer(
    target: &mut JsonObject,
    pointer: &str,
    value: Value,
) -> crate::Result<()> {
    let invalid = || crate::Error::Declaration(format!("invalid slot path {pointer}"));
    let mut parts = pointer
        .strip_prefix('/')
        .filter(|p| !p.is_empty())
        .ok_or_else(invalid)?
        .split('/')
        .peekable();
    let mut root = Value::Object(std::mem::take(target));
    let mut current = &mut root;
    let index = |s: &str| {
        s == "0" || (!s.starts_with('0') && !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
    };
    while let Some(raw) = parts.next() {
        let key = raw.replace("~1", "/").replace("~0", "~");
        current = match current {
            Value::Array(items) if index(&key) => {
                let i = key
                    .parse::<usize>()
                    .ok()
                    .filter(|&i| i < 100_000)
                    .ok_or_else(invalid)?;
                if items.len() <= i {
                    items.resize(i + 1, Value::Null);
                }
                &mut items[i]
            }
            Value::Object(map) => map.entry(key).or_insert(Value::Null),
            _ => return Err(invalid()),
        };
        if let Some(next) = parts.peek()
            && current.is_null()
        {
            *current = if index(next) { json!([]) } else { json!({}) };
        }
    }
    *current = value;
    if let Value::Object(map) = root {
        *target = map;
    }
    Ok(())
}

pub(crate) fn flatten(root: &Node) -> crate::Result<Components> {
    fn visit(node: &Node, ordered: &mut Vec<(String, JsonObject)>) -> crate::Result<String> {
        let mut value = node.props.clone();
        value.insert("id".into(), node.key.clone().into());
        value.insert("component".into(), node.component.clone().into());
        for slot in &node.slots {
            slot.validate()?;
            let ids = slot
                .nodes
                .iter()
                .map(|child| visit(child, ordered))
                .collect::<crate::Result<Vec<_>>>()?;
            let slot_value = match slot.kind.as_str() {
                "single" => json!(ids[0]),
                "template" => json!({"componentId":ids[0],"path":slot.data_path}),
                _ => json!(ids),
            };
            set_pointer(&mut value, &slot.path, slot_value)?;
        }
        ordered.push((node.key.clone(), value));
        Ok(node.key.clone())
    }
    let mut ordered = Vec::new();
    visit(root, &mut ordered)?;
    let lookup = ordered.iter().cloned().collect();
    Ok((ordered, lookup))
}
