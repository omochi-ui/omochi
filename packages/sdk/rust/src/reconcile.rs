use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::{Declaration, Error, JsonObject, LocalDeclaration, Result};

use crate::snapshot::{BASIC_V1, validate_template_data_updates, validate_template_paths};
use crate::wire::{SurfaceWire, WireVersion, flatten};

#[derive(Clone)]
struct Snapshot {
    catalog_id: String,
    components: BTreeMap<String, JsonObject>,
    data: JsonObject,
    locals: BTreeMap<String, LocalDeclaration>,
}

fn order_template_updates(
    messages: &mut Vec<Value>,
    components: &BTreeMap<String, JsonObject>,
    previous: Option<&Snapshot>,
) -> Result<()> {
    let has_template = |nodes: &BTreeMap<String, JsonObject>| {
        nodes
            .values()
            .any(|node| node.get("children").is_some_and(Value::is_object))
    };
    if !has_template(components)
        && !previous.is_some_and(|surface| has_template(&surface.components))
    {
        return Ok(());
    }

    let values: Vec<_> = components
        .iter()
        .map(|(id, node)| (id.as_str(), Value::Object(node.clone())))
        .collect();
    let nodes = values.iter().map(|(id, node)| (*id, node)).collect();
    let data = previous.map(|surface| {
        let mut data = surface.data.clone();
        data.insert(
            "$local".into(),
            Value::Object(
                surface
                    .locals
                    .iter()
                    .map(|(key, local)| (key.clone(), local.initial.clone()))
                    .collect(),
            ),
        );
        Value::Object(data)
    });
    let updates: Vec<_> = messages
        .iter()
        .filter_map(|message| message.get("updateDataModel"))
        .collect();
    let component_index = messages
        .iter()
        .position(|message| message.get("updateComponents").is_some());

    let mut default_data = data.clone();
    let default_order = validate_template_paths(&nodes, data.as_ref())
        .and_then(|()| validate_template_data_updates(&nodes, &mut default_data, &updates));
    if let Err(first) = default_order {
        let declaration_error = || Error::Declaration(first.to_string());
        let (Some(previous), Some(index)) = (previous, component_index) else {
            return Err(declaration_error());
        };
        let previous_values: Vec<_> = previous
            .components
            .iter()
            .map(|(id, node)| (id.as_str(), Value::Object(node.clone())))
            .collect();
        let previous_nodes = previous_values
            .iter()
            .map(|(id, node)| (*id, node))
            .collect();
        // Any earlier switch must also work at the latest old-valid prefix.
        let mut candidate = data;
        let mut boundary = 0;
        while boundary < updates.len()
            && validate_template_data_updates(
                &previous_nodes,
                &mut candidate,
                &updates[boundary..=boundary],
            )
            .is_ok()
        {
            boundary += 1;
        }
        validate_template_paths(&nodes, candidate.as_ref()).map_err(|_| declaration_error())?;
        validate_template_data_updates(&nodes, &mut candidate, &updates[boundary..])
            .map_err(|_| declaration_error())?;
        let update = messages.remove(index);
        messages.insert(index + boundary, update);
    }
    Ok(())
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

    /// Render plain IR. Use [`Self::render_with_sites`] for generated catalogs.
    pub fn render(&mut self, declaration: Declaration) -> Result<Vec<Value>> {
        self.render_with_sites(declaration, &BTreeMap::new())
    }

    /// Render the declaration and catalog conversions from [`crate::Ui::build_with_sites`].
    pub fn render_with_sites(
        &mut self,
        mut declaration: Declaration,
        sites: &crate::CatalogSites,
    ) -> Result<Vec<Value>> {
        crate::ir::validate_declaration_surface_id(&declaration.surface_id)?;
        let surface_id = declaration.surface_id.clone();
        let wire = SurfaceWire(&surface_id, self.version);
        let mut scopes = BTreeMap::new();
        if self.version == WireVersion::V1 {
            if declaration.root.key != "root" {
                return Err(Error::Declaration("expected root component".into()));
            }
            scopes = crate::v1::encode_tree(&mut declaration.root, &declaration.catalog_id, sites)?;
            if scopes.values().any(|scope| scope.needs_merge) {
                declaration
                    .required_capabilities
                    .insert(crate::MERGE_OBJECTS_CAPABILITY.into());
            }
        }
        let missing: Vec<_> = declaration
            .required_capabilities
            .difference(&self.capabilities)
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(Error::Capability(missing.join(", ")));
        }

        let (component_values, components) = flatten(&declaration.root);
        if self.version == WireVersion::V1 {
            let catalog = Value::from(if declaration.catalog_id == crate::STANDARD_CATALOG {
                crate::v1::BASIC_V1
            } else {
                &declaration.catalog_id
            });
            for local in declaration.locals.values() {
                crate::snapshot::depth(&local.initial, 5)
                    .map_err(|e| Error::Declaration(e.to_string()))?;
            }
            for (_, node) in &component_values {
                let node = Value::Object(node.clone());
                crate::snapshot::depth(&node, 4).map_err(|e| Error::Declaration(e.to_string()))?;
                if !crate::snapshot::valid_common(&node, &catalog) {
                    return Err(Error::Declaration("invalid component".into()));
                }
            }
            if catalog == crate::v1::BASIC_V1 {
                crate::snapshot::validate_basic_tree(components.values(), |id| {
                    &scopes[id].hinted_checks
                })
                .map_err(|reason| Error::Declaration(reason.into()))?;
            }
        }
        let mut locals = declaration.locals.clone();
        let mut previous = self.surfaces.get(&surface_id);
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
                &Value::Object(previous.data.clone()),
                &Value::Object(declaration.data.clone()),
                "",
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
                if let (Some(before), Some(after)) = (before, after) {
                    if before.reset_key == after.reset_key {
                        locals.insert(key, before.clone());
                        continue;
                    }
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
        if self.version == WireVersion::V1
            && matches!(
                declaration.catalog_id.as_str(),
                crate::STANDARD_CATALOG | BASIC_V1
            )
        {
            order_template_updates(&mut messages, &components, previous)?;
        }
        self.surfaces.insert(
            surface_id,
            Snapshot {
                catalog_id: declaration.catalog_id,
                components,
                data: declaration.data,
                locals,
            },
        );
        Ok(messages)
    }

    pub(crate) fn matches_action(
        &self,
        surface_id: &str,
        source: &str,
        name: &str,
    ) -> Option<bool> {
        let surface = self.surfaces.get(surface_id)?;
        Some(surface.components.get(source).is_some_and(|node| {
            !matches!(
                surface.catalog_id.as_str(),
                crate::STANDARD_CATALOG | crate::v1::BASIC_V1
            ) || (node["component"] == "Button" && node["action"]["event"]["name"] == name)
        }))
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

fn data_diff(before: &Value, after: &Value, path: &str) -> Vec<Change> {
    if before == after {
        return vec![];
    }
    if let (Some(left), Some(right)) = (before.as_object(), after.as_object()) {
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
                    (Some(a), Some(b)) => data_diff(a, b, &child_path),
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
