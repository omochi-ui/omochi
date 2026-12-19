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
