use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub type JsonObject = Map<String, Value>;

pub(crate) fn validate_declaration_surface_id(id: &str) -> crate::Result<()> {
    if id.is_empty() {
        return Err(crate::Error::Declaration(
            "Surface ID must be a nonempty string".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    pub path: String,
    pub kind: String,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_path: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    /// Ui::button supplies an expression context independently of catalog sites.
    #[serde(skip)]
    pub button_context: bool,
    pub key: String,
    pub component: String,
    #[serde(default)]
    pub props: JsonObject,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<Slot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Declaration {
    pub ir_version: String,
    pub surface_id: String,
    pub catalog_id: String,
    pub root: Node,
    pub data: JsonObject,
    pub locals: BTreeMap<String, LocalDeclaration>,
    pub required_capabilities: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDeclaration {
    pub initial: Value,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_reset_key"
    )]
    pub reset_key: Option<Value>,
}

fn deserialize_reset_key<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

impl Slot {
    pub(crate) fn validate(&self) -> crate::Result<()> {
        match self.kind.as_str() {
            "list" => Ok(()),
            "single" if self.nodes.len() == 1 => Ok(()),
            "template"
                if self.nodes.len() == 1
                    && self.data_path.as_ref().is_some_and(|p| !p.is_empty()) =>
            {
                Ok(())
            }
            _ => Err(crate::Error::Declaration(format!(
                "invalid {} slot {}: expected exactly one child and a path for templates",
                self.kind, self.path
            ))),
        }
    }
}
