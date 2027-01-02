use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::{Declaration, Error, JsonObject, LocalDeclaration, Result};

use crate::snapshot::{
    BASIC_V1, order_template_components, template_updates_commute, validate_template_data_updates,
};
use crate::wire::{SurfaceWire, WireVersion, flatten};

#[derive(Clone)]
struct Snapshot {
    catalog_id: String,
    components: BTreeMap<String, JsonObject>,
    data: JsonObject,
    locals: BTreeMap<String, LocalDeclaration>,
    delivered_components: BTreeMap<String, Value>,
}

fn path_overlap<'a>(paths: impl Iterator<Item = &'a str>) -> impl Fn(&str) -> bool {
    let targets: BTreeSet<_> = paths
        .map(|path| crate::snapshot::merge_path(path, true))
        .collect();
    move |path| {
        let key = crate::snapshot::merge_path(path, true);
        (1..=key.len()).any(|i| targets.contains(&key[..i]))
            || targets
                .range(key.clone()..)
                .next()
                .is_some_and(|p| p.starts_with(&key))
    }
}

fn order_template_updates(
    messages: &mut Vec<Value>,
    delivered: &BTreeMap<String, Value>,
    previous: Option<&Snapshot>,
    reorder_data: bool,
) -> Result<()> {
    let previous_nodes: HashMap<_, _> = previous
        .into_iter()
        .flat_map(|surface| &surface.delivered_components)
        .map(|(id, node)| (id.as_str(), node))
        .collect();
    let nodes: HashMap<_, _> = delivered
        .iter()
        .map(|(id, node)| (id.as_str(), node))
        .collect();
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
    let component_index = messages
        .iter()
        .position(|message| message.get("updateComponents").is_some());
    let component = component_index.map(|at| &messages[at]);
    let start = messages
        .iter()
        .position(|message| message.get("updateDataModel").is_some())
        .unwrap_or(messages.len());
    let patch = |index: usize| &messages[index]["updateDataModel"];
    let has_templates = nodes
        .values()
        .chain(previous_nodes.values())
        .any(|node| node["children"].is_object());
    let component_message = |message: &Value, data: Option<&Value>| {
        let mut result = message.clone();
        order_template_components(
            &previous_nodes,
            data,
            result["updateComponents"]["components"]
                .as_array_mut()
                .unwrap(),
        )?;
        Ok::<_, Error>(result)
    };
    let default_order = (|| {
        let ordered = component
            .map(|message| component_message(message, data.as_ref()))
            .transpose()?;
        if has_templates {
            let updates: Vec<_> = (start..messages.len()).map(patch).collect();
            validate_template_data_updates(&nodes, &mut data.clone(), &updates)?;
        }
        Ok::<_, Error>(ordered)
    })();
    let result = match default_order {
        Ok(ordered) => {
            if let (Some(at), Some(ordered)) = (component_index, ordered) {
                messages[at] = ordered;
            }
            return Ok(());
        }
        Err(first) => first,
    };

    // An invalid write waits for a commuting data patch or a graph change.
    let declaration_error = || Error::Declaration(result.to_string());
    // Replay prefixes instead of keeping a model per branch. Cap retries
    // to avoid factorial work on an unsatisfiable batch.
    // Row-relative reads are covered by the enclosing collection.
    let mut paths = Vec::new();
    for graph in [&nodes, &previous_nodes] {
        let mut ordinary = BTreeSet::new();
        let mut pending = vec!["root"];
        while let Some(id) = pending.pop() {
            if ordinary.insert(id)
                && let Some(node) = graph.get(id).and_then(|n| n.as_object())
            {
                pending.extend(crate::snapshot::ordinary_children(node));
            }
        }
        for (id, node) in graph {
            if let Some(path) = node["children"]["path"].as_str()
                && (ordinary.contains(id) || path.starts_with('/'))
            {
                paths.push(path);
            }
        }
    }
    let affects_template = path_overlap(paths.into_iter());
    let initial = data;
    let mut choices: Vec<usize> = Vec::new();
    let total = messages.len() - start + usize::from(component.is_some());
    for _ in 0..32 {
        let mut data = initial.clone();
        let prefix = std::mem::take(&mut choices);
        let mut update = component;
        let mut pending: Vec<_> = (start..messages.len()).collect();
        let mut ordered = Vec::new();
        let mut active = &previous_nodes;
        let mut retry = 0;
        while !pending.is_empty() || update.is_some() {
            let accepted = pending.iter().enumerate().position(|(at, index)| {
                if at < prefix.get(ordered.len()).copied().unwrap_or_default() {
                    return false;
                }
                let next = patch(*index);
                if at != 0
                    && (!reorder_data
                        || !pending[..at].iter().all(|earlier| {
                            template_updates_commute(
                                data.as_ref(),
                                patch(*earlier)["path"].as_str().unwrap(),
                                next["path"].as_str().unwrap(),
                            )
                        }))
                {
                    return false;
                }
                let Ok(changed) = validate_template_data_updates(active, &mut data, &[next]) else {
                    return false;
                };
                // Scalar replacements cannot unblock a branch.
                let path = next["path"].as_str().unwrap();
                if changed && (at + 1 < pending.len() || update.is_some()) && affects_template(path)
                {
                    retry = ordered.len() + 1;
                }
                true
            });
            if let Some(at) = accepted {
                choices.push(at);
                ordered.push(messages[pending.remove(at)].clone());
            } else if let Some(message) = update {
                let Ok(batch) = component_message(message, data.as_ref()) else {
                    break;
                };
                choices.push(pending.len());
                ordered.push(batch);
                update = None;
                active = &nodes;
            } else {
                break;
            }
        }
        if ordered.len() == total {
            messages.splice(component_index.unwrap_or(start).., ordered);
            return Ok(());
        }
        choices.truncate(retry);
        let Some(last) = choices.last_mut() else {
            break;
        };
        *last += 1;
    }
    Err(declaration_error())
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

        let (component_values, components) = flatten(&declaration.root)?;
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
        let mut delivered = previous
            .map(|snapshot| snapshot.delivered_components.clone())
            .unwrap_or_default();
        delivered.extend(
            components
                .iter()
                .map(|(key, node)| (key.clone(), Value::Object(node.clone()))),
        );
        if self.version == WireVersion::V1
            && matches!(
                declaration.catalog_id.as_str(),
                crate::STANDARD_CATALOG | BASIC_V1
            )
        {
            order_template_updates(&mut messages, &delivered, previous, true)?;
        }
        self.surfaces.insert(
            surface_id,
            Snapshot {
                catalog_id: declaration.catalog_id,
                components,
                data: declaration.data,
                locals,
                delivered_components: delivered,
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
