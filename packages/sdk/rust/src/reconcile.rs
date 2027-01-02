mod row_order;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::{Declaration, Error, JsonObject, LocalDeclaration, Result};

use crate::data_path::{json_equal, optional_equal, replaced_row_value};
use crate::snapshot::{
    BASIC_V1, order_template_components, template_updates_commute, validate_template_data_updates,
};
use crate::wire::{SurfaceWire, WireVersion, flatten};

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
struct Owner {
    template: String,
    base: String,
    row: String,
    relative: bool,
    relative_field: bool,
}

const HISTORY_LIMIT: usize = 100_000;

type Chain = Vec<Owner>;
// Map depths stay valid when an endpoint is projected to another sparse row.
#[derive(Clone, Default, Eq, PartialEq, Ord, PartialOrd)]
struct MapDepths {
    target: Vec<usize>,
    owners: Vec<Vec<usize>>,
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
struct Occurrence {
    chain: Chain,
    maps: MapDepths,
}

impl Occurrence {
    fn sites<'a>(&'a self, binding: &'a str) -> impl Iterator<Item = (&'a str, &'a Vec<usize>)> {
        std::iter::once((binding, &self.maps.target)).chain(
            self.chain
                .iter()
                .map(|owner| owner.row.as_str())
                .zip(&self.maps.owners),
        )
    }

    fn replaced(
        &self,
        binding: &str,
        changed: &BTreeSet<String>,
        before: &Value,
        after: &Value,
        collections: &BTreeSet<String>,
    ) -> bool {
        self.sites(binding).enumerate().any(|(i, (path, depths))| {
            prefixes(path).enumerate().any(|(depth, key)| {
                if i == 0 && key == path || depths.contains(&depth) {
                    return false;
                }
                if named_row_fill(before, after, key, collections.contains(parent_path(key)))
                    && after.pointer(key).and_then(row_id).is_some()
                {
                    return !depth
                        .checked_sub(1)
                        .is_some_and(|parent| depths.contains(&parent));
                }
                changed.contains(key)
            })
        })
    }
}

type MapBinding = (String, String, String);
impl Owner {
    fn collection(&self) -> &str {
        self.row.rsplit_once('/').unwrap().0
    }
}
// Distinct screens can mount different owners at different endpoints.
type SparseRanges = BTreeMap<String, BTreeMap<String, BTreeSet<usize>>>;

// The SDK knows which declarations may still read a draft, not its value.
#[derive(Clone, Default)]
struct InputHistory {
    overflow: bool,
    paths: BTreeSet<String>,
    rows: BTreeSet<String>,
    // A sparse write to n mounts [length, n) with the same relative fields.
    ranges: SparseRanges,
    // Absolute bindings can outlive the template rows that supplied them.
    owners: BTreeMap<String, BTreeSet<Occurrence>>,
    // Direct keys, including "id", name independent inputs or template rows.
    collections: BTreeSet<String>,
    // Map siblings can affect an edited row even without editors of their own.
    map_bindings: BTreeSet<Vec<MapBinding>>,
}

impl InputHistory {
    // Parent replacement can preserve rows. A row absent on both sides
    // may exist only in the client's projection.
    fn retain_templates(
        &mut self,
        before: &Value,
        after: &Value,
        before_patch: bool,
    ) -> BTreeSet<String> {
        let mut removed = BTreeSet::new();
        let mapped_paths = |bindings: &BTreeSet<Vec<MapBinding>>| {
            let mut collections = registration_paths(bindings);
            collections.extend(["/inputs".to_owned(), "/$local".to_owned()]);
            collections
        };
        let before_maps = mapped_paths(&self.map_bindings);
        self.map_bindings.retain(|chain| {
            chain.iter().all(|(_, base, _)| {
                if base.is_empty() {
                    return true;
                }
                let (prior, next) = (before.pointer(base), after.pointer(base));
                if prior.is_some()
                    && (next.is_none() || replaced_row_value(prior, next))
                    && !named_row_fill(before, after, base, before_maps.contains(parent_path(base)))
                {
                    removed.extend(prefixes(base).map(str::to_owned));
                    return false;
                }
                for key in prefixes(base) {
                    let (old, new) = (before.pointer(key), after.pointer(key));
                    if old.is_some_and(|value| value.is_array() != new.is_some_and(Value::is_array))
                    {
                        removed.extend(prefixes(key).map(str::to_owned));
                        return false;
                    }
                    if !same_identity(&before_maps, key, old, new)
                        && !named_row_fill(
                            before,
                            after,
                            key,
                            before_maps.contains(parent_path(key)),
                        )
                    {
                        removed.extend(prefixes(&format!("{key}/id")).map(str::to_owned));
                        return false;
                    }
                }
                true
            })
        });
        // Pruned registrations no longer make identified rows anonymous.
        let collections = if before_patch {
            before_maps
        } else {
            mapped_paths(&self.map_bindings)
        };
        let mut parents: BTreeSet<_> = collections.iter().map(String::as_str).collect();
        for chain in &self.map_bindings {
            for (_, base, _) in chain {
                if let Some((parent, _)) = base.rsplit_once('/') {
                    parents.extend(prefixes(parent));
                }
            }
        }
        let ambiguous: BTreeSet<_> = parents
            .into_iter()
            .flat_map(|parent| {
                crate::data_path::ambiguous_rows(
                    parent,
                    before.pointer(parent),
                    after.pointer(parent),
                    |path| collections.contains(path),
                )
            })
            .collect();
        self.map_bindings.retain(|chain| {
            chain.iter().all(|(_, base, _)| {
                let Some(path) = prefixes(base).find(|path| ambiguous.contains(*path)) else {
                    return true;
                };
                removed.extend(prefixes(path).map(str::to_owned));
                false
            })
        });
        removed
    }

    fn index_maps(&mut self) {
        self.collections = BTreeSet::from(["/inputs".into(), "/$local".into()]);
        for (binding, occurrences) in &self.owners {
            for site in occurrences {
                for (path, depths) in site.sites(binding) {
                    self.collections.extend(
                        prefixes(path)
                            .enumerate()
                            .filter(|(depth, _)| depths.contains(depth))
                            .map(|(_, key)| key.to_owned()),
                    );
                }
            }
        }
    }

    // An id key can identify a record for another occurrence.
    fn changed_maps(&self, before: &Value, after: &Value) -> BTreeSet<String> {
        self.collections
            .iter()
            .filter(|path| {
                !optional_equal(
                    before.pointer(path).and_then(row_id),
                    after.pointer(path).and_then(row_id),
                )
            })
            .cloned()
            .collect()
    }

    fn retire_writes(&mut self, writes: &BTreeSet<String>) {
        self.paths.retain(|p| !submits_path(writes, p));
        self.rows.retain(|p| !submits_path(writes, p));
        self.ranges.retain(|p, _| !submits_path(writes, p));
        self.prune_owners(|_, site, _| {
            site.chain
                .iter()
                .any(|owner| submits_path(writes, &owner.row))
        });
    }

    // A path can still be written by another row or a standalone editor.
    fn prune_owners(&mut self, expired: impl Fn(&str, &Occurrence, &BTreeSet<String>) -> bool) {
        self.owners.retain(|path, chains| {
            chains.retain(|site| !expired(path, site, &self.collections));
            if chains.is_empty() {
                self.paths.remove(path);
            }
            self.paths.contains(path)
        });
        // A standalone binding to the same endpoint cannot mount the gap rows.
        self.ranges.retain(|collection, fields| {
            fields.retain(|suffix, ends| {
                ends.retain(|index| {
                    let row = format!("{collection}/{index}");
                    self.owners
                        .get(&format!("{row}{suffix}"))
                        .into_iter()
                        .flatten()
                        .flat_map(|site| &site.chain)
                        .any(|owner| owner.row == row)
                });
                !ends.is_empty()
            });
            !fields.is_empty()
        });
    }
}

#[derive(Default)]
struct InputProtection {
    parents: BTreeSet<String>,
    inputs: InputHistory,
    collections: BTreeSet<String>,
    removed: BTreeSet<String>,
    retiring: BTreeSet<String>,
    prerequisites: Option<BTreeSet<String>>,
    registered: BTreeSet<Vec<MapBinding>>,
    live_maps: BTreeSet<String>,
}

#[derive(Clone)]
struct Snapshot {
    catalog_id: String,
    components: BTreeMap<String, JsonObject>,
    scopes: BTreeMap<String, crate::v1::IndexScope>,
    inputs: InputHistory,
    data: Value,
    locals: BTreeMap<String, LocalDeclaration>,
    delivered_components: BTreeMap<String, Value>,
}

fn path_overlap<'a>(paths: impl Iterator<Item = &'a str>) -> impl Fn(&str) -> bool {
    let targets: BTreeSet<_> = paths
        .map(|path| crate::snapshot::merge_path(path, true))
        .collect();
    move |path| {
        let key = crate::snapshot::merge_path(path, true);
        (0..=key.len()).any(|i| targets.contains(&key[..i]))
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
    inputs: &InputHistory,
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
        data["$local"] = Value::Object(
            surface
                .locals
                .iter()
                .map(|(key, local)| (key.clone(), local.initial.clone()))
                .collect(),
        );
        data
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

    // Keep writes to input and row roots in their replayed order.
    let mut protected = BTreeSet::new();
    for history in previous.map(|p| &p.inputs).into_iter().chain([inputs]) {
        if history.overflow {
            protected.insert("");
        }
        for (binding, occurrences) in &history.owners {
            protected.insert(binding.as_str());
            for occurrence in occurrences {
                for owner in &occurrence.chain {
                    protected.insert(owner.row.as_str());
                }
            }
        }
    }
    let overlaps = path_overlap(protected.into_iter());
    let independent = |path: &str| path != "/" && !overlaps(path);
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
                    && (!independent(next["path"].as_str().unwrap())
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
        let mut scopes = if self.version == WireVersion::V1 {
            if declaration.root.key != "root" {
                return Err(Error::Declaration("expected root component".into()));
            }
            crate::v1::encode_tree(&mut declaration.root, &declaration.catalog_id, sites)?
        } else {
            BTreeMap::new()
        };
        if scopes.values().any(|scope| scope.needs_merge) {
            declaration
                .required_capabilities
                .insert(crate::MERGE_OBJECTS_CAPABILITY.into());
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
                for scope in scopes.values_mut() {
                    scope.hinted_checks = Vec::new();
                }
            }
        }
        let after = Value::Object(declaration.data.clone());
        let mut previous = self.surfaces.get(&surface_id);
        let mut messages = vec![];
        let mut protection = InputProtection::default();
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
            let mut local_updates = Vec::new();
            let local_keys: BTreeSet<_> = previous
                .locals
                .keys()
                .chain(declaration.locals.keys())
                .cloned()
                .collect();
            let mut resets = BTreeSet::new();
            for key in local_keys {
                let before = previous.locals.get(&key);
                let after = declaration.locals.get(&key);
                if let Some(old) = before.filter(|old| {
                    after.is_some_and(|next| {
                        optional_equal(old.reset_key.as_ref(), next.reset_key.as_ref())
                    })
                }) {
                    // Only a delivered initializer supplies local rows.
                    declaration.locals.insert(key, old.clone());
                    continue;
                }
                let path = format!("/$local/{}", key.replace('~', "~0").replace('/', "~1"));
                local_updates.push(wire.data(&path, after.map(|local| local.initial.clone()))?);
                resets.insert(path);
            }
            let before = &previous.data;
            if self.version == WireVersion::V1 {
                protection = protect_inputs(
                    previous,
                    &components,
                    &scopes,
                    &after,
                    &resets,
                    &declaration.locals,
                )?;
            }
            let changes = plan_changes(
                before,
                &after,
                &mut protection,
                self.version == WireVersion::V1,
            )?;
            for change in &changes {
                if protection.parents.contains(&change.path) {
                    return Err(Error::Declaration(
                        "replacement would reset an input".into(),
                    ));
                }
                messages.push(wire.data(&change.path, change.value.clone())?);
            }
            if self.version == WireVersion::V1 {
                let checkpoints = if protection.inputs.map_bindings.is_empty() {
                    Vec::new()
                } else {
                    owner_replay_indices(&protection.registered, &changes, before, &after)
                };
                if let Some(&last) = checkpoints.last() {
                    let mut selected = checkpoints.into_iter().peekable();
                    // Collisions use the map roles active before each wire patch.
                    let mut replay = InputHistory {
                        map_bindings: std::mem::take(&mut protection.registered),
                        ..Default::default()
                    };
                    let mut applied = std::borrow::Cow::Borrowed(before);
                    for (index, change) in changes[..=last].iter().enumerate() {
                        if replay.map_bindings.is_empty() {
                            break;
                        }
                        let check = selected.next_if_eq(&index).is_some();
                        if check {
                            let candidate = crate::snapshot::update_at_pointer(
                                Some(&applied),
                                &change.path,
                                change.value.clone(),
                                true,
                            )?
                            .expect("a model root cannot be deleted");
                            replay.retain_templates(&applied, &candidate, true);
                            applied = std::borrow::Cow::Owned(candidate);
                            continue;
                        }
                        let candidate = crate::snapshot::update_model(
                            Some(applied),
                            &change.path,
                            change.value.clone(),
                            true,
                        )?
                        .expect("a model root cannot be deleted");
                        applied = std::borrow::Cow::Owned(candidate);
                    }
                    protection
                        .inputs
                        .map_bindings
                        .retain(|chain| replay.map_bindings.contains(chain));
                }
                finish_inputs(&mut protection.inputs, &changes, before, &after)?;
            }
            messages.extend(local_updates);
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
            && has_unsafe_row_id(
                &after,
                &declaration.locals,
                &components,
                &scopes,
                &BTreeSet::new(),
                || {
                    let mut maps = registration_paths(&protection.inputs.map_bindings);
                    maps.extend(protection.live_maps.iter().cloned());
                    maps
                },
            )?
        {
            return Err(Error::Declaration(
                "use a string for an integer row ID outside the safe range".into(),
            ));
        }
        if self.version == WireVersion::V1
            && matches!(
                declaration.catalog_id.as_str(),
                crate::STANDARD_CATALOG | BASIC_V1
            )
        {
            order_template_updates(&mut messages, &delivered, previous, &protection.inputs)?;
        }
        self.surfaces.insert(
            surface_id,
            Snapshot {
                catalog_id: declaration.catalog_id,
                components,
                scopes,
                inputs: protection.inputs,
                data: after,
                locals: declaration.locals,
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
            let data = Value::Object(data);
            if self.version == WireVersion::V1 {
                let mut retained = InputHistory {
                    rows: surface.inputs.rows.clone(),
                    collections: surface.inputs.collections.clone(),
                    map_bindings: surface.inputs.map_bindings.clone(),
                    ..Default::default()
                };
                retained.retain_templates(&surface.data, &data, false);
                if has_unsafe_row_id(
                    &data,
                    &surface.locals,
                    &surface.components,
                    &surface.scopes,
                    &retained_rows(&retained, &surface.data, &data),
                    || registration_paths(&retained.map_bindings),
                )
                .unwrap_or(true)
                {
                    return;
                }
            }
            if !json_equal(&surface.data, &data) {
                // A sync confirms only changed values. Other hidden inputs
                // may still be needed by a later confirmation screen.
                let inputs = &mut surface.inputs;
                inputs.retain_templates(&surface.data, &data, false);
                inputs.rows = retained_rows(inputs, &surface.data, &data);
                let collections = &inputs.collections;
                let unambiguous = collision_matcher(&surface.data, &data);
                let same = |path: &str, maps: &[usize]| {
                    unambiguous(collections, path)
                        && same_record_with_maps(collections, path, &surface.data, &data, maps)
                        && optional_equal(surface.data.pointer(path), data.pointer(path))
                };
                let owners = std::mem::take(&mut inputs.owners);
                inputs
                    .paths
                    .retain(|p| !owners.contains_key(p) && same(p, &map_depths(collections, p)));
                let same_owners = owner_matcher(&surface.data, &data, true);
                // An endpoint stands for the entire prefix of new positions.
                // Project each shared binding only once, at its furthest endpoint.
                let mut selected = BTreeMap::new();
                for (path, chains) in owners {
                    for Occurrence { chain, maps } in chains {
                        let mut pattern = chain.clone();
                        let binding = match chain.last() {
                            Some(owner) if owner.relative_field => {
                                path[owner.row.len()..].to_owned()
                            }
                            _ => path.clone(),
                        };
                        let mut end = None;
                        if let Some(last) = pattern.last_mut()
                            && let Some((parent, _, index, _)) =
                                sparse_positions(&last.row, &surface.data, &data)
                        {
                            last.row = parent.to_owned();
                            end = Some(index);
                        }
                        let key = (binding, pattern, end.is_some(), maps);
                        if selected.get(&key).is_none_or(|(prior, _)| *prior < end) {
                            selected.insert(key, (end, chain));
                        }
                    }
                }
                let mut projection = Projection::default();
                // Rebuild relative ranges at every surviving parent. Keep the
                // original collection layout immutable until projection finishes.
                inputs.ranges.clear();
                for ((binding, _, _, maps), (_, chain)) in selected {
                    let target = match chain.last() {
                        Some(owner) if owner.relative_field => format!("{}{binding}", owner.row),
                        _ => binding.clone(),
                    };
                    same_owners(collections, &chain, &maps, &target, Some(&mut projection));
                    if projection.count > HISTORY_LIMIT {
                        // sync_data is infallible. Never publish a partial projection.
                        inputs.overflow = true;
                        break;
                    }
                    for current in std::mem::take(&mut projection.chains) {
                        let target = match current.last() {
                            Some(owner) if owner.relative_field => {
                                format!("{}{binding}", owner.row)
                            }
                            _ => binding.clone(),
                        };
                        if same(&target, &maps.target) {
                            register_binding(
                                &mut inputs.owners,
                                &mut inputs.ranges,
                                &data,
                                &target,
                                Occurrence {
                                    chain: current,
                                    maps: maps.clone(),
                                },
                            );
                            inputs.paths.insert(target);
                        }
                    }
                }
                if inputs.overflow {
                    *inputs = InputHistory {
                        overflow: true,
                        ..Default::default()
                    };
                } else {
                    inputs.index_maps();
                }
            }
            surface.data = data;
        }
    }
}

struct Change {
    path: String,
    value: Option<Value>,
}

fn resolve(base: &str, path: &str) -> String {
    if matches!(path, "" | ".") {
        return base.to_owned();
    }
    let mut resolved = if path.starts_with('/') {
        String::new()
    } else {
        base.to_owned()
    };
    for segment in crate::snapshot::merge_path(path, true).into_iter().skip(1) {
        resolved.push('/');
        resolved.push_str(&segment.replace('~', "~0").replace('/', "~1"));
    }
    resolved
}

#[derive(Default)]
struct Bindings {
    paths: BTreeSet<String>,
    submitted: BTreeSet<String>,
    created: BTreeSet<String>,
    owners: BTreeMap<String, BTreeSet<Occurrence>>,
}

fn indexed_below(path: &str, parent: &str) -> bool {
    crate::snapshot::is_array_index(
        path[parent.len() + 1..]
            .split('/')
            .next()
            .unwrap_or_default(),
    )
}

type TemplateRow<'a> = (&'a str, String, Chain);

struct Template<'a> {
    template: &'a str,
    base: String,
    target: &'a str,
    owners: Chain,
    relative: bool,
}

impl<'a> Template<'a> {
    fn occurrence(&self, row: String) -> TemplateRow<'a> {
        let mut nested = self.owners.clone();
        nested.push(Owner {
            template: self.template.to_owned(),
            base: self.base.clone(),
            row: row.clone(),
            relative: self.relative,
            relative_field: false,
        });
        (self.target, row, nested)
    }
    fn visit_row(&self, bindings: &mut Bindings, pending: &mut Vec<TemplateRow<'a>>, row: &str) {
        bindings.paths.insert(row.to_owned());
        bindings.created.insert(row.to_owned());
        pending.push(self.occurrence(row.to_owned()));
    }
}

// Match each sparse index against its original endpoint, but descend
// only through selected prefixes, never a product of sparse indices.
fn nested_gaps(
    source: &str,
    field: &str,
    start: usize,
    ranges: &SparseRanges,
    requested: impl Fn(&str, usize, usize, &str) -> BTreeSet<usize>,
    mut visit: impl FnMut(String, String),
) {
    let (outer, end) = array_row(source).unwrap();
    let mut anchor = source.len();
    let mut rows: Option<Vec<String>> = None;
    for offset in field
        .match_indices('/')
        .map(|(i, _)| i)
        .chain([field.len()])
    {
        if offset <= source.len() {
            continue;
        }
        let Some((collection, index)) = array_row(&field[..offset]) else {
            continue;
        };
        let rest = &field[offset..];
        if !ranges
            .get(collection)
            .and_then(|fields| fields.get(rest))
            .is_some_and(|ends| ends.contains(&index))
        {
            continue;
        }
        let rows = rows.get_or_insert_with(|| {
            requested(outer, start, end + 1, &field[source.len()..])
                .into_iter()
                .map(|i| format!("{outer}/{i}"))
                .collect()
        });
        // An outer gap has no server children. Inner gaps start at zero.
        let literal = &collection[anchor..];
        let mut nested = Vec::new();
        for base in rows.iter() {
            let parent = format!("{base}{literal}");
            for i in requested(&parent, 0, index + 1, rest) {
                let actual = format!("{parent}/{i}");
                if i < index {
                    visit(actual.clone(), format!("{actual}{rest}"));
                }
                nested.push(actual);
            }
        }
        if nested.is_empty() {
            return;
        }
        *rows = nested;
        anchor = offset;
    }
}

#[derive(Default)]
struct Projection {
    chains: BTreeSet<Chain>,
    count: usize,
}

fn sparse_positions<'a>(
    row: &'a str,
    before: &Value,
    after: &Value,
) -> Option<(&'a str, usize, usize, usize)> {
    let (parent, end) = array_row(row)?;
    let start = match before.pointer(parent) {
        Some(Value::Array(rows)) => rows.len(),
        None | Some(Value::Null) => 0,
        _ => return None,
    };
    let len = after.pointer(parent)?.as_array()?.len();
    (end >= start).then_some((parent, start, end, len))
}

fn collision_matcher<'a>(
    before: &'a Value,
    after: &'a Value,
) -> impl Fn(&BTreeSet<String>, &str) -> bool + 'a {
    let collisions = std::cell::RefCell::new(BTreeMap::new());
    move |collections, row| {
        let mut collisions = collisions.borrow_mut();
        prefixes(row).all(|path| {
            let Some((parent, _)) = array_row(path) else {
                return true;
            };
            !collisions
                .entry(parent.to_owned())
                .or_insert_with(|| {
                    crate::data_path::ambiguous_rows(
                        parent,
                        before.pointer(parent),
                        after.pointer(parent),
                        |path| collections.contains(path),
                    )
                })
                .contains(path)
        })
    }
}

// One projection shares the sorted prefix of surviving positions across
// endpoints of the same collection and map layout.
fn owner_matcher<'a>(
    before: &'a Value,
    after: &'a Value,
    synchronized: bool,
) -> impl Fn(&BTreeSet<String>, &[Owner], &MapDepths, &str, Option<&mut Projection>) -> bool + 'a {
    let cache = std::cell::RefCell::new(BTreeMap::new());
    let unambiguous = collision_matcher(before, after);
    move |collections, chain, depths, binding, mut confirmed| {
        // A changed scalar replaces an owner, but not a field of the same row.
        // Pre-existing gaps can still contain local edits.
        let same_owner = |row: &str, maps: &[usize], inside: bool| {
            let prior = before.pointer(row);
            (prior.is_none_or(Value::is_null) || !replaced_row_value(prior, after.pointer(row)))
                && same_record_with_maps(collections, row, before, after, maps)
                && (inside || !filled_array_row(before, after, row))
                && (!synchronized || unambiguous(collections, row))
        };
        if confirmed.is_none()
            && chain
                .iter()
                .zip(&depths.owners)
                .all(|(owner, maps)| same_owner(&owner.row, maps, inside_row(binding, &owner.row)))
        {
            return true;
        }
        let mut cache = cache.borrow_mut();
        let mut prefixes: Vec<Chain> = vec![Vec::new()];
        for (i, owner) in chain.iter().enumerate() {
            let mut rows = Vec::new();
            let maps = &depths.owners[i];
            let inside = inside_row(binding, &owner.row);
            let last = confirmed.is_none() && i + 1 == chain.len();
            for prefix in &prefixes {
                let base = prefix.last().map_or("", |o| o.row.as_str());
                let row = if owner.relative {
                    format!("{base}{}", &owner.row[owner.base.len()..])
                } else {
                    owner.row.clone()
                };
                let mut keep = |row| {
                    if let Some(projection) = &mut confirmed {
                        projection.count += 1;
                        if projection.count > HISTORY_LIMIT {
                            return false;
                        }
                    }
                    let mut next = prefix.clone();
                    next.push(Owner {
                        base: base.to_owned(),
                        row,
                        ..owner.clone()
                    });
                    rows.push(next);
                    true
                };
                if let Some((parent, start, end, len)) = sparse_positions(&row, before, after) {
                    // One missing row represents the unobserved remainder.
                    let stop = start.max(end.min(len));
                    let (cursor, survivors) = cache
                        .entry((parent.to_owned(), maps.clone(), inside))
                        .or_insert_with(|| (start, Vec::new()));
                    while *cursor <= stop {
                        if same_owner(&format!("{parent}/{cursor}"), maps, inside) {
                            survivors.push(*cursor);
                        }
                        *cursor += 1;
                    }
                    for &index in survivors.iter().take_while(|&&index| index <= stop) {
                        if last {
                            return true;
                        }
                        if !keep(if index == len {
                            row.clone()
                        } else {
                            format!("{parent}/{index}")
                        }) {
                            return false;
                        }
                    }
                } else if same_owner(&row, maps, inside) {
                    if last {
                        return true;
                    }
                    if !keep(row) {
                        return false;
                    }
                }
                if confirmed.is_none() && !owner.relative {
                    break;
                }
            }
            if rows.is_empty() {
                return false;
            }
            prefixes = rows;
        }
        if let Some(out) = confirmed {
            out.chains.extend(prefixes);
        }
        true
    }
}

fn retained_rows(inputs: &InputHistory, before: &Value, after: &Value) -> BTreeSet<String> {
    let unambiguous = collision_matcher(before, after);
    inputs
        .rows
        .iter()
        .filter(|path| {
            optional_equal(before.pointer(path), after.pointer(path))
                && same_record(&inputs.collections, path, before, after)
                && unambiguous(&inputs.collections, path)
        })
        .cloned()
        .collect()
}

fn protect_inputs(
    previous: &Snapshot,
    components: &BTreeMap<String, JsonObject>,
    scopes: &BTreeMap<String, crate::v1::IndexScope>,
    after: &Value,
    resets: &BTreeSet<String>,
    locals: &BTreeMap<String, LocalDeclaration>,
) -> Result<InputProtection> {
    let before = &previous.data;
    if previous.inputs.overflow {
        return Err(Error::Declaration("draft history limit exceeded".into()));
    }
    let mut inputs = previous.inputs.clone();
    // Rebuild this index from surviving occurrences and the two screens.
    // An editor can still own a draft after its template is hidden.
    inputs.collections = BTreeSet::from(["/inputs".into(), "/$local".into()]);
    let rebinds = |template: &str, base: &str, collection: &str, registration: bool| {
        // A static replacement ends the registration, but not earlier edits.
        match scopes.get(template) {
            Some(scope) if !scope.templates.is_empty() => !scope
                .templates
                .iter()
                .any(|(_, path)| resolve(base, path) == collection),
            _ => registration && components.contains_key(template),
        }
    };
    let mut visible = inputs.collections.clone();
    let collection_of = |chain: &Vec<MapBinding>| chain.last().unwrap().2.clone();
    let previous_bindings = std::mem::take(&mut inputs.map_bindings);
    let mut register = |chain: Vec<MapBinding>| {
        visible.insert(collection_of(&chain));
        if chain
            .iter()
            .any(|(id, base, path)| rebinds(id, base, path, true))
        {
            return;
        }
        inputs.map_bindings.insert(chain);
    };
    for chain in previous_bindings {
        register(chain);
    }
    let old = input_paths(
        &previous.components,
        &previous.scopes,
        before,
        &inputs.rows,
        &previous.locals,
        &mut inputs.ranges,
        |template, base, path, owners| {
            let mut chain: Vec<_> = owners
                .iter()
                .map(|o| {
                    (
                        o.template.clone(),
                        o.base.clone(),
                        o.collection().to_owned(),
                    )
                })
                .collect();
            chain.push((template.to_owned(), base.to_owned(), path.to_owned()));
            register(chain);
        },
    )?;
    // Live registrations are needed to order patches, but only edit-time
    // maps belong in the history for future identity checks.
    let retiring: BTreeSet<_> = inputs.map_bindings.iter().map(collection_of).collect();
    let mut protection = InputProtection {
        registered: inputs.map_bindings.clone(),
        removed: inputs.retain_templates(before, after, false),
        collections: inputs.map_bindings.iter().map(collection_of).collect(),
        ..Default::default()
    };
    // Local writes follow server data and only affect the next screen.
    if !resets.is_empty() {
        let initial_data = |locals: &BTreeMap<String, LocalDeclaration>| {
            serde_json::json!({
                "$local": locals.iter().map(|(key, local)|
                    (key.clone(), local.initial.clone())).collect::<JsonObject>()
            })
        };
        inputs.map_bindings.retain(|chain| {
            chain.iter().all(|(_, base, _)| {
                !submits_path(resets, base) || local_value(locals, base).is_some()
            })
        });
        inputs.retain_templates(
            &initial_data(&previous.locals),
            &initial_data(locals),
            false,
        );
    }
    inputs.paths.extend(old.paths.iter().cloned());
    inputs.rows.extend(old.created);
    // Capture only this screen's roles, after visiting all sibling templates.
    for (path, owners) in old.owners {
        let occurrences = inputs.owners.entry(path.clone()).or_default();
        for mut site in owners {
            site.maps = MapDepths {
                target: map_depths(&visible, &path),
                owners: site
                    .chain
                    .iter()
                    .map(|owner| map_depths(&visible, &owner.row))
                    .collect(),
            };
            occurrences.insert(site);
        }
    }
    if !resets.is_empty() {
        inputs.retire_writes(resets);
    }
    inputs.index_maps();
    let inherited = retained_rows(&inputs, before, after);
    let current = input_paths(
        components,
        scopes,
        after,
        &inherited,
        locals,
        &mut BTreeMap::new(),
        |_, _, path, _| {
            protection.live_maps.insert(path.to_owned());
        },
    )?;
    protection.collections.extend(
        inputs
            .collections
            .iter()
            .chain(&protection.live_maps)
            .cloned(),
    );
    protection.retiring = retiring
        .difference(&protection.collections)
        .cloned()
        .collect();
    let mut reads = current.paths;
    reads.extend(current.submitted);
    let read_parents: BTreeSet<_> = reads
        .iter()
        .flat_map(|field| {
            field
                .match_indices('/')
                .skip(1)
                .map(move |(i, _)| &field[..i])
        })
        .collect();
    let mut indices: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for path in reads
        .iter()
        .map(String::as_str)
        .chain(read_parents.iter().copied())
    {
        if let Some((collection, index)) = array_row(path) {
            indices.entry(collection).or_default().insert(index);
        }
    }
    // Visit only addressed gaps and newly declared rows. One missing row
    // represents the remainder of a submitted sparse range at each level.
    let requested = |collection: &str, start: usize, end: usize| {
        let mut result = BTreeSet::new();
        if let Some(explicit) = indices.get(collection) {
            result.extend(explicit.range(start..).take_while(|&&i| i < end).copied());
        }
        if submits_path(&reads, collection) {
            let stop = after
                .pointer(collection)
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            result.extend(start..stop.min(end));
            if start.max(stop) < end {
                result.insert(start.max(stop));
            }
        }
        result
    };
    let mut parents = BTreeSet::new();
    let mut gap_sources = Vec::new();
    inputs.prune_owners(|path, site, _| {
        site.chain.iter().any(|owner| {
            !inside_row(path, &owner.row) && filled_array_row(before, after, &owner.row)
        })
    });
    let mut candidates = inputs.paths.clone();
    let mut include = |row: String, field: String| {
        if (read_parents.contains(field.as_str()) || submits_path(&reads, &field))
            && after.pointer(&field).is_none()
        {
            candidates.insert(field);
            parents.insert(row);
            true
        } else {
            false
        }
    };
    for (collection, fields) in &inputs.ranges {
        let start = before
            .pointer(collection)
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        for (suffix, ends) in fields {
            let end = *ends.last().unwrap();
            let mut first = end;
            for i in requested(collection, start, end) {
                let row = format!("{collection}/{i}");
                let field = format!("{row}{suffix}");
                if include(row, field) {
                    first = first.min(i);
                }
            }
            // The first protected gap intersects every relevant range.
            // Check each endpoint's owners once, not once per gap.
            for &endpoint in ends {
                let source = format!("{collection}/{endpoint}");
                let field = format!("{source}{suffix}");
                let mut needed = first < endpoint;
                nested_gaps(
                    &source,
                    &field,
                    start,
                    &inputs.ranges,
                    |parent, lo, hi, _| requested(parent, lo, hi),
                    |row, field| {
                        needed |= include(row, field);
                    },
                );
                if needed {
                    gap_sources.push((field, source));
                }
            }
        }
    }
    candidates.retain(|p| read_parents.contains(p.as_str()) || submits_path(&reads, p));
    if let Some(builder) = before["inputs"].as_object() {
        for key in builder.keys() {
            candidates.insert(format!(
                "/inputs/{}",
                key.replace('~', "~0").replace('/', "~1")
            ));
        }
    }
    let changed = inputs.changed_maps(before, after);
    let row_maps = protection
        .collections
        .union(&protection.retiring)
        .cloned()
        .collect();
    let rebound = |owner: &Owner| rebinds(&owner.template, &owner.base, owner.collection(), false);
    let same_owners = owner_matcher(before, after, false);

    enum Exposure {
        Visible,
        Hidden,
    }
    let protect_owners = |inputs: &InputHistory,
                          parents: &mut BTreeSet<String>,
                          path: &str,
                          source: Option<&str>,
                          exposure: Exposure|
     -> Result<bool> {
        let hidden = matches!(exposure, Exposure::Hidden);
        let mut retained = false;
        for site in inputs.owners.get(path).into_iter().flatten() {
            if !hidden
                && (source.is_some() || candidates.contains(path))
                && site.replaced(path, &changed, before, after, &row_maps)
            {
                return Err(Error::Declaration("edited row identity changed".into()));
            }
            let chain = &site.chain;
            // The addressed gap replaces the endpoint row. Keep outer owners.
            let owners = if let Some(row) = source {
                let Some(endpoint) = chain.iter().position(|owner| owner.row == row) else {
                    continue;
                };
                &chain[..endpoint]
            } else {
                chain.as_slice()
            };
            if chain.iter().any(rebound) {
                if hidden {
                    continue;
                }
                return Err(Error::Declaration(
                    "replacement would rebind an input".into(),
                ));
            }
            if hidden && !same_owners(&inputs.collections, owners, &site.maps, path, None) {
                continue;
            }
            retained = true;
            for owner in owners {
                let row = &owner.row;
                parents.insert(row.clone());
                parents.extend(
                    row.match_indices('/')
                        .skip(1)
                        .map(|(i, _)| row[..i].to_owned()),
                );
            }
        }
        Ok(retained)
    };
    for (path, source) in gap_sources {
        protect_owners(
            &inputs,
            &mut parents,
            &path,
            Some(&source),
            Exposure::Visible,
        )?;
    }
    let protect =
        |inputs: &InputHistory, parents: &mut BTreeSet<String>, path: &str| -> Result<()> {
            if !optional_equal(before.pointer(path), after.pointer(path))
                || removed_row(&inputs.collections, path, before, after)
            {
                return Ok(());
            }
            parents.insert(String::new());
            protect_owners(inputs, parents, path, None, Exposure::Visible)?;
            for (i, _) in path.match_indices('/').skip(1) {
                let parent = &path[..i];
                if indexed_below(path, parent)
                    && before.pointer(parent).is_none_or(Value::is_null)
                    && after.pointer(parent).is_some_and(Value::is_object)
                {
                    return Err(Error::Declaration(
                        "draft parent may already be an array".into(),
                    ));
                }
                parents.insert(parent.to_owned());
            }
            Ok(())
        };
    for path in &candidates {
        protect(&inputs, &mut parents, path)?;
    }

    // A confirmed outer row can contain its own sparse collection.
    let covered_by_range = |inputs: &InputHistory, path: &str| {
        path.match_indices('/')
            .skip(1)
            .map(|(i, _)| &path[..i])
            .chain([path])
            .any(|row| {
                let Some((collection, index)) = array_row(row) else {
                    return false;
                };
                let Some(fields) = inputs.ranges.get(collection) else {
                    return false;
                };
                if !inputs.rows.contains(row) {
                    return false;
                }
                let Some(chains) = inputs.owners.get(path) else {
                    return true;
                };
                fields
                    .get(&path[row.len()..])
                    .is_some_and(|ends| ends.contains(&index))
                    && chains
                        .iter()
                        .all(|site| site.chain.iter().any(|owner| owner.row == row))
            })
    };
    // A local edit can fill a sparse slot. Reading a sibling never
    // confirms that edit, even when the server supplies a null slot.
    for (collection, fields) in &inputs.ranges {
        if submits_path(&reads, collection)
            || covered_by_range(&inputs, collection)
            || !same_record(&inputs.collections, collection, before, after)
        {
            continue;
        }
        let start = before
            .pointer(collection)
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let rows = after.pointer(collection).and_then(Value::as_array);
        let unconfirmed = |parent: &str, lo: usize, hi: usize, rest: &str| {
            let rows = after
                .pointer(parent)
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            (lo..hi.min(rows.len()))
                .filter(|&i| {
                    !rows[i].is_null() || !submits_path(&reads, &format!("{parent}/{i}{rest}"))
                })
                .collect()
        };
        for (suffix, ends) in fields {
            // A relative map occupies the same depth at every sparse position.
            let mut first_by_maps = BTreeMap::new();
            for &end in ends {
                let source = format!("{collection}/{end}");
                let field = format!("{source}{suffix}");
                let maps = map_depths(&inputs.collections, &field);
                let mut first = first_by_maps.get(&maps).copied().unwrap_or(start);
                while first <= end
                    && rows.and_then(|a| a.get(first)).is_some_and(|row| {
                        let candidate = format!("{collection}/{first}{suffix}");
                        row.pointer(suffix).is_some()
                            || submits_path(&reads, &candidate)
                            || !same_record_with_maps(
                                &inputs.collections,
                                &candidate,
                                before,
                                after,
                                &maps,
                            )
                    })
                {
                    first += 1;
                }
                first_by_maps.insert(maps.clone(), first);
                // Each new row, including the endpoint, has its own identity.
                let mut needed = first <= end;
                if !needed {
                    nested_gaps(
                        &source,
                        &field,
                        start,
                        &inputs.ranges,
                        unconfirmed,
                        |_, path| {
                            needed |= after.pointer(&path).is_none()
                                && same_record_with_maps(
                                    &inputs.collections,
                                    &path,
                                    before,
                                    after,
                                    &maps,
                                );
                        },
                    );
                }
                if !needed
                    || !protect_owners(
                        &inputs,
                        &mut parents,
                        &field,
                        Some(&source),
                        Exposure::Hidden,
                    )?
                {
                    continue;
                }
                parents.insert(collection.clone());
                parents.extend(
                    collection
                        .match_indices('/')
                        .skip(1)
                        .map(|(i, _)| collection[..i].to_owned()),
                );
            }
        }
    }
    // An endpoint represents every gap up to it. Check the target separately
    // and let same_owners find a survivor even if the endpoint changed.
    inputs.prune_owners(|path, site, collections| {
        !same_record_with_maps(collections, path, before, after, &site.maps.target)
            || site.chain.iter().any(rebound)
            || !same_owners(collections, &site.chain, &site.maps, path, None)
    });
    // The range calculation covers provisional sparse positions. Reuse the
    // visible field's owner and ancestor checks for all other live inputs.
    for path in inputs.paths.difference(&candidates) {
        if !same_record(&inputs.collections, path, before, after) {
            continue;
        }
        if covered_by_range(&inputs, path) {
            continue;
        }
        protect(&inputs, &mut parents, path)?;
    }
    protection.parents = parents;
    protection.inputs = inputs;
    Ok(protection)
}

// Only actual overwrites retire hidden fields. Check the candidate budget
// before replacing any live history.
// Ordinary field writes to identified rows cannot expire a template owner.
fn owner_replay_indices(
    registered: &BTreeSet<Vec<MapBinding>>,
    changes: &[Change],
    before: &Value,
    after: &Value,
) -> Vec<usize> {
    if changes.is_empty() {
        return Vec::new();
    }
    let owners: BTreeSet<_> = registered
        .iter()
        .flatten()
        .filter(|(_, base, _)| !base.is_empty())
        .flat_map(|(_, base, _)| prefixes(base))
        .collect();
    let maps: BTreeSet<_> = registered
        .iter()
        .filter_map(|chain| chain.last().map(|(_, _, path)| path.as_str()))
        .collect();
    let mut collisions = BTreeSet::new();
    let mut arrays = BTreeSet::new();
    for path in &owners {
        for model in [before, after] {
            let Some(rows) = model.pointer(path).and_then(Value::as_array) else {
                continue;
            };
            arrays.insert(*path);
            let mut groups: HashMap<_, Vec<_>> = HashMap::new();
            for (index, row) in rows.iter().enumerate().filter(|(_, row)| row.is_object()) {
                let id = row_id(row).cloned().map(|mut id| {
                    crate::data_path::normalize_json_numbers(&mut id);
                    id
                });
                groups
                    .entry(id)
                    .or_default()
                    .push(format!("{path}/{index}"));
            }
            for (id, siblings) in groups {
                if siblings.len() > 1
                    && (id.is_none() || siblings.iter().any(|row| maps.contains(row.as_str())))
                {
                    collisions.extend(siblings);
                }
            }
        }
    }
    let mut touched: HashMap<&str, Vec<(usize, Vec<String>)>> = HashMap::new();
    for change in changes {
        for parent in prefixes(&change.path).filter(|path| arrays.contains(path)) {
            if parent == change.path {
                continue;
            }
            let mut tail = change.path[parent.len() + 1..].split('/');
            let Some(index) = tail
                .next()
                .filter(|part| crate::snapshot::is_array_index(part))
                .and_then(|part| part.parse::<usize>().ok())
            else {
                continue;
            };
            let keys = tail
                .map(|part| part.replace("~1", "/").replace("~0", "~"))
                .collect();
            touched.entry(parent).or_default().push((index, keys));
        }
    }
    for (parent, ops) in touched {
        let (Some(left), Some(right)) = (
            before.pointer(parent).and_then(Value::as_array),
            after.pointer(parent).and_then(Value::as_array),
        ) else {
            continue;
        };
        if left.len() != right.len() {
            continue;
        }
        let candidates: BTreeSet<_> = (0..left.len())
            .filter(|i| collisions.contains(&format!("{parent}/{i}")))
            .collect();
        if candidates.len() < 2 {
            continue;
        }
        let possible = row_order::possible_collision_rows(left, right, ops, &candidates);
        for i in candidates.difference(&possible) {
            collisions.remove(&format!("{parent}/{i}"));
        }
    }
    changes
        .iter()
        .enumerate()
        .filter_map(|(index, change)| {
            let path = change.path.as_str();
            (owners.contains(path)
                || path.strip_suffix("/id").is_some_and(|row| {
                    owners.contains(row)
                        || row
                            .rsplit_once('/')
                            .is_some_and(|(array, _)| arrays.contains(array))
                })
                || prefixes(path).any(|parent| {
                    collisions.contains(parent)
                        || (owners.contains(parent)
                            && replaced_row_value(before.pointer(parent), after.pointer(parent)))
                }))
            .then_some(index)
        })
        .collect()
}

#[test]
fn replay_checks_intermediate_collisions_with_equivalent_numeric_ids() {
    use serde_json::json;

    let registered = BTreeSet::from([vec![(
        "map".to_owned(),
        "/rows/1".to_owned(),
        "/rows/1".to_owned(),
    )]]);
    let before = json!({"rows":[{"id":1,"n":0},{"id":1.0,"n":1}]});
    let after = json!({"rows":[{"id":1,"n":1},{"id":1.0,"n":2}]});
    let changes = [
        Change {
            path: "/rows/0/n".into(),
            value: Some(json!(1)),
        },
        Change {
            path: "/rows/1/n".into(),
            value: Some(json!(2)),
        },
    ];
    assert_eq!(
        owner_replay_indices(&registered, &changes, &before, &after),
        [0, 1]
    );
}

fn finish_inputs(
    inputs: &mut InputHistory,
    changes: &[Change],
    before: &Value,
    after: &Value,
) -> Result<()> {
    let mut writes: BTreeSet<_> = changes.iter().map(|c| c.path.clone()).collect();
    // A changed record ID retires hidden inputs on the whole record.
    for change in changes {
        if let Some(parent) = change.path.strip_suffix("/id") {
            if inputs.collections.contains(parent)
                || named_row_fill(
                    before,
                    after,
                    parent,
                    inputs.collections.contains(parent_path(parent)),
                )
            {
                continue;
            }
            if before.pointer(parent).and_then(row_id).is_some()
                || change
                    .value
                    .as_ref()
                    .is_some_and(|v| v.is_number() || v.is_string())
            {
                writes.insert(parent.to_owned());
            }
        }
    }
    inputs.retire_writes(&writes);
    inputs.index_maps();
    let map_count: usize = inputs
        .owners
        .values()
        .flatten()
        .map(|site| site.maps.target.len() + site.maps.owners.iter().map(Vec::len).sum::<usize>())
        .sum();
    let mut size = 0;
    for (i, key) in inputs
        .paths
        .iter()
        .chain(&inputs.rows)
        .chain(&inputs.collections)
        .chain(
            inputs
                .map_bindings
                .iter()
                .flatten()
                .flat_map(|(template, base, collection)| [template, base, collection]),
        )
        .chain(inputs.ranges.keys())
        .chain(
            inputs
                .owners
                .values()
                .flatten()
                .flat_map(|site| &site.chain)
                .flat_map(|owner| [&owner.row, &owner.template, &owner.base]),
        )
        .chain(
            inputs
                .ranges
                .values()
                .flatten()
                .flat_map(|(suffix, ends)| std::iter::repeat_n(suffix, ends.len())),
        )
        .enumerate()
    {
        size += key.len();
        if i + map_count >= HISTORY_LIMIT || size > 4 * 1024 * 1024 {
            return Err(Error::Declaration("draft history limit exceeded".into()));
        }
    }
    Ok(())
}

fn register_binding(
    owners: &mut BTreeMap<String, BTreeSet<Occurrence>>,
    ranges: &mut SparseRanges,
    data: &Value,
    binding: &str,
    site: Occurrence,
) {
    let chain = &site.chain;
    if chain.last().is_some_and(|o| o.relative_field) {
        // Relative descendants mount in every enclosing gap, up to
        // the first absolutely bound collection.
        for owner in chain.iter().rev() {
            if let Some((collection, index)) = array_row(&owner.row) {
                let start = match data.pointer(collection) {
                    Some(Value::Array(rows)) => rows.len(),
                    None | Some(Value::Null) => 0,
                    _ => index,
                };
                if index > start {
                    ranges
                        .entry(collection.to_owned())
                        .or_default()
                        .entry(binding[owner.row.len()..].to_owned())
                        .or_default()
                        .insert(index);
                }
            }
            if !owner.relative {
                break;
            }
        }
    }

    owners.entry(binding.to_owned()).or_default().insert(site);
}

fn local_value<'a>(
    locals: &'a BTreeMap<String, LocalDeclaration>,
    path: &str,
) -> Option<&'a Value> {
    let rest = path.strip_prefix("/$local/")?;
    let key = rest.split('/').next()?;
    let initial = &locals
        .get(&key.replace("~1", "/").replace("~0", "~"))?
        .initial;
    initial.pointer(&rest[key.len()..])
}

fn input_paths(
    components: &BTreeMap<String, JsonObject>,
    scopes: &BTreeMap<String, crate::v1::IndexScope>,
    data: &Value,
    inherited: &BTreeSet<String>,
    locals: &BTreeMap<String, LocalDeclaration>,
    ranges: &mut SparseRanges,
    mut register: impl FnMut(&str, &str, &str, &[Owner]),
) -> Result<Bindings> {
    let mut bindings = Bindings::default();
    // A picker or a write below a collection can populate it. Visit
    // its templates whether we found the template or the input first.
    let mut templates: BTreeMap<String, Vec<Template>> = BTreeMap::new();
    let mut new_rows: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    // A confirmation list may outlive the editor that introduced the row.
    for row in inherited {
        if data.pointer(row).is_none() {
            if let Some((parent, _)) = row.rsplit_once('/') {
                new_rows
                    .entry(parent.to_owned())
                    .or_default()
                    .insert(row.clone());
            }
        }
    }
    // The encoder records ordinary and template edges, including custom slots.
    let mut seen = BTreeSet::new();
    let mut pending = vec![("root", String::new(), Chain::new())];
    let mut occurrences = 0;
    while let Some((id, base, owners)) = pending.pop() {
        let Some(node) = components.get(id) else {
            continue;
        };
        if !seen.insert((id, base.clone(), owners.clone())) {
            continue;
        }
        let Some(scope) = scopes.get(id) else {
            continue;
        };
        // Nested absolute collections can otherwise expand into a Cartesian product.
        if scope.binding.is_some() || !scope.templates.is_empty() {
            occurrences += 1;
            if occurrences > HISTORY_LIMIT {
                return Err(Error::Declaration("draft history limit exceeded".into()));
            }
        }
        if let Some(path) = &scope.binding {
            let binding = resolve(&base, path);
            let mut chain = owners.clone();
            if let Some(last) = chain.last_mut() {
                last.relative_field = !path.starts_with('/');
            }
            register_binding(
                &mut bindings.owners,
                ranges,
                data,
                &binding,
                Occurrence {
                    chain,
                    maps: MapDepths::default(),
                },
            );
            let mut mark_row = |collection: &str, row: &str| {
                bindings.created.insert(row.to_owned());
                if new_rows
                    .entry(collection.to_owned())
                    .or_default()
                    .insert(row.to_owned())
                {
                    for edge in templates.get(collection).into_iter().flatten() {
                        edge.visit_row(&mut bindings, &mut pending, row);
                    }
                }
            };
            if node["component"] == "ChoicePicker" {
                // A picker can populate an empty collection. Visit one representative.
                mark_row(&binding, &format!("{binding}/0"));
            }
            for (i, _) in binding.match_indices('/').skip(1) {
                let parent = &binding[..i];
                let rows = data.pointer(parent);
                if rows.is_none_or(Value::is_null)
                    || rows.is_some_and(Value::is_object)
                    || (rows.is_some_and(Value::is_array) && indexed_below(&binding, parent))
                {
                    let row = match binding[i + 1..].find('/') {
                        Some(end) => &binding[..i + 1 + end],
                        None => &binding,
                    };
                    if data.pointer(row).is_none() {
                        mark_row(parent, row);
                    }
                }
            }
            bindings.paths.insert(binding);
        }
        bindings
            .submitted
            .extend(scope.submitted.iter().map(|field| resolve(&base, field)));
        pending.extend(
            scope
                .children
                .iter()
                .map(|key| (key.as_str(), base.clone(), owners.clone())),
        );
        for (target, path) in &scope.templates {
            let prefix = resolve(&base, path);
            register(id, &base, &prefix, &owners);
            let edge = Template {
                template: id,
                base: base.clone(),
                target,
                owners: owners.clone(),
                relative: !path.starts_with('/'),
            };
            if prefix.is_empty() && data.get("$local").is_none() {
                pending.push(edge.occurrence("/$local".into()));
            }
            let local = prefix == "/$local" || prefix.starts_with("/$local/");
            // An editor can populate both local and server collections.
            for row in new_rows.get(&prefix).into_iter().flatten() {
                edge.visit_row(&mut bindings, &mut pending, row);
            }
            let rows = if local {
                local_value(locals, &prefix)
            } else {
                data.pointer(&prefix)
            };
            match rows {
                _ if prefix == "/$local" => {
                    for name in locals.keys().filter(|key| !key.is_empty()) {
                        let segment = name.replace('~', "~0").replace('/', "~1");
                        pending.push(edge.occurrence(format!("{prefix}/{segment}")));
                    }
                }
                Some(Value::Array(rows)) => {
                    pending
                        .extend((0..rows.len()).map(|i| edge.occurrence(format!("{prefix}/{i}"))));
                }
                Some(Value::Object(rows)) => {
                    for name in rows.keys().filter(|key| !key.is_empty()) {
                        let segment = name.replace('~', "~0").replace('/', "~1");
                        pending.push(edge.occurrence(format!("{prefix}/{segment}")));
                    }
                }
                _ if local => pending.push(edge.occurrence(format!("{prefix}/0"))),
                _ => {}
            }
            templates.entry(prefix).or_default().push(edge);
        }
    }
    Ok(bindings)
}

fn submits_path(submitted: &BTreeSet<String>, path: &str) -> bool {
    submitted.contains(path)
        || path
            .match_indices('/')
            .any(|(i, _)| submitted.contains(&path[..i]))
}

fn array_row(path: &str) -> Option<(&str, usize)> {
    let (collection, key) = path.rsplit_once('/')?;
    if !crate::snapshot::is_array_index(key) {
        return None;
    }
    let index = key.parse::<usize>().ok()?;
    (index <= 10000).then_some((collection, index))
}

fn registration_paths(bindings: &BTreeSet<Vec<MapBinding>>) -> BTreeSet<String> {
    bindings
        .iter()
        .filter_map(|chain| chain.last().map(|(_, _, path)| path.clone()))
        .collect()
}

fn has_unsafe_row_id(
    data: &Value,
    locals: &BTreeMap<String, LocalDeclaration>,
    components: &BTreeMap<String, JsonObject>,
    scopes: &BTreeMap<String, crate::v1::IndexScope>,
    inherited: &BTreeSet<String>,
    live_maps: impl FnOnce() -> BTreeSet<String>,
) -> Result<bool> {
    let child =
        |path: &str, key: &str| format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
    let mut pending = vec![(String::new(), data)];
    pending.extend(
        locals
            .iter()
            .map(|(key, local)| (child("/$local", key), &local.initial)),
    );
    let mut unsafe_ids = BTreeSet::new();
    while let Some((path, value)) = pending.pop() {
        match value {
            Value::Array(rows) => pending.extend(
                rows.iter()
                    .enumerate()
                    .map(|(index, row)| (format!("{path}/{index}"), row)),
            ),
            Value::Object(fields) => {
                if !matches!(path.as_str(), "/inputs" | "/$local")
                    && row_id(value)
                        .and_then(Value::as_f64)
                        .is_some_and(|id| id.fract() == 0.0 && id.abs() > 9_007_199_254_740_991.0)
                {
                    unsafe_ids.insert(path.clone());
                }
                pending.extend(fields.iter().map(|(key, item)| (child(&path, key), item)));
            }
            _ => {}
        }
    }
    if !unsafe_ids.is_empty() {
        let maps = live_maps();
        unsafe_ids.retain(|path| !maps.contains(path));
    }
    if !unsafe_ids.is_empty() {
        input_paths(
            components,
            scopes,
            data,
            inherited,
            locals,
            &mut SparseRanges::new(),
            |_, _, path, _| {
                unsafe_ids.remove(path);
            },
        )?;
    }
    Ok(!unsafe_ids.is_empty())
}

fn parent_path(row: &str) -> &str {
    row.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn named_row_fill(before: &Value, after: &Value, row: &str, named: bool) -> bool {
    if !named || row.is_empty() || !before.pointer(row).is_some_and(Value::is_null) {
        return false;
    }
    let parent = parent_path(row);
    before.pointer(parent).is_some_and(Value::is_object)
        && after.pointer(parent).is_some_and(Value::is_object)
        && after.pointer(row).is_some_and(Value::is_object)
}

fn filled_array_row(before: &Value, after: &Value, row: &str) -> bool {
    before.pointer(row).is_some_and(Value::is_null)
        && after.pointer(row).is_some_and(|row| !row.is_null())
        && before
            .pointer(parent_path(row))
            .is_some_and(Value::is_array)
}

fn inside_row(binding: &str, row: &str) -> bool {
    binding == row
        || binding
            .strip_prefix(row)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn row_id(row: &Value) -> Option<&Value> {
    row.get("id").filter(|id| id.is_number() || id.is_string())
}

fn same_identity(
    collections: &BTreeSet<String>,
    path: &str,
    before: Option<&Value>,
    after: Option<&Value>,
) -> bool {
    collections.contains(path) || optional_equal(before.and_then(row_id), after.and_then(row_id))
}

// A pre-existing gap can own a local edit. A newly vacant slot cannot.
fn vacated(prior: Option<&Value>, next: Option<&Value>) -> bool {
    prior.is_some_and(|old| next.is_none_or(|value| value.is_null() && !old.is_null()))
}

fn removed_row(collections: &BTreeSet<String>, path: &str, before: &Value, after: &Value) -> bool {
    path.match_indices('/')
        .skip(1)
        .map(|(i, _)| &path[..i])
        .any(|key| {
            let (old, new) = (before.pointer(key), after.pointer(key));
            if old
                .zip(new)
                .is_some_and(|(a, b)| !a.is_null() && !b.is_null() && a.is_array() != b.is_array())
            {
                return true;
            }
            vacated(old, new)
                && key.rsplit_once('/').is_some_and(|(parent, _)| {
                    collections.contains(parent)
                        || before.pointer(parent).is_some_and(Value::is_array)
                })
        })
}

fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(|(i, _)| &path[..i])
        .chain([path])
}

fn same_record(collections: &BTreeSet<String>, path: &str, before: &Value, after: &Value) -> bool {
    same_record_with_maps(
        collections,
        path,
        before,
        after,
        &map_depths(collections, path),
    )
}

fn map_depths(collections: &BTreeSet<String>, path: &str) -> Vec<usize> {
    prefixes(path)
        .enumerate()
        .filter(|(_, key)| collections.contains(*key))
        .map(|(depth, _)| depth)
        .collect()
}

fn same_record_with_maps(
    collections: &BTreeSet<String>,
    path: &str,
    before: &Value,
    after: &Value,
    map_depths: &[usize],
) -> bool {
    if vacated(before.pointer(path), after.pointer(path))
        || removed_row(collections, path, before, after)
    {
        return false;
    }
    prefixes(path).enumerate().all(|(depth, key)| {
        map_depths.contains(&depth)
            || optional_equal(
                before.pointer(key).and_then(row_id),
                after.pointer(key).and_then(row_id),
            )
            || (depth
                .checked_sub(1)
                .is_some_and(|parent_depth| map_depths.contains(&parent_depth))
                && named_row_fill(before, after, key, true))
    })
}

// A null patch deletes a field. Empty keys cannot be addressed by a pointer.
fn requires_replacement(left: &JsonObject, right: &JsonObject) -> bool {
    !optional_equal(left.get(""), right.get(""))
        || right
            .iter()
            .any(|(key, value)| value.is_null() && left.get(key) != Some(value))
}

// Project just the branches removing parent rows, even if another write
// targets a sibling in the same protected array.
fn release_stage(before: &Value, after: &Value, removed: &BTreeSet<String>, path: &str) -> Value {
    if !removed.contains(path) {
        return before.clone();
    }
    match (before, after) {
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => Value::Array(
            left.iter()
                .enumerate()
                .map(|(i, row)| release_stage(row, &right[i], removed, &format!("{path}/{i}")))
                .collect(),
        ),
        (Value::Object(left), Value::Object(right)) if !requires_replacement(left, right) => {
            let mut stage = left.clone();
            let mut selected = false;
            // A newly supplied ID can release a registration just like a deletion.
            for key in left
                .keys()
                .chain(right.keys().filter(|k| !left.contains_key(*k)))
            {
                let child = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
                if !removed.contains(&child) {
                    continue;
                }
                selected = true;
                if let Some(next) = right.get(key) {
                    stage.insert(
                        key.clone(),
                        release_stage(&before[key], next, removed, &child),
                    );
                } else {
                    stage.remove(key);
                }
            }
            // A collision can retire the entire row without a particular ID leaf.
            if selected {
                Value::Object(stage)
            } else {
                after.clone()
            }
        }
        _ => after.clone(),
    }
}

fn plan_changes(
    before: &Value,
    after: &Value,
    protection: &mut InputProtection,
    modern: bool,
) -> Result<Vec<Change>> {
    protection
        .collections
        .extend(protection.retiring.iter().cloned());
    if !protection.retiring.is_empty() {
        // Publish releases before changes interpreted under the new map roles.
        let released = release_stage(before, after, &protection.removed, "");
        let attempt = (|| {
            let mut changes = data_diff(Some(before), &released, "", protection, modern, false)?;
            protection
                .collections
                .retain(|key| !protection.retiring.contains(key));
            changes.extend(data_diff(
                Some(&released),
                after,
                "",
                protection,
                modern,
                false,
            )?);
            Ok(changes)
        })();
        if attempt.is_ok() {
            return attempt;
        }
        protection
            .collections
            .extend(protection.retiring.iter().cloned());
    }
    let result = data_diff(Some(before), after, "", protection, modern, false);
    if !protection.retiring.is_empty()
        && matches!(&result, Err(Error::Declaration(reason)) if reason == row_order::AMBIGUOUS_ROWS)
    {
        // Find a safe prefix ending at the last release. Verify both
        // halves under the collection roles in effect for each.
        protection.prerequisites = Some(protection.removed.clone());
        data_diff(Some(before), after, "", protection, modern, false)?;
        let paths = protection.prerequisites.take().unwrap();
        let stage = release_stage(before, after, &paths, "");
        let mut changes = data_diff(Some(before), &stage, "", protection, modern, false)?;
        protection
            .collections
            .retain(|key| !protection.retiring.contains(key));
        changes.extend(data_diff(
            Some(&stage),
            after,
            "",
            protection,
            modern,
            false,
        )?);
        return Ok(changes);
    }
    result
}

fn data_diff(
    before: Option<&Value>,
    after: &Value,
    path: &str,
    protection: &mut InputProtection,
    modern: bool,
    named_row: bool,
) -> Result<Vec<Change>> {
    if before.is_some_and(|v| json_equal(v, after)) {
        return Ok(vec![]);
    }
    // A record ID change invalidates all its drafts, including map rows.
    let protected = &protection.parents;
    let fills_named_row = named_row && before.is_some_and(Value::is_null) && after.is_object();
    if protected.contains(path)
        && !same_identity(&protection.inputs.collections, path, before, Some(after))
        && !fills_named_row
    {
        return Err(Error::Declaration("edited row identity changed".into()));
    }
    // Keep array positions stable when patching siblings of a live input.
    if let Some((left, right)) = before
        .and_then(Value::as_array)
        .zip(after.as_array())
        .filter(|(left, right)| protected.contains(path) && left.len() == right.len())
    {
        let mut changes = Vec::new();
        for (index, (a, b)) in left.iter().zip(right).enumerate() {
            if index > 10000 {
                if !json_equal(a, b) {
                    return Err(Error::Declaration("array index limit exceeded".into()));
                }
                continue;
            }
            let row_path = format!("{path}/{index}");
            changes.extend(data_diff(Some(a), b, &row_path, protection, modern, false)?);
        }
        return row_order::order_rows(left, right, path, protection, changes);
    }
    let empty = JsonObject::new();
    let fills_named_id = fills_named_row && row_id(after).is_some();
    let creating =
        before.is_none_or(Value::is_null) && (protected.contains(path) || fills_named_id);
    let left = before
        .and_then(Value::as_object)
        .or(creating.then_some(&empty));
    if let (Some(left), Some(right)) = (left, after.as_object()) {
        if modern
            && !path.is_empty()
            && requires_replacement(left, right)
            && !protected.contains(path)
        {
            return Ok(vec![Change {
                path: path.into(),
                value: Some(after.clone()),
            }]);
        }
        let mut keys: BTreeSet<_> = left.keys().chain(right.keys()).collect();
        // Fill a named vacancy with its ID before any other fields.
        let first = if fills_named_id {
            keys.take(&"id".to_owned())
        } else if creating {
            // A numeric first write would create an array on a client with no draft.
            let key = keys
                .iter()
                .copied()
                .find(|key| !crate::snapshot::is_array_index(key))
                .ok_or_else(|| Error::Declaration("cannot create a protected object".into()))?;
            keys.take(key)
        } else {
            None
        };
        let mut changes = Vec::new();
        let named = modern && protection.collections.contains(path);
        for key in first.into_iter().chain(keys) {
            let child_path = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
            match right.get(key) {
                None => changes.push(Change {
                    path: child_path,
                    value: None,
                }),
                Some(value) => changes.extend(data_diff(
                    left.get(key),
                    value,
                    &child_path,
                    protection,
                    modern,
                    named,
                )?),
            }
        }
        return Ok(changes);
    }
    Ok(vec![Change {
        path: if path.is_empty() {
            "/".into()
        } else {
            path.into()
        },
        value: Some(after.clone()),
    }])
}
