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

pub(crate) fn flatten(root: &Node) -> (Vec<(String, JsonObject)>, BTreeMap<String, JsonObject>) {
    fn visit(node: &Node, ordered: &mut Vec<(String, JsonObject)>) -> String {
        let mut value = node.props.clone();
        value.insert("id".into(), node.key.clone().into());
        value.insert("component".into(), node.component.clone().into());
        for slot in &node.slots {
            let ids: Vec<_> = slot
                .nodes
                .iter()
                .map(|child| visit(child, ordered))
                .collect();
            let slot_value = match slot.kind.as_str() {
                "single" if ids.len() == 1 => Value::String(ids[0].clone()),
                "template" if ids.len() == 1 && slot.data_path.is_some() => {
                    json!({ "componentId": ids[0], "path": slot.data_path.as_ref().unwrap() })
                }
                "list" => json!(ids),
                _ => panic!("invalid slot {}", slot.path),
            };
            set_pointer(&mut value, &slot.path, slot_value);
        }
        ordered.push((node.key.clone(), value));
        node.key.clone()
    }

    fn set_pointer(target: &mut JsonObject, pointer: &str, value: Value) {
        let parts: Vec<_> = pointer
            .split('/')
            .skip(1)
            .map(|part| part.replace("~1", "/").replace("~0", "~"))
            .collect();
        assert!(
            !parts.is_empty(),
            "slot path must be a non-root JSON Pointer"
        );
        fn assign(current: &mut Value, parts: &[String], value: Value) {
            let part = &parts[0];
            if parts.len() == 1 {
                match current {
                    Value::Array(array) => {
                        let position: usize =
                            part.parse().expect("array slot path must use an index");
                        if array.len() <= position {
                            array.resize(position + 1, Value::Null);
                        }
                        array[position] = value;
                    }
                    Value::Object(object) => {
                        object.insert(part.clone(), value);
                    }
                    _ => unreachable!(),
                }
                return;
            }
            let array_next = parts[1].parse::<usize>().is_ok();
            let next = match current {
                Value::Array(array) => {
                    let position: usize = part.parse().expect("array slot path must use an index");
                    if array.len() <= position {
                        array.resize(position + 1, Value::Null);
                    }
                    if array[position].is_null() {
                        array[position] = if array_next { json!([]) } else { json!({}) };
                    }
                    &mut array[position]
                }
                Value::Object(object) => object
                    .entry(part)
                    .or_insert_with(|| if array_next { json!([]) } else { json!({}) }),
                _ => unreachable!(),
            };
            assign(next, &parts[1..], value);
        }
        let mut current = Value::Object(std::mem::take(target));
        assign(&mut current, &parts, value);
        *target = current.as_object().unwrap().clone();
    }
    let mut ordered = Vec::new();
    visit(root, &mut ordered);
    let lookup = ordered.iter().cloned().collect();
    (ordered, lookup)
}
