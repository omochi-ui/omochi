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
        if self.version == WireVersion::V1 {
            let catalog = Value::from(if declaration.catalog_id == crate::STANDARD_CATALOG {
                crate::v1::BASIC_V1
            } else {
                &declaration.catalog_id
            });
            for (_, node) in &component_values {
                if !crate::snapshot::valid_common(&Value::Object(node.clone()), &catalog) {
                    return Err(Error::Declaration("invalid component".into()));
                }
            }
        }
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
            if self.version == WireVersion::V1
                && !optional_equal(previous.data.get(""), declaration.data.get(""))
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
            let bindings = previous
                .components
                .values()
                .filter_map(|node| node.get("value")?.get("@path")?.as_str())
                .collect();
            let before = Value::Object(previous.data);
            for change in data_diff(
                &before,
                &Value::Object(declaration.data.clone()),
                "",
                &bindings,
                self.version == WireVersion::V1,
            ) {
                if self.version == WireVersion::V1 && !bindings.contains(change.path.as_str()) {
                    if let (Some(left), Some(right)) = (before.pointer(&change.path), &change.value)
                    {
                        if left.is_array()
                            && right.is_array()
                            && protects_draft(left, right, &change.path, &bindings)
                        {
                            return Err(Error::Declaration(
                                "array replacement would reset an input".into(),
                            ));
                        }
                    }
                }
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

// Compare an integer and float without rounding a large integer through f64.
fn json_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x.is_f64() != y.is_f64() => {
            let (f, n) = if x.is_f64() { (x, y) } else { (y, x) };
            let f = f.as_f64().unwrap();
            f.fract() == 0.0
                && f as i128
                    == n.as_i64()
                        .map(i128::from)
                        .unwrap_or_else(|| i128::from(n.as_u64().unwrap()))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_equal(v, w)))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, w)| json_equal(v, w))
        }
        _ => a == b,
    }
}

fn optional_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => json_equal(x, y),
        (None, None) => true,
        _ => false,
    }
}

fn protects_draft(a: &Value, b: &Value, path: &str, bindings: &BTreeSet<&str>) -> bool {
    if (path.starts_with("/inputs/") || bindings.contains(path) || bindings.contains("")
        // Relative bindings may start at any template row.
        || path.match_indices('/').any(|(i, _)| bindings.contains(&path[i+1..])))
        && json_equal(a, b)
    {
        return true;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => x.iter().any(|(k, v)| {
            y.get(k).is_some_and(|w| {
                protects_draft(
                    v,
                    w,
                    &format!("{path}/{}", k.replace('~', "~0").replace('/', "~1")),
                    bindings,
                )
            })
        }),
        (Value::Array(x), Value::Array(y)) => x
            .iter()
            .zip(y)
            .enumerate()
            .any(|(i, (v, w))| protects_draft(v, w, &format!("{path}/{i}"), bindings)),
        _ => false,
    }
}

fn data_diff(
    before: &Value,
    after: &Value,
    path: &str,
    bindings: &BTreeSet<&str>,
    modern: bool,
) -> Vec<Change> {
    if json_equal(before, after) {
        return vec![];
    }
    if let (Some(left), Some(right)) = (before.as_object(), after.as_object()) {
        if modern
            && !path.is_empty()
            // Preserve client edits on unchanged inputs. The wire codec
            // rejects null writes and empty keys on individual fields.
            && (!optional_equal(left.get(""),right.get(""))
                || right
                    .iter()
                    .any(|(key, value)| value.is_null() && left.get(key) != Some(value))) && !protects_draft(before,after,path,bindings)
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
                    (Some(a), Some(b)) => data_diff(a, b, &child_path, bindings, modern),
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
