//! Apply bound edits in pointer order. A child retains its own edit-time
//! owner, and a parent replacement supersedes all earlier child writes.
use crate::expressions::absolute;
use omochi_ui::data_path::{optional_equal, overlay_model, replaced_row_value};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

// Each template is identified by its component ID and enclosing row.
type CollectionSources = BTreeMap<Vec<Template>, BTreeSet<String>>;

#[derive(Clone, Default)]
pub(super) struct Drafts {
    edits: BTreeMap<String, Edit>,
    // A mounted array hole can acquire local data without changing its owner.
    vacant_rows: Arc<BTreeSet<String>>,
    retired_map_rows: Arc<RetiredMapRows>,
    // A collection's "id" is a row until the last template reading it
    // redirects, even while both the list and its external editor are hidden.
    collections: Arc<BTreeMap<String, CollectionSources>>,
    // Different editors can constrain the same input, including when the
    // user last typed into an unconstrained alias of a date or selection.
    rules: BTreeMap<Binding, Rule>,
}

#[derive(Clone, Default)]
struct RetiredMapRows {
    revisions: BTreeMap<String, usize>,
    bytes: usize,
}

// Preserve the last declaration, not resolved bounds. All template rows
// share it but resolve expressions in their own scope on each projection.
#[derive(Clone)]
struct Rule {
    ownership: Ownership,
    definition: Arc<Value>,
}

fn constraint(wire: &Value) -> Value {
    let mut props = Value::Object(
        [
            "component",
            "enableDate",
            "enableTime",
            "min",
            "max",
            "steps",
            "options",
            "variant",
        ]
        .into_iter()
        .filter_map(|k| wire.get(k).map(|v| (k.to_owned(), v.clone())))
        .collect(),
    );
    if let Some(options) = props.get_mut("options").and_then(Value::as_array_mut) {
        for option in options {
            if let Some(fields) = option.as_object_mut() {
                fields.remove("label");
            }
        }
    }
    props
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub(super) struct Binding {
    pub templates: Vec<Template>,
    pub path: String,
    pub component: String,
    pub scope: String,
}

// A layout wrapper can change between editing and confirmation. Identify
// each enclosing template by its producer ID and containing row instead.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub(super) struct Template {
    pub component: String,
    pub scope: String,
    pub path: String,
}

impl Template {
    fn retained(
        &self,
        defs: &HashMap<String, crate::schema::ViewProps>,
        model: Option<&Value>,
        pending_rule: bool,
    ) -> bool {
        if !self.scope.is_empty() && model.and_then(|root| root.pointer(&self.scope)).is_none() {
            return false;
        }
        // Static children retire the collection. A pending edit still
        // needs its hidden field's rule until the template is rebound.
        match defs
            .get(&self.component)
            .and_then(|def| def.fields["children"]["path"].as_str())
        {
            Some(binding) => absolute(&self.scope, binding) == self.path,
            None => pending_rule,
        }
    }
}

#[derive(Clone, serde::Serialize)]
struct Edit {
    scope: String,
    // The editing list can disappear during confirmation and come back
    // bound to a different collection before it has any rows or inputs.
    templates: Vec<Template>,
    value: Value,
    #[serde(flatten)]
    ownership: Ownership,
}

#[derive(Clone, Default, serde::Serialize)]
pub(super) struct Ownership {
    // An edit made before a temporary ID change still belongs to the
    // confirmed record. Only later edits depend on the temporary ID.
    local_ids: BTreeSet<String>,
    // A standalone editor can also write inside a template collection.
    maps: BTreeSet<String>,
    vacant_rows: BTreeSet<String>,
}

// A confirmed ID replacement is conditional on the edit-time map roles.
// Mounted callbacks use the current roles, after local edits are filtered.
#[derive(Default)]
pub(super) struct Invalidation {
    pub paths: BTreeSet<String>,
    pub local_rows: BTreeSet<String>,
    pub record: Option<RecordChange>,
    pub revokes_identity: bool,
    pub view_records: BTreeSet<String>,
    pub recheck_projection: bool,
    pub removed_map_key: Option<String>,
}

#[derive(Clone)]
pub(super) struct RecordChange {
    pub path: String,
    first_named_row: bool,
    confirmed_id: bool,
}

impl RecordChange {
    fn at(before: &Value, path: &str, populated: bool) -> Option<Self> {
        let record = path
            .strip_suffix("/id")
            .filter(|record| Drafts::record_candidate(record))?;
        Some(Self {
            path: record.to_owned(),
            confirmed_id: false,
            first_named_row: fills_named_row(before, record, path, populated),
        })
    }

    fn owns(&self, scope: &str) -> bool {
        !scope.is_empty() && covers(&self.path, scope)
    }

    fn keeps_map(&self, contains: impl Fn(&str) -> bool) -> bool {
        contains(&self.path)
            || self.first_named_row
                && self
                    .path
                    .rsplit_once('/')
                    .is_some_and(|(parent, _)| contains(parent))
    }
}

#[derive(Default)]
pub(super) struct DisplayedOwners<'a> {
    pub rows: Vec<&'a str>,
    pub targets: Vec<&'a str>,
}

impl Ownership {
    // Once the server confirms the displayed ID of a named key, all
    // input kinds stop depending on the temporary provider.
    fn confirms(&self, change: &RecordChange) -> bool {
        change.confirmed_id && change.keeps_map(|key| self.maps.contains(key))
    }

    pub fn release_confirmed_id(&mut self, change: Option<&RecordChange>) {
        if let Some(change) = change
            && self.confirms(change)
        {
            self.local_ids.remove(&format!("{}/id", change.path));
        }
    }

    pub fn replaced_record<'a>(&self, record: Option<&'a RecordChange>) -> Option<&'a str> {
        record
            .filter(|change| !change.keeps_map(|path| self.maps.contains(path)))
            .map(|change| change.path.as_str())
    }

    fn replaced_scopes<'a>(
        &self,
        record: Option<&RecordChange>,
        mut scopes: impl Iterator<Item = &'a str>,
    ) -> bool {
        record.is_some_and(|change| {
            !change.keeps_map(|path| self.maps.contains(path))
                && scopes.any(|scope| change.owns(scope))
        })
    }

    fn external_to_filled_row(&self, target: &str, filled: &BTreeSet<String>) -> bool {
        filled
            .iter()
            .any(|row| self.vacant_rows.contains(row) && !covers(row, target))
    }

    // A former map and a new record can have simultaneous edits. Apply
    // the ID change to each edit and rule using its original collection.
    fn affected<'a>(&self, path: &'a str, changed_record: Option<&'a RecordChange>) -> &'a str {
        self.replaced_record(changed_record).unwrap_or(path)
    }

    fn invalidated<'a>(
        &self,
        target: &str,
        mut scopes: impl Iterator<Item = &'a str>,
        dependency: Option<&str>,
        affected: &str,
        reset: &BTreeSet<String>,
    ) -> bool {
        let replaced = |key: &str| covers(affected, key) || invalidated(reset, key);
        dependency.is_some_and(|path| self.local_ids.contains(path))
            || replaced(target)
            || scopes.any(replaced)
    }
}

fn fills_named_row(before: &Value, row: &str, write: &str, filled: bool) -> bool {
    filled
        && row != write
        && covers(row, write)
        && before.pointer(row).is_some_and(Value::is_null)
        && row
            .rsplit_once('/')
            .is_some_and(|(parent, _)| before.pointer(parent).is_some_and(Value::is_object))
}

fn owning_rows<'a>(scope: &'a str, templates: &'a [Template]) -> impl Iterator<Item = &'a str> {
    std::iter::once(scope)
        .chain(templates.iter().map(|t| t.scope.as_str()))
        .filter(|row| !row.is_empty())
}
impl Edit {
    fn scopes(&self) -> impl Iterator<Item = &str> {
        owning_rows(&self.scope, &self.templates)
    }
}
impl Binding {
    fn scopes(&self) -> impl Iterator<Item = &str> {
        owning_rows(&self.scope, &self.templates)
    }
}

pub(super) fn covers(parent: &str, path: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|s| s.starts_with('/'))
}

fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(|(end, _)| &path[..end])
        .chain([path])
}

pub(super) fn invalidated(paths: &BTreeSet<String>, path: &str) -> bool {
    prefixes(path).any(|prefix| paths.contains(prefix))
}

pub(super) fn overlaps(paths: &BTreeSet<String>, path: &str) -> bool {
    invalidated(paths, path)
        || paths
            .range(format!("{path}/")..)
            .next()
            .is_some_and(|key| covers(path, key))
}

fn id(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| v.is_number() || v.is_string())
}

// Include arrays along a leaf path and below a replaced subtree.
fn affected_arrays<'a>(
    drafts: &'a Drafts,
    before: &Value,
    path: &'a str,
    edited_maps: &BTreeSet<&'a str>,
) -> BTreeSet<&'a str> {
    prefixes(path)
        .chain(
            drafts
                .collections
                .keys()
                .map(String::as_str)
                .chain(edited_maps.iter().copied())
                .filter(|collection| covers(path, collection))
                .flat_map(prefixes)
                .filter(|parent| covers(path, parent)),
        )
        .filter(|parent| before.pointer(parent).is_some_and(Value::is_array))
        .collect()
}

// A leaf patch or a whole replacement can make anonymous rows identical.
fn ambiguous_rows<'a>(
    drafts: &Drafts,
    before: &Value,
    after: &Value,
    parents: impl IntoIterator<Item = &'a str>,
    edited_maps: &BTreeSet<&str>,
) -> BTreeSet<String> {
    parents
        .into_iter()
        .flat_map(|parent| {
            omochi_ui::data_path::ambiguous_rows(
                parent,
                before.pointer(parent),
                after.pointer(parent),
                |row| !drafts.record_id(row) || edited_maps.contains(row),
            )
        })
        .collect()
}

// Keep unrelated members of an edited parent when the server removes
// the identity of a row created only by that parent. Never shift siblings.
fn discard_local_row(model: &mut Value, row: &str, confirmed: Option<&Value>) {
    let Some((parent, key)) = row.rsplit_once('/') else {
        return;
    };
    match model.pointer_mut(parent) {
        Some(Value::Array(rows)) => {
            if let Ok(index) = key.parse::<usize>()
                && index < rows.len()
                && index.to_string() == key
            {
                rows[index] = Value::Null;
                // Remove only the unused local suffix. A confirmed null
                // or a later occupied slot still fixes every earlier index.
                let keep = confirmed
                    .and_then(|v| v.pointer(parent))
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                while rows.len() > keep && rows.last().is_some_and(Value::is_null) {
                    rows.pop();
                }
            }
        }
        Some(Value::Object(map)) => {
            map.remove(&key.replace("~1", "/").replace("~0", "~"));
        }
        _ => {}
    }
}

// A bounded writer counts retained paths, scopes and values without
// allocating another complete serialized copy of the user's edits.
struct Budget(usize);
impl std::io::Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| std::io::Error::other("draft size limit exceeded"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

const MAX_DRAFT_BYTES: usize = 4 * 1024 * 1024;

impl Drafts {
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    fn retain_collections(&mut self, keep: impl Fn(&Template, &BTreeSet<String>) -> bool) {
        Arc::make_mut(&mut self.collections).retain(|_, sources| {
            sources.retain(|chain, maps| chain.iter().all(|source| keep(source, maps)));
            !sources.is_empty()
        });
    }

    fn retire_collection_owners(&mut self, retired: &BTreeSet<String>) {
        if !retired.is_empty() {
            self.retain_collections(|source, _| {
                source.scope.is_empty() || !invalidated(retired, &source.scope)
            });
        }
    }

    pub fn set_collections(
        &mut self,
        mounted: impl Iterator<Item = Vec<Template>>,
        defs: &HashMap<String, crate::schema::ViewProps>,
        model: Option<&Value>,
    ) {
        // A hidden inner list still depends on every enclosing template.
        // A static replacement no longer identifies a collection.
        self.retain_collections(|source, _| source.retained(defs, model, false));
        let mounted: Vec<_> = mounted.collect();
        let visible: BTreeSet<_> = self
            .collections
            .keys()
            .chain(
                mounted
                    .iter()
                    .filter_map(|chain| chain.first().map(|source| &source.path)),
            )
            .cloned()
            .collect();
        let collections = Arc::make_mut(&mut self.collections);
        for chain in mounted {
            if let Some(template) = chain.first() {
                let maps = chain
                    .iter()
                    .flat_map(|source| prefixes(&source.scope))
                    .filter(|path| visible.contains(*path))
                    .map(str::to_owned)
                    .collect();
                collections
                    .entry(template.path.clone())
                    .or_default()
                    .entry(chain)
                    .or_insert(maps);
            }
        }
    }

    pub fn capture_vacant_rows<'a>(
        &mut self,
        confirmed: &Value,
        displayed: Option<&Value>,
        mounted: impl Iterator<Item = &'a str>,
    ) {
        let Some(displayed) = displayed else { return };
        let rows = Arc::make_mut(&mut self.vacant_rows);
        rows.retain(|row| {
            row.rsplit_once('/')
                .is_some_and(|(parent, _)| displayed.pointer(parent).is_some_and(Value::is_array))
                && confirmed.pointer(row).is_none_or(Value::is_null)
                && (displayed.pointer(row).is_some()
                    || self
                        .collections
                        .values()
                        .flat_map(BTreeMap::keys)
                        .flatten()
                        .any(|source| covers(row, &source.scope)))
        });
        for row in mounted {
            if row
                .rsplit_once('/')
                .is_some_and(|(parent, _)| displayed.pointer(parent).is_some_and(Value::is_array))
                && match confirmed.pointer(row) {
                    Some(value) => value.is_null(),
                    None => displayed.pointer(row).is_none_or(Value::is_null),
                }
            {
                rows.insert(row.to_owned());
            }
        }
    }

    fn vacancies_before<'a>(
        &'a self,
        before: &'a Value,
        path: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        prefixes(path).filter(move |&row| {
            row != path
                && self.vacant_rows.contains(row)
                && before.pointer(row).is_none_or(Value::is_null)
                && row
                    .rsplit_once('/')
                    .is_some_and(|(parent, _)| before.pointer(parent).is_none_or(Value::is_array))
        })
    }

    fn filled_vacancies<'a>(
        candidates: impl IntoIterator<Item = &'a str>,
        after: &Value,
    ) -> BTreeSet<String> {
        candidates
            .into_iter()
            .filter(|&row| {
                after.pointer(row).is_some_and(|value| !value.is_null())
                    && row.rsplit_once('/').is_some_and(|(parent, _)| {
                        after.pointer(parent).is_some_and(Value::is_array)
                    })
            })
            .map(str::to_owned)
            .collect()
    }

    fn ownerships<'a>(
        &'a self,
        local: impl Iterator<Item = &'a Ownership>,
    ) -> impl Iterator<Item = &'a Ownership> {
        self.edits
            .values()
            .map(|edit| &edit.ownership)
            .chain(self.rules.values().map(|rule| &rule.ownership))
            .chain(local)
    }

    fn record_candidate(record: &str) -> bool {
        !matches!(record, "/inputs" | "/$local")
    }

    pub fn record_id(&self, record: &str) -> bool {
        Self::record_candidate(record) && !self.collections.contains_key(record)
    }

    pub fn touches(&self, path: &str) -> bool {
        self.edits.contains_key(path)
            || path
                .match_indices('/')
                .any(|(end, _)| self.edits.contains_key(&path[..end]))
            || self.has_child_edit(path)
    }

    fn has_child_edit(&self, path: &str) -> bool {
        self.edits
            .range(format!("{path}/")..)
            .next()
            .is_some_and(|(k, _)| covers(path, k))
    }

    // The snapshot retains unmounted definitions. Keep just the binding
    // for a draft and resolve the current constraints in its original row.
    pub fn revalidate_hidden(
        &mut self,
        mounted: BTreeSet<Binding>,
        confirmed: &Value,
        defs: &HashMap<String, crate::schema::ViewProps>,
        model: Option<&Value>,
        settings: &crate::Settings,
        invalid: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        let mut map_indices = BTreeMap::new();
        // A surviving binding keeps its original owner even while visible.
        let mut previous = std::mem::take(&mut self.rules);
        let mut declarations = HashMap::new();
        let mut definition = |id: &str| -> Arc<Value> {
            declarations
                .entry(id.to_owned())
                .or_insert_with(|| Arc::new(constraint(&defs[id].fields)))
                .clone()
        };
        for binding in mounted {
            let ownership = previous
                .remove(&binding)
                .map(|rule| rule.ownership)
                .unwrap_or_else(|| {
                    self.field_ownership(
                        confirmed,
                        model.unwrap_or(confirmed),
                        &binding.scope,
                        &binding.templates,
                        &binding.path,
                    )
                });
            let definition = definition(&binding.component);
            self.rules.insert(
                binding,
                Rule {
                    ownership,
                    definition,
                },
            );
        }
        for (binding, mut rule) in previous {
            let Binding {
                path,
                scope,
                component,
                templates,
            } = &binding;
            if !self.touches(path)
                || !templates
                    .iter()
                    .all(|owner| owner.retained(defs, model, true))
                || model.and_then(|root| root.pointer(scope)).is_none()
            {
                continue;
            }
            let Some(def) = defs.get(component) else {
                continue;
            };
            let wire = &def.fields;
            // A confirmation label with the same ID has no replacement binding.
            if wire.get("value").is_some() {
                let kind = wire["component"].as_str().unwrap();
                if !crate::inputs::constrained(kind, wire)
                    || wire["value"]["path"]
                        .as_str()
                        .is_none_or(|p| absolute(scope, p) != *path)
                {
                    continue;
                }
                rule.definition = definition(component);
            }
            let ctx = crate::expressions::Context {
                index: scope.rsplit_once('/').and_then(|(parent, member)| {
                    match model?.pointer(parent)? {
                        Value::Array(_) => member.parse().ok(),
                        Value::Object(rows) => {
                            let indices =
                                map_indices.entry(parent.to_owned()).or_insert_with(|| {
                                    crate::expressions::map_rows(rows)
                                        .map(|(i, key)| (key, i))
                                        .collect::<BTreeMap<_, _>>()
                                });
                            indices.get(member).copied()
                        }
                        _ => None,
                    }
                }),
                reads: None,
                model,
                scope,
                settings,
            };
            let kind = rule.definition["component"].as_str().unwrap();
            let props = Value::Object(
                rule.definition
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.clone(), ctx.property(v)))
                    .collect(),
            );
            if !crate::inputs::accepts(kind, &props, ctx.lookup(path)) {
                invalid.insert(path.clone());
            }
            self.rules.insert(binding, rule);
        }
        self.check_size()
    }

    fn inactive<'a>(
        &self,
        key: &str,
        edit: &Edit,
        confirmed: &Value,
        displayed: impl Fn(&str) -> Option<&'a Value>,
    ) -> bool {
        self.hidden_owner(
            Some(key),
            &edit.ownership,
            edit.scopes(),
            confirmed,
            displayed,
        )
    }

    pub fn hidden_owner<'a, 'b>(
        &self,
        key: Option<&str>,
        owner: &Ownership,
        scopes: impl Iterator<Item = &'b str>,
        confirmed: &Value,
        displayed: impl Fn(&str) -> Option<&'a Value>,
    ) -> bool {
        let loses_record = |record: &str, owns_row: bool| {
            let identity = format!("{record}/id");
            let latest = id(displayed(&identity));
            if key.is_some_and(|key| covers(key, &identity)) {
                return false;
            }
            if owner.local_ids.contains(&identity) {
                return !optional_equal(id(self.current(confirmed, &identity)), latest);
            }
            if optional_equal(id(confirmed.pointer(&identity)), latest) {
                return false;
            }
            if !owns_row
                && !self.provider(&identity).is_some_and(|provider| {
                    let mut scopes = provider.scopes().peekable();
                    scopes.peek().is_some()
                        && !scopes.any(|row| covers(record, row) || covers(row, record))
                })
            {
                return false;
            }
            RecordChange::at(confirmed, &identity, latest.is_some())
                .is_some_and(|change| !change.keeps_map(|path| owner.maps.contains(path)))
        };
        scopes
            .flat_map(prefixes)
            .any(|record| loses_record(record, true))
            || key.is_some_and(|key| prefixes(key).any(|record| loses_record(record, false)))
    }

    pub fn compose(&self, confirmed: Value) -> Result<Value, String> {
        if self.edits.is_empty() {
            return Ok(confirmed);
        }
        let mut inactive: BTreeSet<_> = self
            .edits
            .iter()
            .filter_map(|(key, edit)| {
                self.inactive(key, edit, &confirmed, |path| self.current(&confirmed, path))
                    .then_some(key.as_str())
            })
            .collect();
        let writes = |inactive: &BTreeSet<&str>| {
            self.edits
                .iter()
                .filter(|(key, _)| !inactive.contains(key.as_str()))
                .map(|(p, e)| (p.as_str(), &e.value))
                .collect::<Vec<_>>()
        };
        if inactive.is_empty() {
            return overlay_model(
                confirmed,
                self.edits.iter().map(|(p, e)| (p.as_str(), &e.value)),
            )
            .map_err(|e| e.to_string());
        }
        // Hiding one provider can restore the confirmed identity of a
        // different row. Re-evaluate all masks against the new projection.
        for _ in 0..=self.edits.len() {
            let projected =
                overlay_model(confirmed.clone(), writes(&inactive)).map_err(|e| e.to_string())?;
            let hidden = self
                .edits
                .iter()
                .filter_map(|(key, edit)| {
                    self.inactive(key, edit, &confirmed, |path| projected.pointer(path))
                        .then_some(key.as_str())
                })
                .collect();
            if hidden == inactive {
                return Ok(projected);
            }
            inactive = hidden;
        }
        Err("conflicting temporary row owners".into())
    }

    fn provider(&self, path: &str) -> Option<&Edit> {
        std::iter::once(path)
            .chain(path.rmatch_indices('/').map(|(end, _)| &path[..end]))
            .find_map(|candidate| self.edits.get(candidate))
    }

    // BTreeMap orders a parent before its descendants. Each write is a
    // difference from the nearest earlier ancestor, not from a child that
    // may belong to a temporary record.
    fn inherited<'a>(&'a self, confirmed: &'a Value, path: &str) -> Option<&'a Value> {
        for (end, _) in path.rmatch_indices('/') {
            if let Some(parent) = self.edits.get(&path[..end]) {
                return parent.value.pointer(&path[end..]);
            }
        }
        confirmed.pointer(path)
    }

    fn current<'a>(&'a self, confirmed: &'a Value, path: &str) -> Option<&'a Value> {
        self.edits
            .get(path)
            .map(|e| &e.value)
            .or_else(|| self.inherited(confirmed, path))
    }

    // Saved local_ids already identify record dependencies, independently
    // of which templates are currently mounted.
    fn id_changed(&self, confirmed: &Value, path: &str, next: Option<&Value>) -> bool {
        !optional_equal(id(self.current(confirmed, path)), id(next))
    }

    fn local_record_change(
        &self,
        confirmed: &Value,
        path: &str,
        value: &Value,
    ) -> Option<RecordChange> {
        let first_id = !value.is_null() && id(self.current(confirmed, path)).is_none();
        RecordChange::at(confirmed, path, first_id)
            .filter(|_| self.id_changed(confirmed, path, Some(value)))
    }

    pub fn changes_identity<'a>(
        &'a self,
        confirmed: &Value,
        path: &str,
        value: &Value,
        local: impl Iterator<Item = &'a Ownership>,
    ) -> bool {
        self.local_record_change(confirmed, path, value)
            .is_some_and(|change| {
                self.replaces_record(&change)
                    || self
                        .ownerships(local)
                        .any(|owner| owner.local_ids.contains(path))
            })
    }

    fn remember_retired_map_row(&mut self, path: &str) -> bool {
        let retired = Arc::make_mut(&mut self.retired_map_rows);
        if retired.revisions.contains_key(path) {
            return true;
        }
        let bytes = path.len() + 64;
        if retired.bytes + bytes > 64 * 1024 {
            // The caller falls back to invalidating the callback generation.
            return false;
        }
        retired.bytes += bytes;
        retired
            .revisions
            .insert(path.to_owned(), retired.revisions.len() + 1);
        true
    }

    pub fn callback_revision<'a>(&self, dependencies: impl Iterator<Item = &'a str>) -> usize {
        dependencies
            .flat_map(prefixes)
            .filter_map(|path| self.retired_map_rows.revisions.get(path).copied())
            .max()
            .unwrap_or(0)
    }

    pub fn forget_retired_map_rows(&mut self) {
        self.retired_map_rows = Arc::default();
    }

    pub fn replaces_record(&self, change: &RecordChange) -> bool {
        !change.keeps_map(|path| self.collections.contains_key(path))
    }

    // A removed member can reuse its old structural key when recreated.
    pub fn recreates_named_row(&self, path: &str, present: impl Fn(&str) -> bool) -> bool {
        prefixes(path).any(|row| self.retired_map_rows.revisions.contains_key(row) && present(row))
    }

    fn field_ownership(
        &self,
        confirmed: &Value,
        displayed: &Value,
        scope: &str,
        templates: &[Template],
        path: &str,
    ) -> Ownership {
        let mut ownership = self.ownership(
            confirmed,
            displayed,
            owning_rows(scope, templates).chain([path]),
        );
        ownership.local_ids.remove(path);
        ownership
    }

    pub fn ownership<'a>(
        &self,
        confirmed: &Value,
        displayed: &Value,
        owners: impl Iterator<Item = &'a str>,
    ) -> Ownership {
        let mut ownership = Ownership::default();
        for owner in owners {
            for record in prefixes(owner) {
                if self.vacant_rows.contains(record)
                    && (confirmed.pointer(record).is_some_and(Value::is_null)
                        || !self.edits.iter().any(|(key, edit)| {
                            !edit.scopes().any(|owner| owner == record)
                                && ((covers(record, key) && !edit.value.is_null())
                                    || (covers(key, record)
                                        && edit
                                            .value
                                            .pointer(&record[key.len()..])
                                            .is_some_and(|value| !value.is_null())))
                        }))
                {
                    ownership.vacant_rows.insert(record.to_owned());
                }
                if self.collections.contains_key(record) {
                    ownership.maps.insert(record.to_owned());
                } else if self.record_id(record) {
                    let path = format!("{record}/id");
                    if !optional_equal(id(confirmed.pointer(&path)), id(displayed.pointer(&path))) {
                        ownership.local_ids.insert(path);
                    }
                }
            }
        }
        ownership
    }

    pub fn preserves_ids(&self, prior: &Self, confirmed: &Value, owner: &Ownership) -> bool {
        owner
            .local_ids
            .iter()
            .all(|path| !prior.id_changed(confirmed, path, self.current(confirmed, path)))
    }

    fn remember(&mut self, confirmed: &Value, path: String, edit: Edit) {
        if optional_equal(
            self.inherited(confirmed, &path),
            (!edit.value.is_null()).then_some(&edit.value),
        ) {
            self.edits.remove(&path);
        } else {
            self.edits.insert(path, edit);
        }
    }

    fn check_size(&self) -> Result<(), String> {
        if self.edits.len() > 10_000 {
            return Err("too many active inputs".into());
        }
        let mut budget = Budget(MAX_DRAFT_BYTES);
        serde_json::to_writer(&mut budget, &self.edits).map_err(|e| e.to_string())?;
        let mut counted = BTreeSet::new();
        for (binding, rule) in &self.rules {
            serde_json::to_writer(&mut budget, &(binding, &rule.ownership))
                .map_err(|e| e.to_string())?;
            if counted.insert(&binding.component) {
                serde_json::to_writer(&mut budget, rule.definition.as_ref())
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    // Hidden templates do not occur in the mounted tree, but their
    // producer can redirect them before the next confirmation.
    pub fn discard_rebound_templates(
        &mut self,
        batch: &[Value],
        reset: &mut BTreeSet<String>,
    ) -> bool {
        let bindings: BTreeMap<_, _> = batch
            .iter()
            .filter_map(|node| {
                let children = &node["children"];
                children["componentId"].as_str()?;
                Some((node["id"].as_str()?, children["path"].as_str()?))
            })
            .collect();
        let count = self.edits.len();
        self.edits.retain(|path, edit| {
            let rebound = edit.templates.iter().any(|owner| {
                bindings
                    .get(owner.component.as_str())
                    .is_some_and(|path| absolute(&owner.scope, path) != owner.path)
            });
            // Collection rollback is compared row by row in prune_scopes.
            if rebound && !edit.value.is_array() && !edit.value.is_object() {
                reset.insert(path.clone());
            }
            !rebound
        });
        self.edits.len() != count
    }

    pub fn discard_rebound_inputs(&mut self, templates: &BTreeMap<(&str, &str), &str>) -> bool {
        let before = self.edits.len();
        self.edits.retain(|_, edit| {
            edit.templates.iter().all(|owner| {
                templates
                    .get(&(owner.component.as_str(), owner.scope.as_str()))
                    .is_none_or(|current| *current == owner.path)
            })
        });
        self.edits.len() != before
    }

    // A row button can read a shared absolute field even when there is no
    // editor in the row. A surface-level confirmation can still read it.
    pub fn foreign_input(
        &self,
        path: &str,
        scopes: &[&str],
        confirmed: &Value,
        projected: &Value,
    ) -> bool {
        if scopes.is_empty() || self.edits.is_empty() {
            return false;
        }
        let foreign = |key: &str, edit: &Edit| {
            if self.inactive(key, edit, confirmed, |path| projected.pointer(path)) {
                return false;
            }
            // Reading the common list preserves each row's identity. A shared
            // field outside those rows would still be attributed to this button.
            // Scopes are stored from innermost to outermost. Compare
            // from the outside so shared absolute inner lists cannot
            // hide a different parent (including a different list).
            let owners: Vec<_> = edit.scopes().collect();
            owners
                .iter()
                .rev()
                .zip(scopes.iter().rev())
                .any(|(owner, reader)| {
                    owner != reader
                        && !(covers(path, reader) && covers(path, owner) && covers(owner, key))
                })
        };
        // A context may read a field, a member of it, or the whole form.
        std::iter::once(path)
            .chain(path.match_indices('/').map(|(end, _)| &path[..end]))
            .any(|key| self.edits.get(key).is_some_and(|edit| foreign(key, edit)))
            || self
                .edits
                .range(format!("{path}/")..)
                .take_while(|(key, _)| covers(path, key))
                .any(|(key, edit)| foreign(key, edit))
    }

    // A standalone edit can be constrained by a hidden row. Both server
    // patches and local replacements must consider every such owner.
    fn owner_rows(&self) -> impl Iterator<Item = &str> {
        self.edits
            .values()
            .flat_map(Edit::scopes)
            .chain(self.rules.keys().flat_map(Binding::scopes))
    }

    pub fn replaces_owner(&self, path: &str) -> bool {
        self.owner_rows().any(|owner| covers(path, owner))
            || self
                .collections
                .values()
                .flat_map(BTreeMap::keys)
                .flatten()
                .any(|source| covers(path, &source.scope))
    }

    pub fn discard_replaced_rows(
        &mut self,
        confirmed: &Value,
        parent: &str,
        replacement: &Value,
    ) -> Result<BTreeSet<String>, String> {
        let live = self.compose(confirmed.clone())?;
        if optional_equal(live.pointer(parent), Some(replacement)) {
            return Ok(BTreeSet::new());
        }
        // Appending a selection does not replace earlier rows. Keep their
        // presentation state even though callbacks get a new generation.
        let reset = match (
            live.pointer(parent).and_then(Value::as_array),
            replacement.as_array(),
        ) {
            (Some(old), Some(new)) => old
                .iter()
                .enumerate()
                .filter(|(i, row)| !optional_equal(Some(row), new.get(*i)))
                .map(|(i, _)| format!("{parent}/{i}"))
                .collect(),
            _ => BTreeSet::from([parent.to_owned()]),
        };
        let replaced = |row: &str| {
            covers(parent, row)
                && !optional_equal(live.pointer(row), replacement.pointer(&row[parent.len()..]))
        };
        self.edits.retain(|_, edit| !edit.scopes().any(replaced));
        self.rules.retain(|key, _| !key.scopes().any(replaced));
        self.retain_collections(|source, _| !replaced(&source.scope));
        Ok(reset)
    }

    pub fn discard_scopes(&mut self, parent: &str) {
        self.edits
            .retain(|_, edit| !edit.scopes().any(|owner| covers(parent, owner)));
        self.rules
            .retain(|key, _| !key.scopes().any(|scope| covers(parent, scope)));
    }

    fn retire_ambiguous_rows(&mut self, rows: &BTreeSet<String>, own_write: Option<&str>) {
        self.edits.retain(|key, edit| {
            own_write == Some(key.as_str())
                || !invalidated(rows, key) && !edit.scopes().any(|row| invalidated(rows, row))
        });
        self.rules.retain(|binding, _| {
            own_write == Some(binding.path.as_str())
                || !invalidated(rows, &binding.path)
                    && !binding.scopes().any(|row| invalidated(rows, row))
        });
        self.retire_collection_owners(rows);
    }

    // All paths can change which edits are visible, including a rollback
    // that restores an edit without removing it from the saved draft set.
    fn reconcile_projection<'a>(
        &mut self,
        confirmed: &Value,
        displayed: &Value,
        mounted: &DisplayedOwners<'_>,
        writes: impl IntoIterator<Item = &'a str>,
        maps: &BTreeSet<&'a str>,
        own_write: Option<&str>,
        reset: &mut BTreeSet<String>,
    ) -> Result<BTreeSet<String>, String> {
        let writes: BTreeSet<_> = writes.into_iter().collect();
        let arrays: BTreeSet<_> = writes
            .iter()
            .flat_map(|key| {
                affected_arrays(self, displayed, key, maps)
                    .into_iter()
                    .map(str::to_owned)
            })
            .collect();
        // A whole collection can mask every descendant ID. Inspect the
        // records on the actual input paths, including standalone bindings.
        let ids: BTreeSet<_> = mounted
            .targets
            .iter()
            .chain(&mounted.rows)
            .flat_map(|path| prefixes(path))
            .filter(|record| self.record_id(record))
            .map(|record| format!("{record}/id"))
            .chain(
                writes
                    .iter()
                    .filter(|path| path.ends_with("/id"))
                    .map(|path| path.to_string()),
            )
            .collect();
        let mut view_records = BTreeSet::new();
        loop {
            let projected = self.compose(confirmed.clone())?;
            for path in &ids {
                let old = id(displayed.pointer(path));
                let current = id(projected.pointer(path));
                if !optional_equal(old, current)
                    && let Some(change) = RecordChange::at(displayed, path, current.is_some())
                    && self.replaces_record(&change)
                {
                    view_records.insert(change.path);
                }
            }
            let ambiguous = ambiguous_rows(
                self,
                displayed,
                &projected,
                arrays.iter().map(String::as_str),
                maps,
            );
            // A scalar belongs to its displayed value, a vacancy to the
            // array position, and a named map row to its key.
            let indexed = |model: &Value, row: &str| {
                row.rsplit_once('/')
                    .is_some_and(|(parent, _)| model.pointer(parent).is_some_and(Value::is_array))
            };
            let changed_kind = |row: &str| indexed(displayed, row) != indexed(&projected, row);
            let replaced: BTreeSet<_> = self
                .owner_rows()
                .chain(mounted.rows.iter().copied())
                .filter(|row| {
                    let old = displayed.pointer(row);
                    changed_kind(row)
                        || (old.is_some_and(|v| !v.is_null()) || indexed(displayed, row))
                            && replaced_row_value(old, projected.pointer(row))
                })
                .map(str::to_owned)
                .collect();
            if ambiguous.is_empty() && replaced.is_empty() {
                break;
            }
            let count = self.edits.len();
            // A suspended value is still owned by its writer. Filling a
            // vacancy only retires external fields, never the child write.
            let loses = |key: &str, row: &str| {
                prefixes(row).any(|owner| {
                    replaced.contains(owner)
                        && (changed_kind(owner)
                            || !(key == owner
                                || (covers(owner, key)
                                    && displayed.pointer(owner).is_some_and(Value::is_null))))
                })
            };
            self.edits.retain(|key, edit| {
                own_write == Some(key.as_str()) || !edit.scopes().any(|row| loses(key, row))
            });
            self.rules
                .retain(|binding, _| !binding.scopes().any(|row| loses(&binding.path, row)));
            self.retire_collection_owners(&replaced);
            reset.extend(replaced);
            self.retire_ambiguous_rows(&ambiguous, own_write);
            reset.extend(ambiguous);
            if self.edits.len() == count {
                break;
            }
        }
        Ok(view_records)
    }

    pub fn settle_owners(
        &mut self,
        confirmed: &Value,
        prior_confirmed: &Value,
        prior: &Self,
        own_write: Option<&str>,
        reset: &mut BTreeSet<String>,
        mounted: &DisplayedOwners<'_>,
    ) -> Result<BTreeSet<String>, String> {
        let displayed = prior.compose(prior_confirmed.clone())?;
        let maps: BTreeSet<_> = prior
            .ownerships(std::iter::empty())
            .flat_map(|owner| owner.maps.iter().map(String::as_str))
            .chain(prior.collections.keys().map(String::as_str))
            .collect();
        let mut views = BTreeSet::new();
        loop {
            self.prune_scopes(confirmed, prior, reset, mounted.rows.iter().copied())?;
            let count = self.edits.len();
            views.extend(self.reconcile_projection(
                confirmed,
                &displayed,
                mounted,
                prior.edits.keys().map(String::as_str).chain(own_write),
                &maps,
                own_write,
                reset,
            )?);
            if self.edits.len() == count {
                return Ok(views);
            }
        }
    }

    pub fn edit(
        mut self,
        confirmed: &Value,
        path: &str,
        scope: &str,
        templates: Vec<Template>,
        value: &Value,
    ) -> Result<(Self, Invalidation), String> {
        let path = absolute("", path);
        for (key, entry) in &self.edits {
            if key != &path
                && (covers(&path, key) || covers(key, &path))
                && (entry.scope != scope || entry.templates != templates)
            {
                return Err("conflicting row for nested input".into());
            }
        }
        let change = self.local_record_change(confirmed, &path, value);
        // A write from a different row can disappear when that row is
        // replaced. Its temporary ID only owns edits made while it is shown.
        let record = change.as_ref().filter(|change| {
            scope.is_empty()
                || owning_rows(scope, &templates)
                    .any(|row| covers(row, &change.path) || covers(&change.path, row))
        });
        let before = self.compose(confirmed.clone())?;
        let maps: BTreeSet<_> = self
            .ownerships(std::iter::empty())
            .flat_map(|owner| owner.maps.iter().cloned())
            .collect();
        let vacancies: Vec<_> = self
            .vacancies_before(&before, &path)
            .map(str::to_owned)
            .collect();
        let mut visible =
            overlay_model(before.clone(), [(path.as_str(), value)]).map_err(|e| e.to_string())?;
        let filled = Self::filled_vacancies(vacancies.iter().map(String::as_str), &visible);
        let maps = maps.iter().map(String::as_str).collect();
        let ambiguous = ambiguous_rows(
            &self,
            &before,
            &visible,
            affected_arrays(&self, &before, &path, &maps),
            &maps,
        );
        let count = self.edits.len();
        let mut removed_other = false;
        self.edits.retain(|key, edit| {
            let retained = !covers(&path, key)
                && !(change.is_some() && edit.ownership.local_ids.contains(&path))
                && !invalidated(&ambiguous, key)
                && !edit.scopes().any(|row| invalidated(&ambiguous, row))
                && !edit.ownership.replaced_scopes(record, edit.scopes())
                && !edit.ownership.external_to_filled_row(key, &filled);
            if !retained && key != &path {
                removed_other = true;
            }
            retained
        });
        if self.edits.len() != count {
            visible = overlay_model(self.compose(confirmed.clone())?, [(path.as_str(), value)])
                .map_err(|e| e.to_string())?;
        }
        let ownership = self.field_ownership(confirmed, &before, scope, &templates, &path);
        let edit = Edit {
            value: value.clone(),
            scope: scope.to_owned(),
            templates,
            ownership,
        };
        self.remember(confirmed, path.clone(), edit);
        self.drop_redundant_branch(confirmed, &visible, &path);
        // Evaluate the final edit set. A child re-edit still touches its
        // enclosing picker, but replacing the entire binding retires its rule.
        self.rules = std::mem::take(&mut self.rules)
            .into_iter()
            .filter(|(binding, rule)| {
                !covers(&path, &binding.path)
                    && self.touches(&binding.path)
                    && !(change.is_some() && rule.ownership.local_ids.contains(&path))
                    && !invalidated(&ambiguous, &binding.path)
                    && !binding.scopes().any(|row| invalidated(&ambiguous, row))
                    && !rule.ownership.replaced_scopes(record, binding.scopes())
                    && !rule
                        .ownership
                        .external_to_filled_row(&binding.path, &filled)
            })
            .collect();
        let reset = filled.union(&ambiguous).cloned().collect();
        self.retire_collection_owners(&reset);
        let recheck_projection = change.is_some()
            || removed_other
            // An ancestor replacement can remove any descendant ID.
            || before.pointer(&path).is_some_and(|v| v.is_array() || v.is_object())
            || value.is_array() || value.is_object();
        if let Some(record) = &change {
            self.retain_collections(|source, maps| {
                !record.owns(&source.scope) || record.keeps_map(|path| maps.contains(path))
            });
        }
        self.check_size()?;
        Ok((
            self,
            Invalidation {
                paths: reset,
                record: record.cloned(),
                recheck_projection,
                ..Default::default()
            },
        ))
    }

    // A child can undo the last difference in a larger local write.
    fn drop_redundant_branch(&mut self, confirmed: &Value, visible: &Value, path: &str) {
        for (end, _) in path.match_indices('/') {
            let branch = &path[..end];
            if self.edits.contains_key(branch)
                && optional_equal(self.inherited(confirmed, branch), visible.pointer(branch))
            {
                self.edits.retain(|key, _| !covers(branch, key));
                break;
            }
        }
    }

    /// Apply a confirmed write before deciding which local controls survive.
    pub fn server<'a>(
        &'a self,
        before: &Value,
        after: &Value,
        body: &Value,
        mounted: &DisplayedOwners<'_>,
        local: impl Iterator<Item = &'a Ownership>,
    ) -> Result<(Self, Invalidation), String> {
        let path = absolute("", body["path"].as_str().unwrap_or("/"));
        let mut next = Self {
            collections: self.collections.clone(),
            retired_map_rows: self.retired_map_rows.clone(),
            ..Self::default()
        };
        let mut edited_maps = BTreeSet::new();
        let mut had_local_id = false;
        for ownership in self.ownerships(local) {
            edited_maps.extend(ownership.maps.iter().map(String::as_str));
            had_local_id |= ownership.local_ids.contains(&path);
        }
        let mut reset = ambiguous_rows(
            self,
            before,
            after,
            affected_arrays(self, before, &path, &edited_maps),
            &edited_maps,
        );
        let filled_vacancies = Self::filled_vacancies(self.vacancies_before(before, &path), after);
        if !path.is_empty() {
            next.vacant_rows = self.vacant_rows.clone();
        }
        let fills_row = |row: &str| {
            fills_named_row(
                before,
                row,
                &path,
                after.pointer(row).is_some_and(|value| !value.is_null()),
            )
        };
        let replaces_confirmed_row = |row: &str| {
            covers(row, &path)
                && (filled_vacancies.contains(row)
                    || (!fills_row(row)
                        && replaced_row_value(before.pointer(row), after.pointer(row))))
        };
        next.retire_collection_owners(&filled_vacancies);
        // A hidden list can outlive every editor. Keep its original map role
        // only while the confirmed IDs of its enclosing rows still match.
        next.retain_collections(|source, maps| {
            if source.scope.is_empty() {
                return true;
            }
            // An existing gap may own an input, but a newly vacant row cannot.
            if (covers(&path, &source.scope) || covers(&source.scope, &path))
                && before
                    .pointer(&source.scope)
                    .is_some_and(|row| !row.is_null())
                && after.pointer(&source.scope).is_none_or(Value::is_null)
            {
                return false;
            }
            prefixes(&source.scope).all(|record| {
                if reset.contains(record) {
                    return false;
                }
                if covers(&path, record) || covers(record, &path) {
                    let old = before.pointer(record);
                    let new = after.pointer(record);
                    let replaced = !fills_row(record)
                        && if record == source.scope {
                            if covers(record, &path) {
                                replaces_confirmed_row(record)
                            } else {
                                replaced_row_value(old, new)
                            }
                        } else {
                            old.is_some_and(Value::is_array) != new.is_some_and(Value::is_array)
                        };
                    if replaced {
                        return false;
                    }
                } else {
                    return true;
                }
                let key = format!("{record}/id");
                !Self::record_candidate(record)
                    || maps.contains(record)
                    || (record
                        .rsplit_once('/')
                        .is_some_and(|(parent, _)| maps.contains(parent))
                        && fills_row(record))
                    || optional_equal(id(before.pointer(&key)), id(after.pointer(&key)))
            })
        });
        if path.is_empty() {
            if !self.edits.is_empty() {
                next.prune_scopes(after, self, &mut reset, mounted.rows.iter().copied())?;
            }
            return Ok((
                next,
                Invalidation {
                    paths: BTreeSet::from([path]),
                    ..Default::default()
                },
            ));
        }
        let live = if self.edits.is_empty() {
            None
        } else {
            Some(self.compose(before.clone())?)
        };
        let local_rows = mounted
            .rows
            .iter()
            .copied()
            .filter(|row| replaces_confirmed_row(row))
            .map(str::to_owned)
            .collect();
        reset.extend(
            self.owner_rows()
                .filter(|row| {
                    replaces_confirmed_row(row)
                        && replaced_row_value(
                            live.as_ref()
                                .and_then(|v| v.pointer(row))
                                .or_else(|| before.pointer(row)),
                            after.pointer(row),
                        )
                })
                .map(str::to_owned),
        );
        let mut id_change = RecordChange::at(
            before,
            &path,
            after.pointer(&path).is_some_and(|value| !value.is_null()),
        );
        if let Some(change) = &mut id_change {
            change.confirmed_id = change.first_named_row
                && id(after.pointer(&path)).is_some()
                && live.as_ref().is_some_and(|model| {
                    optional_equal(id(model.pointer(&path)), id(after.pointer(&path)))
                });
        }
        let displayed_id_changed =
            id_change.is_some() && self.id_changed(before, &path, after.pointer(&path));
        let changed_record = id_change.as_ref().filter(|change| {
            // Confirming the original ID revokes callbacks captured while a
            // temporary ID was displayed, but preserves older record edits.
            !optional_equal(id(after.pointer(&path)), id(before.pointer(&path)))
                || (!before.pointer(&change.path).is_some_and(Value::is_object)
                    && displayed_id_changed)
        });
        let container = |v: &Value| v.is_object() || v.is_array();
        let parent = path.rsplit_once('/').unwrap().0;
        let removed_map_key = (self.collections.contains_key(parent)
            && before.pointer(parent).is_some_and(Value::is_object)
            && after.pointer(parent).is_some_and(Value::is_object)
            && before.pointer(&path).is_some()
            && after.pointer(&path).is_none()
            && next.remember_retired_map_row(&path))
        .then(|| path.clone());
        if before.pointer(&path).is_some_and(container)
            || live
                .as_ref()
                .and_then(|v| v.pointer(&path))
                .is_some_and(container)
            || container(&body["value"])
            || after.pointer(parent).is_some_and(Value::is_array)
            || self.collections.contains_key(parent)
            || edited_maps.contains(parent)
            || self.owner_rows().any(|owner| owner == path)
        {
            reset.insert(path.clone());
        }
        let revokes_identity = displayed_id_changed
            && id_change
                .as_ref()
                .is_some_and(|change| self.replaces_record(change) || had_local_id);
        let revokes_identity =
            revokes_identity || self.recreates_named_row(&path, |row| after.pointer(row).is_some());
        let mut view_records: BTreeSet<_> = id_change
            .as_ref()
            .filter(|change| displayed_id_changed && self.replaces_record(change))
            .map(|change| change.path.clone())
            .into_iter()
            .collect();
        let invalidation = |paths, view_records| Invalidation {
            paths,
            local_rows,
            record: changed_record.cloned(),
            revokes_identity,
            view_records,
            removed_map_key,
            ..Default::default()
        };
        let Some(live) = live else {
            return Ok((next, invalidation(reset, view_records)));
        };
        // The snapshot has already validated this write on the confirmed
        // model. Only deletions need the old containers to detect collapse.
        let deleting = body["value"].is_null();
        // A first write can infer a different container from a local sibling
        // (e.g. /profile/name versus /profile/0/name). Rebase the nearest
        // incompatible branch, including any edits owned by its old rows.
        let (mut patch_path, mut patch_value) = (path.as_str(), &body["value"]);
        if !deleting {
            for (end, _) in path.match_indices('/').skip(1) {
                let branch = &path[..end];
                if let (Some(local), Some(server)) = (live.pointer(branch), after.pointer(branch))
                    && container(local)
                    && container(server)
                    && local.is_array() != server.is_array()
                {
                    reset.insert(branch.to_owned());
                    (patch_path, patch_value) = (branch, server);
                    break;
                }
            }
        }
        let dependency = |owner: &Ownership| {
            (!changed_record.is_some_and(|change| owner.confirms(change))).then_some(path.as_str())
        };
        for (key, edit) in &self.edits {
            let affected = edit.ownership.affected(&path, changed_record);
            if edit.ownership.invalidated(
                key,
                edit.scopes(),
                dependency(&edit.ownership),
                affected,
                &reset,
            ) || edit
                .ownership
                .external_to_filled_row(key, &filled_vacancies)
            {
                continue;
            }
            let mut edit = edit.clone();
            edit.ownership.release_confirmed_id(changed_record);
            let confirmed = after.pointer(key);
            // Apply the patch to each edited ancestor separately. Copying
            // from the displayed model here would also confirm child drafts.
            if covers(key, patch_path) {
                // A local scalar, or a locally incompatible container, can
                // no longer own this branch after a confirmed child write.
                let suffix = &patch_path[key.len()..];
                if deleting {
                    // Deleting a missing server key also clears a local slot,
                    // without applying array-index rules to an unrelated key.
                    discard_local_row(&mut edit.value, suffix, confirmed);
                } else if container(&edit.value)
                    && let Ok(patched) = overlay_model(edit.value, [(suffix, patch_value)])
                {
                    edit.value = patched;
                } else {
                    continue;
                }
            }
            for row in reset.iter().map(String::as_str).chain([affected]) {
                if row != path && covers(key, row) {
                    let suffix = &row[key.len()..];
                    if let Some(value) = after.pointer(row) {
                        if let Some(slot) = edit.value.pointer_mut(suffix) {
                            slot.clone_from(value);
                        }
                    } else {
                        discard_local_row(&mut edit.value, suffix, confirmed);
                    }
                }
            }
            next.remember(after, key.clone(), edit);
        }
        if deleting
            || path
                .match_indices('/')
                .any(|(end, _)| next.edits.contains_key(&path[..end]))
        {
            let projected = next.compose(after.clone())?;
            next.drop_redundant_branch(after, &projected, &path);
            // A child confirmation can change the displayed row while its
            // parent edit remains pending.
            next.retain_collections(|source, _| {
                let row = source.scope.as_str();
                row.is_empty()
                    || (!covers(row, &path) && !covers(&path, row))
                    || !replaced_row_value(live.pointer(row), projected.pointer(row))
            });
            if deleting {
                for (end, _) in path.match_indices('/').skip(1) {
                    let parent = &path[..end];
                    if live.pointer(parent).is_some_and(container)
                        && !projected.pointer(parent).is_some_and(container)
                    {
                        reset.insert(parent.to_owned());
                        next.discard_scopes(parent);
                        break;
                    }
                }
            }
        }
        for (binding, rule) in &self.rules {
            let ownership = &rule.ownership;
            let affected = ownership.affected(&path, changed_record);
            if next.touches(&binding.path)
                && !ownership.invalidated(
                    &binding.path,
                    binding.scopes(),
                    dependency(ownership),
                    affected,
                    &reset,
                )
                && !ownership.external_to_filled_row(&binding.path, &filled_vacancies)
            {
                let mut retained = rule.clone();
                retained.ownership.release_confirmed_id(changed_record);
                next.rules.insert(binding.clone(), retained);
            }
        }
        let mut pruned_at = self.edits.len();
        let has_temporary_id = self.edits.iter().any(|(key, edit)| {
            key.ends_with("/id") || edit.value.is_object() || edit.value.is_array()
        });
        loop {
            if next.edits.len() < pruned_at {
                next.prune_scopes(after, self, &mut reset, mounted.rows.iter().copied())?;
                pruned_at = next.edits.len();
            }
            // An ID can reactivate an edit at another target without
            // adding or removing a key from the saved draft history.
            let writes: Vec<_> = self
                .edits
                .keys()
                .filter_map(|key| {
                    (has_temporary_id || !next.edits.contains_key(key)).then_some(key.as_str())
                })
                .collect();
            let count = next.edits.len();
            view_records.extend(next.reconcile_projection(
                after,
                &live,
                mounted,
                std::iter::once(path.as_str()).chain(writes),
                &edited_maps,
                None,
                &mut reset,
            )?);
            if next.edits.len() == count {
                break;
            }
        }
        next.check_size()?;
        Ok((next, invalidation(reset, view_records)))
    }

    // A row-scoped write may itself create another list. Every iteration
    // removes at least one unreachable owner, including collapsed null rows.
    pub fn prune_scopes<'a>(
        &mut self,
        confirmed: &Value,
        prior: &Self,
        reset: &mut BTreeSet<String>,
        mounted: impl Iterator<Item = &'a str>,
    ) -> Result<(), String> {
        loop {
            let projected = self.compose(confirmed.clone())?;
            let previous = self.edits.len();
            // If an edited collection disappears, the server row at
            // the same position may belong to a different selection.
            let removed: BTreeMap<_, _> = prior
                .edits
                .iter()
                .filter(|(key, _)| !self.edits.contains_key(*key))
                .map(|(key, edit)| (key.as_str(), &edit.value))
                .collect();
            let replaced = |owner: &str| {
                let current = projected.pointer(owner);
                current.is_none()
                    // A later array element can keep the index alive as null
                    // after the last edit that created this row disappears.
                    || (current.is_some_and(Value::is_null)
                        && removed.range(format!("{owner}/").as_str()..).next()
                            .is_some_and(|(key, _)| covers(owner, key)))
                    || prefixes(owner).any(|prefix| {
                            removed.get(prefix).is_some_and(|value| {
                                !optional_equal(value.pointer(&owner[prefix.len()..]), current)
                            })
                        })
            };
            // Recheck temporary identities after dependent edits disappear.
            let lost_identity = |ownership: &Ownership| {
                ownership
                    .local_ids
                    .iter()
                    .any(|path| prior.id_changed(confirmed, path, projected.pointer(path)))
            };
            self.rules.retain(|binding, rule| {
                !lost_identity(&rule.ownership) && !binding.scopes().any(replaced)
            });
            self.edits.retain(|_, edit| {
                if let Some(owner) = edit.scopes().find(|owner| replaced(owner)) {
                    reset.insert(owner.to_owned());
                    return false;
                }
                !lost_identity(&edit.ownership)
            });
            if self.edits.len() == previous {
                // A hidden list belongs to the displayed row, even when
                // rolling back a selection restores another non-null row.
                self.retain_collections(|source, _| !replaced(&source.scope));
                // Unbound controls can outlive the last bound draft.
                reset.extend(mounted.filter(|row| replaced(row)).map(str::to_owned));
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Panel, Surface};
    use serde_json::json;

    #[test]
    fn integer_and_float_identity_and_ambiguous_siblings_match_other_clients() {
        let before = json!({"id":1,"note":"initial"});
        let (drafts, _) = Drafts::default()
            .edit(&before, "/note", "", vec![], &json!("draft"))
            .unwrap();
        let after = json!({"id":1.0,"note":"initial"});
        let (next, reset) = drafts
            .server(
                &before,
                &after,
                &json!({"path":"/id","value":1.0}),
                &DisplayedOwners::default(),
                std::iter::empty(),
            )
            .unwrap();
        assert!(reset.paths.is_empty() && reset.record.is_none());
        assert_eq!(next.compose(after).unwrap()["note"], "draft");
        let rows = ambiguous_rows(
            &Drafts::default(),
            &json!({"a":[{"n":1},{"n":2}]}),
            &json!({"a":[{"n":1},{"n":1.0}]}),
            ["/a"],
            &BTreeSet::new(),
        );
        assert_eq!(rows, BTreeSet::from(["/a/0".into(), "/a/1".into()]));
    }

    #[test]
    fn discard_a_new_row_without_resetting_existing_rows() {
        // Only the confirmed null survives both dropped local positions.
        let mut rows = json!({"items":[null,"a","b"]});
        let confirmed = json!({"items":[null]});
        for row in ["/items/1", "/items/2"] {
            discard_local_row(&mut rows, row, Some(&confirmed));
        }
        assert_eq!(rows, confirmed);

        let before = json!({"items":[{"id":"A"}]});
        let edited = json!([{"id":"A","note":"edited"},{"id":"B"}]);
        let (drafts, _) = Drafts::default()
            .edit(&before, "/items", "", vec![], &edited)
            .unwrap();
        let (drafts, _) = drafts
            .server(
                &before,
                &before,
                &json!({"path":"/items/1/id","value":null}),
                &DisplayedOwners::default(),
                std::iter::empty(),
            )
            .unwrap();
        assert_eq!(
            drafts.compose(before).unwrap(),
            json!({"items":[edited[0]]})
        );
    }

    #[test]
    fn deleting_a_source_row_also_discards_transitive_absolute_writes() {
        let before = json!({"selection":"original"});
        let (drafts, _) = Drafts::default()
            .edit(&before, "/a/0/name", "", vec![], &json!("A"))
            .unwrap()
            .0
            .edit(&before, "/b/0/name", "/a/0", vec![], &json!("B"))
            .unwrap()
            .0
            .edit(&before, "/selection", "/b/0", vec![], &json!("edited"))
            .unwrap();
        let (next, _) = drafts
            .server(
                &before,
                &before,
                &json!({"path":"/a/0/name","value":null}),
                &DisplayedOwners::default(),
                std::iter::empty(),
            )
            .unwrap();
        assert!(next.is_empty());
    }

    #[test]
    fn removing_an_edited_collection_or_its_last_child_revokes_only_replaced_rows() {
        for (slot, path, value, replaced) in [
            (json!("Red"), "/choices", json!(["Blue"]), true),
            (json!(null), "/choices/0/name", json!("Blue"), true),
            (
                json!({"other":"kept"}),
                "/choices/0/name",
                json!("Blue"),
                false,
            ),
        ] {
            let before = json!({"groups":[{"id":"A"}],"choices":[slot],"selection":"base"});
            let (edits, _) = Drafts::default()
                .edit(&before, path, "/groups/0", vec![], &value)
                .unwrap()
                .0
                .edit(
                    &before,
                    "/selection",
                    "/choices/0",
                    vec![],
                    &json!("for Blue"),
                )
                .unwrap();
            let mut after = before.clone();
            after["groups"][0]["id"] = json!("B");
            let (next, reset) = edits
                .server(
                    &before,
                    &after,
                    &json!({"path":"/groups/0/id","value":"B"}),
                    &DisplayedOwners {
                        rows: vec!["/choices/0"],
                        ..Default::default()
                    },
                    std::iter::empty(),
                )
                .unwrap();
            assert_eq!(reset.paths.contains("/choices/0"), replaced);
            assert_eq!(next.is_empty(), replaced);
            let projected = next.compose(after).unwrap();
            assert_eq!(projected["choices"][0], slot);
            assert_eq!(
                projected["selection"],
                if replaced { "base" } else { "for Blue" }
            );
        }
    }

    #[test]
    fn shared_transitions_keep_server_replay_separate_from_live_edits() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/a2ui-v1/draft-state.json"
        ))
        .unwrap();
        for case in cases {
            let name = &case["name"];
            let mut panel = Panel::default();
            let path = case["inputPath"].as_str().unwrap_or("/");
            panel
                .apply(&json!({"version":"1.0","createSurface":{
                    "surfaceId":"main","catalogId":crate::BASIC_CATALOG,"dataModel":case["initial"],
                    "components":[
                      {"id":"root","component":"Button","child":"label","action":{"event":{
                          "name":"save","context":{"input":{"@path":path}}}}},
                      {"id":"label","component":"Text","text":"Save"}
                    ]
                }}))
                .unwrap();
            for step in case["steps"].as_array().unwrap() {
                if let Some(edit) = step.get("edit") {
                    // Some fixture writes (objects and deletion) have no Basic
                    // input widget. Inject those same edits before compilation.
                    let mut state = panel.handle.0.write().unwrap();
                    let surface = &state.surfaces["main"];
                    let (drafts, _) = surface
                        .drafts
                        .clone()
                        .edit(
                            surface.snapshot.data_model("main").unwrap(),
                            edit["path"].as_str().unwrap(),
                            "",
                            vec![],
                            &edit["value"],
                        )
                        .unwrap();
                    let next = Surface::compile(
                        surface.snapshot.clone(),
                        drafts,
                        surface.generation,
                        surface.generation,
                        surface.local.clone(),
                        &state.settings,
                    )
                    .unwrap();
                    state.surfaces.insert("main".into(), next);
                } else {
                    let body = &step["server"];
                    panel
                        .apply(&json!({"version":"1.0","updateDataModel":{
                            "surfaceId":"main","path":body["path"],"value":body["value"]
                        }}))
                        .unwrap();
                }
                {
                    let state = panel.handle.0.read().unwrap();
                    let surface = &state.surfaces["main"];
                    let replay = surface.snapshot.data_model("main").unwrap();
                    assert_eq!(replay, &step["confirmed"], "{name}");
                    let model = surface.drafts.compose(replay.clone()).unwrap();
                    assert_eq!(model, step["display"], "{name}");
                    if &model == replay {
                        assert!(surface.drafts.is_empty(), "{name}");
                    }
                }
                let action = panel.activate("main", "root");
                if step.get("blocked").is_some() {
                    assert!(action.is_err(), "{name}");
                } else {
                    assert_eq!(
                        action.unwrap().unwrap()["action"]["context"]["input"],
                        step["input"],
                        "{name}"
                    );
                }
            }
        }
    }
}
