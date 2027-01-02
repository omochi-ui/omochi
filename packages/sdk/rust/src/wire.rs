use crate::{JsonObject, Node};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const PROTOCOL_VERSION: &str = "v0.9";
pub(crate) struct SurfaceWire<'a>(pub &'a str);

impl SurfaceWire<'_> {
    pub fn create(&self, catalog: &str) -> Value {
        json!({"version": PROTOCOL_VERSION,"createSurface":{"surfaceId":self.0,"catalogId":catalog,"sendDataModel":true}})
    }
    pub fn components(&self, values: Vec<Value>) -> Value {
        json!({"version": PROTOCOL_VERSION,"updateComponents":{"surfaceId":self.0,"components":values}})
    }
    pub fn data(&self, path: &str, value: Option<Value>) -> Value {
        let mut update = json!({"surfaceId":self.0,"path":path});
        if let Some(value) = value {
            update["value"] = value;
        }
        json!({"version": PROTOCOL_VERSION,"updateDataModel":update})
    }
    pub fn delete(&self) -> Value {
        json!({"version":PROTOCOL_VERSION,"deleteSurface":{"surfaceId":self.0}})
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
