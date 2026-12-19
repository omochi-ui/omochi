use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::{Declaration, Error, JsonObject, LocalDeclaration, Result};

use crate::wire::{SurfaceWire, WireVersion, flatten};

#[derive(Clone)]
struct Snapshot {
    catalog_id: String,
    components: BTreeMap<String, JsonObject>,
    data: JsonObject,
    locals: BTreeMap<String, LocalDeclaration>,
}

#[derive(Default)]
pub struct Reconciler {
    version: WireVersion,
    capabilities: BTreeSet<String>,
    surfaces: HashMap<String, Snapshot>,
}

impl Reconciler {
    pub(crate) fn fresh(&self) -> Self {
        Self::with_version(self.capabilities.iter().cloned(), self.version)
    }

    pub fn new(capabilities: impl IntoIterator<Item = String>) -> Self {
        Self::with_version(capabilities, WireVersion::V0_9)
    }
    pub fn with_version(
        capabilities: impl IntoIterator<Item = String>,
        version: WireVersion,
    ) -> Self {
        Self {
            version,
            capabilities: capabilities.into_iter().collect(),
            surfaces: HashMap::new(),
        }
    }

    pub fn render(&mut self, declaration: Declaration) -> Result<Vec<Value>> {
        self.render_with_sites(declaration, &BTreeMap::new())
    }

    pub(crate) fn render_with_sites(
        &mut self,
        mut declaration: Declaration,
        sites: &crate::v1::CatalogSites,
    ) -> Result<Vec<Value>> {
        crate::ir::validate_declaration_surface_id(&declaration.surface_id)?;
        let missing: Vec<_> = declaration
            .required_capabilities
            .difference(&self.capabilities)
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(Error::Capability(missing.join(", ")));
        }
        let surface_id = declaration.surface_id.clone();
        let wire = SurfaceWire(&surface_id, self.version);
        if self.version == WireVersion::V1 {
            if declaration.root.key != "root" {
                return Err(Error::Declaration("expected root component".into()));
            }
            crate::v1::encode_tree(&mut declaration.root, &declaration.catalog_id, sites)?;
        }
        let (component_values, components) = flatten(&declaration.root);
        let mut previous = self.surfaces.get(&surface_id).cloned();
        let mut messages = vec![];
        if previous
            .as_ref()
            .is_some_and(|value| value.catalog_id != declaration.catalog_id)
        {
            messages.push(wire.delete());
            previous = None;
        }
        if let Some(previous) = previous {
            if self.version == WireVersion::V1 && previous.data.get("") != declaration.data.get("")
            {
                return Err(Error::Declaration("cannot patch the empty root key".into()));
            }
            let changed: Vec<_> = component_values
                .iter()
                .filter(|(key, value)| previous.components.get(key) != Some(value))
                .map(|(_, value)| Value::Object(value.clone()))
                .collect();
            if !changed.is_empty() {
                messages.push(wire.components(changed));
            }
            for change in data_diff(
                &Value::Object(previous.data),
                &Value::Object(declaration.data.clone()),
                "",
                self.version == WireVersion::V1,
            ) {
                messages.push(wire.data(&change.path, change.value)?);
            }
            let local_keys: BTreeSet<_> = previous
                .locals
                .keys()
                .chain(declaration.locals.keys())
                .cloned()
                .collect();
            for key in local_keys {
                let before = previous.locals.get(&key);
                let after = declaration.locals.get(&key);
                if after.is_some()
                    && before.is_some()
                    && before.unwrap().reset_key == after.unwrap().reset_key
                {
                    continue;
                }
                let path = format!("/$local/{}", key.replace('~', "~0").replace('/', "~1"));
                messages.push(wire.data(&path, after.map(|local| local.initial.clone()))?);
            }
        } else {
            let values: Vec<_> = component_values
                .iter()
                .map(|(_, value)| Value::Object(value.clone()))
                .collect();
            let mut initial_data = declaration.data.clone();
            initial_data.insert(
                "$local".into(),
                Value::Object(
                    declaration
                        .locals
                        .iter()
                        .map(|(key, local)| (key.clone(), local.initial.clone()))
                        .collect(),
                ),
            );
            messages.extend([
                wire.create(&declaration.catalog_id),
                wire.components(values),
                wire.data("/", Some(Value::Object(initial_data)))?,
            ]);
        }
        self.surfaces.insert(
            surface_id,
            Snapshot {
                catalog_id: declaration.catalog_id,
                components,
                data: declaration.data,
                locals: declaration.locals,
            },
        );
        Ok(messages)
    }

    pub(crate) fn has_component(&self, surface_id: &str, source: &str) -> Option<bool> {
        self.surfaces
            .get(surface_id)
            .map(|s| s.components.contains_key(source))
    }

    pub fn close(&mut self, surface_id: &str) -> Vec<Value> {
        self.surfaces
            .remove(surface_id)
            .map(|_| vec![SurfaceWire(surface_id, self.version).delete()])
            .unwrap_or_default()
    }

    pub fn sync_data(&mut self, surface_id: &str, data: JsonObject) {
        if let Some(surface) = self.surfaces.get_mut(surface_id) {
            surface.data = data;
        }
    }
}

struct Change {
    path: String,
    value: Option<Value>,
}

fn data_diff(before: &Value, after: &Value, path: &str, modern: bool) -> Vec<Change> {
    if before == after {
        return vec![];
    }
    if let (Some(left), Some(right)) = (before.as_object(), after.as_object()) {
        if modern
            && !path.is_empty()
            // Preserve client edits on unchanged inputs. The wire codec
            // rejects null writes and empty keys on individual fields.
            && (path != "/inputs" || !left.iter().any(|(key, value)| right.get(key) == Some(value)))
            && (left.get("") != right.get("")
                || right
                    .iter()
                    .any(|(key, value)| value.is_null() && left.get(key) != Some(value)))
        {
            return vec![Change {
                path: path.into(),
                value: Some(after.clone()),
            }];
        }
        let keys: BTreeSet<_> = left.keys().chain(right.keys()).cloned().collect();
        return keys
            .into_iter()
            .flat_map(|key| {
                let child_path = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
                match (left.get(&key), right.get(&key)) {
                    (_, None) => vec![Change {
                        path: child_path,
                        value: None,
                    }],
                    (None, Some(value)) => vec![Change {
                        path: child_path,
                        value: Some(value.clone()),
                    }],
                    (Some(a), Some(b)) => data_diff(a, b, &child_path, modern),
                }
            })
            .collect();
    }
    vec![Change {
        path: if path.is_empty() {
            "/".into()
        } else {
            path.into()
        },
        value: Some(after.clone()),
    }]
}
