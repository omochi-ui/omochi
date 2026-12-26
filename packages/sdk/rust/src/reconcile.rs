use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::{Declaration, Error, JsonObject, LocalDeclaration, Result};

use crate::wire::{SurfaceWire, WireVersion, flatten};

// The SDK knows which declarations may still read a draft, not its value.
#[derive(Clone, Default)]
struct InputHistory {
    submitted_drafts: BTreeSet<String>,
    gap_samples: BTreeMap<String, BTreeSet<String>>,
    selections: BTreeSet<String>,
}

#[derive(Default)]
struct InputProtection {
    parents: BTreeSet<String>,
    inputs: InputHistory,
}

#[derive(Clone)]
struct Snapshot {
    catalog_id: String,
    components: BTreeMap<String, JsonObject>,
    scopes: BTreeMap<String, crate::v1::IndexScope>,
    inputs: InputHistory,
    data: Value,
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
        let scopes = if self.version == WireVersion::V1 {
            if declaration.root.key != "root" {
                return Err(Error::Declaration("expected root component".into()));
            }
            crate::v1::encode_tree(&mut declaration.root, &declaration.catalog_id, sites)?
        } else {
            BTreeMap::new()
        };
        let (component_values, components) = flatten(&declaration.root);
        if self.version == WireVersion::V1 {
            let catalog = Value::from(if declaration.catalog_id == crate::STANDARD_CATALOG {
                crate::v1::BASIC_V1
            } else {
                &declaration.catalog_id
            });
            for (_, node) in &component_values {
                let node = Value::Object(node.clone());
                crate::snapshot::depth(&node, 4).map_err(|e| Error::Declaration(e.to_string()))?;
                if !crate::snapshot::valid_common(&node, &catalog) {
                    return Err(Error::Declaration("invalid component".into()));
                }
            }
            if catalog == crate::v1::BASIC_V1 {
                crate::snapshot::validate_basic_tree(components.values())
                    .map_err(|reason| Error::Declaration(reason.into()))?;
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
            let before = &previous.data;
            if self.version == WireVersion::V1 {
                protection = protect_inputs(previous, &components, &scopes, &after)?;
            }
            let protected = &protection.parents;
            for change in data_diff(
                Some(before),
                &after,
                "",
                protected,
                self.version == WireVersion::V1,
            )? {
                if protected.contains(&change.path) {
                    return Err(Error::Declaration(
                        "replacement would reset an input".into(),
                    ));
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
                scopes,
                inputs: protection.inputs,
                data: after,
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
            surface.data = Value::Object(data);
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

fn resolve(base: &str, path: &str) -> String {
    if matches!(path, "" | ".") {
        return base.to_owned();
    }
    let mut resolved = if path.starts_with('/') {
        String::new()
    } else {
        base.to_owned()
    };
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        resolved.push('/');
        resolved.push_str(segment);
    }
    resolved
}

#[derive(Default)]
struct Bindings {
    paths: BTreeSet<String>,
    submitted: BTreeSet<String>,
    selections: BTreeSet<String>,
}

fn indexed_below(path: &str, parent: &str) -> bool {
    crate::snapshot::is_array_index(
        path[parent.len() + 1..]
            .split('/')
            .next()
            .unwrap_or_default(),
    )
}

fn visit_row<'a>(
    bindings: &mut Bindings,
    pending: &mut Vec<(&'a str, String)>,
    target: &'a str,
    collection: &str,
    row: &str,
) {
    // A picker can create arbitrary rows. A direct write, however, gives
    // the exact base for the row's relative bindings and submitted fields.
    bindings.paths.insert(row.to_owned());
    bindings.selections.insert(row.to_owned());
    let base = if row == collection { "/$local" } else { row };
    pending.push((target, base.to_owned()));
}

fn protect_inputs(
    previous: &Snapshot,
    components: &BTreeMap<String, JsonObject>,
    scopes: &BTreeMap<String, crate::v1::IndexScope>,
    after: &Value,
) -> Result<InputProtection> {
    let before = &previous.data;
    let mut submitted_drafts = BTreeSet::new();
    let mut gap_samples = BTreeMap::new();
    let mut old = input_paths(
        &previous.components,
        &previous.scopes,
        before,
        &previous.inputs.selections,
        &BTreeMap::new(),
        &mut BTreeMap::new(),
    );
    // A confirmation action can retain a selection without its picker or list.
    old.selections
        .extend(previous.inputs.selections.iter().cloned());
    old.selections
        .retain(|p| optional_equal(before.pointer(p), after.pointer(p)));
    let mut current = input_paths(
        components,
        scopes,
        after,
        &old.selections,
        &BTreeMap::new(),
        &mut BTreeMap::new(),
    );
    let gaps = referenced_gap_rows(
        &old.paths,
        before,
        after,
        &current,
        &previous.inputs.gap_samples,
        &mut gap_samples,
    );
    restore_gap_inputs(&mut old.paths, &previous.inputs.gap_samples, &gaps);
    if !gaps.is_empty() {
        // Resolve the actual editor paths so submissions of a parent object
        // or a selected child use the same rules as declared rows.
        let expanded = input_paths(
            &previous.components,
            &previous.scopes,
            before,
            &previous.inputs.selections,
            &gaps,
            &mut gap_samples,
        );
        old.paths.extend(expanded.paths);
    }
    old.paths
        .extend(previous.inputs.submitted_drafts.iter().cloned());
    // A row created by a closed editor may still be mounted in the list.
    old.paths
        .extend(old.selections.intersection(&current.paths).cloned());
    let mut selections = std::mem::take(&mut current.selections);
    let parents = draft_parents(&old.paths, current, before, after, &mut submitted_drafts)?;
    selections.extend(submitted_drafts.intersection(&old.selections).cloned());
    Ok(InputProtection {
        parents,
        inputs: InputHistory {
            submitted_drafts,
            gap_samples,
            selections,
        },
    })
}

fn input_paths(
    components: &BTreeMap<String, JsonObject>,
    scopes: &BTreeMap<String, crate::v1::IndexScope>,
    data: &Value,
    inherited: &BTreeSet<String>,
    gap_rows: &BTreeMap<String, BTreeSet<String>>,
    samples: &mut BTreeMap<String, BTreeSet<String>>,
) -> Bindings {
    let mut bindings = Bindings::default();
    // A picker or a write below a collection can populate it. Visit
    // its templates whether we found the template or the input first.
    let mut templates: BTreeMap<String, Vec<&str>> = BTreeMap::new();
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
    let mut pending = vec![("root", String::new())];
    while let Some((id, base)) = pending.pop() {
        let Some(node) = components.get(id) else {
            continue;
        };
        if !seen.insert((id, base.clone())) {
            continue;
        }
        let Some(scope) = scopes.get(id) else {
            continue;
        };
        if let Some(path) = &scope.binding {
            let binding = resolve(&base, path);
            if !path.starts_with('/') {
                if let Some(suffixes) = samples.get_mut(&base) {
                    suffixes.insert(binding[base.len()..].to_owned());
                }
            }
            let mut mark_row = |collection: &str, row: &str| {
                bindings.selections.insert(row.to_owned());
                if new_rows
                    .entry(collection.to_owned())
                    .or_default()
                    .insert(row.to_owned())
                {
                    for target in templates.get(collection).into_iter().flatten() {
                        visit_row(&mut bindings, &mut pending, target, collection, row);
                    }
                }
            };
            if node["component"] == "ChoicePicker" {
                mark_row(&binding, &binding);
            }
            for (i, _) in binding.match_indices('/').skip(1) {
                let parent = &binding[..i];
                let rows = data.pointer(parent);
                if rows.is_none_or(Value::is_null) {
                    mark_row(parent, parent);
                } else if rows.is_some_and(Value::is_object)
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
                .map(|key| (key.as_str(), base.clone())),
        );
        for (target, path) in &scope.templates {
            let prefix = resolve(&base, path);
            // Local rows can be client-created. Use one representative so
            // absolute bindings remain reachable without assuming a count.
            if prefix == "/$local" || prefix.starts_with("/$local/") {
                pending.push((target.as_str(), "/$local".to_owned()));
                continue;
            }
            if inherited.contains(&prefix) {
                new_rows
                    .entry(prefix.clone())
                    .or_default()
                    .insert(prefix.clone());
            }
            templates.entry(prefix.clone()).or_default().push(target);
            for row in new_rows.get(&prefix).into_iter().flatten() {
                visit_row(&mut bindings, &mut pending, target, &prefix, row);
            }
            if let Some(rows) = gap_rows.get(&prefix) {
                pending.extend(rows.iter().map(|row| (target.as_str(), row.clone())));
            }
            match data.pointer(&prefix) {
                Some(Value::Array(rows)) => {
                    pending.extend(
                        (0..rows.len()).map(|i| (target.as_str(), format!("{prefix}/{i}"))),
                    );
                }
                Some(Value::Object(rows)) => {
                    for name in rows.keys().filter(|key| !key.is_empty()) {
                        let segment = name.replace('~', "~0").replace('/', "~1");
                        pending.push((target.as_str(), format!("{prefix}/{segment}")));
                    }
                }
                _ => {}
            }
        }
    }
    bindings
}

fn submits_path(submitted: &BTreeSet<String>, path: &str) -> bool {
    submitted.contains(path)
        || path
            .match_indices('/')
            .any(|(i, _)| submitted.contains(&path[..i]))
}

fn restore_gap_inputs(
    old: &mut BTreeSet<String>,
    samples: &BTreeMap<String, BTreeSet<String>>,
    gaps: &BTreeMap<String, BTreeSet<String>>,
) {
    // Only relative template bindings repeat. An absolute editor may
    // target the sample itself without applying to any other row.
    for (sample, suffixes) in samples {
        let Some((collection, index)) = array_row(sample) else {
            continue;
        };
        for row in gaps.get(collection).into_iter().flatten() {
            if array_row(row).is_some_and(|(_, i)| i <= index) {
                old.extend(suffixes.iter().map(|suffix| format!("{row}{suffix}")));
            }
        }
    }
}

fn array_row(path: &str) -> Option<(&str, usize)> {
    let (collection, key) = path.rsplit_once('/')?;
    if !crate::snapshot::is_array_index(key) {
        return None;
    }
    let index = key.parse::<usize>().ok()?;
    (index <= 10000).then_some((collection, index))
}

// Sparse writes mount editable null rows. Only revisit rows that a
// live field or action can read.
fn referenced_gap_rows(
    old: &BTreeSet<String>,
    data: &Value,
    after: &Value,
    current: &Bindings,
    previous_samples: &BTreeMap<String, BTreeSet<String>>,
    samples: &mut BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut gaps: BTreeMap<String, std::ops::Range<usize>> = BTreeMap::new();
    for path in old.iter().chain(previous_samples.keys()) {
        let Some((collection, index)) = array_row(path) else {
            continue;
        };
        let Some(rows) = data.pointer(collection).and_then(Value::as_array) else {
            continue;
        };
        // The creating write lies just outside the gap. A saved sample lies inside.
        let end = index + usize::from(previous_samples.contains_key(path));
        if end > rows.len() {
            gaps.entry(collection.to_owned())
                .and_modify(|gap| gap.end = gap.end.max(end))
                .or_insert(rows.len()..end);
        }
    }
    let mut referenced: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    if gaps.is_empty() {
        return referenced;
    }
    // A submission of the entire list has no index. Check newly declared
    // rows and use the last gap row to represent any still-absent suffix.
    for (collection, gap) in &gaps {
        if !submits_path(&current.submitted, collection) {
            continue;
        }
        let paths = referenced.entry(collection.clone()).or_default();
        let sample = format!("{collection}/{}", gap.end - 1);
        if let Some(rows) = after.pointer(collection).and_then(Value::as_array) {
            if rows.len() < gap.end {
                samples.insert(
                    sample.clone(),
                    previous_samples.get(&sample).cloned().unwrap_or_default(),
                );
            }
            paths.extend((gap.start..gap.end.min(rows.len())).map(|i| format!("{collection}/{i}")));
        }
        paths.insert(sample);
    }
    for field in current.paths.iter().chain(&current.submitted) {
        let ends = field
            .match_indices('/')
            .skip(1)
            .map(|(i, _)| i)
            .chain([field.len()]);
        for end in ends {
            let Some((collection, index)) = array_row(&field[..end]) else {
                continue;
            };
            if gaps.get(collection).is_some_and(|gap| gap.contains(&index)) {
                referenced
                    .entry(collection.to_owned())
                    .or_default()
                    .insert(field[..end].to_owned());
            }
        }
    }
    referenced
}

fn draft_parents(
    old: &BTreeSet<String>,
    current: Bindings,
    before: &Value,
    after: &Value,
    submitted_drafts: &mut BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let mut candidates = old.clone();
    // Builder inputs can also be consumed directly by action contexts.
    if let Some(inputs) = before["inputs"].as_object() {
        for key in inputs.keys() {
            let path = format!("/inputs/{}", key.replace('~', "~0").replace('/', "~1"));
            candidates.insert(path);
        }
    }
    // Reading one selected item still depends on the entire edited selection.
    let submitted_parents: BTreeSet<_> = current
        .submitted
        .iter()
        .flat_map(|field| {
            field
                .match_indices('/')
                .skip(1)
                .map(move |(i, _)| &field[..i])
        })
        .collect();
    let mut parents = BTreeSet::new();
    for path in candidates {
        // Missing in both declarations still permits a local edit.
        if optional_equal(before.pointer(&path), after.pointer(&path)) {
            let ancestors = path.match_indices('/').skip(1).map(|(i, _)| &path[..i]);
            // A confirmation screen may remove an editor but still submit its
            // value or a containing object. Read-only fields never create drafts.
            if old.contains(&path) && !current.paths.contains(&path) {
                if !submitted_parents.contains(path.as_str())
                    && !submits_path(&current.submitted, &path)
                {
                    continue;
                }
                submitted_drafts.insert(path.clone());
            }
            for parent in ancestors {
                // An indexed draft creates a missing or null parent as an array.
                if indexed_below(&path, parent)
                    && before.pointer(parent).is_none_or(Value::is_null)
                    && after.pointer(parent).is_some_and(Value::is_object)
                {
                    return Err(Error::Declaration(
                        "draft parent may already be an array".into(),
                    ));
                }
                parents.insert(parent.to_owned());
            }
        }
    }
    Ok(parents)
}

fn data_diff(
    before: Option<&Value>,
    after: &Value,
    path: &str,
    protected: &BTreeSet<String>,
    modern: bool,
) -> Result<Vec<Change>> {
    if before.is_some_and(|v| json_equal(v, after)) {
        return Ok(vec![]);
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
            // Patching just the ID would attach an unsent edit to another row.
            if protected.contains(&row_path) && !optional_equal(a.get("id"), b.get("id")) {
                return Err(Error::Declaration("edited row identity changed".into()));
            }
            changes.extend(data_diff(Some(a), b, &row_path, protected, modern)?);
        }
        return Ok(changes);
    }
    let empty = JsonObject::new();
    let creating = before.is_none_or(Value::is_null) && protected.contains(path);
    let left = before
        .and_then(Value::as_object)
        .or(creating.then_some(&empty));
    if let (Some(left), Some(right)) = (left, after.as_object()) {
        if modern
            && !path.is_empty()
            // Preserve client edits on unchanged inputs. The wire codec
            // rejects null writes and empty keys on individual fields.
            && (!optional_equal(left.get(""),right.get(""))
                || right
                    .iter()
                    .any(|(key, value)| value.is_null() && left.get(key) != Some(value))) && !protected.contains(path)
        {
            return Ok(vec![Change {
                path: path.into(),
                value: Some(after.clone()),
            }]);
        }
        let mut keys: BTreeSet<_> = left.keys().chain(right.keys()).collect();
        let first = if creating {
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
                    protected,
                    modern,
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
