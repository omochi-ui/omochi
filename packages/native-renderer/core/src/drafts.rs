//! Bound input edits are disjoint. A child write updates an edited parent
//! in place, and a parent replacement supersedes all earlier child writes.
use crate::expressions::absolute;
use omochi_ui::data_path::{json_equal, optional_equal, overlay_model};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(super) struct Drafts(BTreeMap<String, Edit>);

#[derive(Clone, serde::Serialize)]
struct Edit {
    // A confirmation page can replace the original input. Retain just its
    // validation expressions, evaluated against each new projection.
    component: String,
    constraints: Value,
    scope: String,
    value: Value,
}

pub(super) fn covers(parent: &str, path: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|s| s.starts_with('/'))
}

pub(super) fn invalidated(paths: &BTreeSet<String>, path: &str) -> bool {
    paths.contains(path)
        || path
            .match_indices('/')
            .any(|(end, _)| paths.contains(&path[..end]))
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

// A partial write can make two previously distinct anonymous rows identical.
// Do not keep either one's edits when their identities become ambiguous.
fn ambiguous_rows(before: &Value, after: &Value, path: &str) -> BTreeSet<String> {
    let mut ambiguous = BTreeSet::new();
    for (end, _) in path.match_indices('/').skip(1).chain([(path.len(), "")]) {
        let prefix = &path[..end];
        let Some((parent, index)) = prefix.rsplit_once('/') else {
            continue;
        };
        let Some(rows) = after.pointer(parent).and_then(Value::as_array) else {
            continue;
        };
        let Some(row) = after.pointer(prefix).filter(|v| v.is_object()) else {
            continue;
        };
        if id(row.get("id")).is_some() || optional_equal(before.pointer(prefix), Some(row)) {
            continue;
        }
        for (i, sibling) in rows.iter().enumerate() {
            if json_equal(row, sibling) && index != i.to_string() {
                ambiguous.insert(prefix.to_owned());
                ambiguous.insert(format!("{parent}/{i}"));
            }
        }
    }
    ambiguous
}

// Keep unrelated members of an edited parent when the server removes
// the identity of a row created only by that parent. Never shift siblings.
fn discard_local_row(model: &mut Value, row: &str) {
    let Some((parent, key)) = row.rsplit_once('/') else {
        return;
    };
    match model.pointer_mut(parent) {
        Some(Value::Array(rows)) => {
            if let Ok(index) = key.parse::<usize>() {
                if index + 1 == rows.len() {
                    rows.pop();
                } else if let Some(entry) = rows.get_mut(index) {
                    *entry = Value::Null;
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
        self.0.is_empty()
    }

    pub fn touches(&self, path: &str) -> bool {
        self.0.contains_key(path)
            || path
                .match_indices('/')
                .any(|(end, _)| self.0.contains_key(&path[..end]))
            || self
                .0
                .range(format!("{path}/")..)
                .next()
                .is_some_and(|(k, _)| covers(path, k))
    }

    pub fn revalidate(
        &mut self,
        defs: &std::collections::HashMap<String, crate::schema::ViewProps>,
        model: Option<&Value>,
        settings: &crate::Settings,
    ) -> Result<BTreeSet<String>, String> {
        let mut invalid = BTreeSet::new();
        let mut budget = Budget(MAX_DRAFT_BYTES);
        for (path, edit) in &mut self.0 {
            if let Some(def) = defs.get(&edit.component) {
                let wire = &def.fields;
                if matches!(
                    wire["component"].as_str(),
                    Some("ChoicePicker" | "DateTimeInput" | "Slider")
                ) && wire["value"]["path"]
                    .as_str()
                    .is_some_and(|p| absolute(&edit.scope, p) == *path)
                {
                    // Many rows may reference the same definition. Charge its
                    // retained fields before cloning them for this row.
                    let fields: BTreeMap<_, _> = [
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
                    .filter_map(|key| wire.get(key).map(|v| (key, v)))
                    .collect();
                    serde_json::to_writer(&mut budget, &fields).map_err(|e| e.to_string())?;
                    edit.constraints = Value::Object(
                        fields
                            .into_iter()
                            .map(|(k, v)| (k.to_owned(), v.clone()))
                            .collect(),
                    );
                }
            }
            let Some(fields) = edit.constraints.as_object() else {
                continue;
            };
            let ctx = crate::expressions::Context {
                index: edit
                    .scope
                    .rsplit_once('/')
                    .and_then(|(_, i)| i.parse().ok()),
                reads: None,
                model,
                scope: &edit.scope,
                settings,
            };
            let props = Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), ctx.property(value)))
                    .collect(),
            );
            let kind = props["component"].as_str().unwrap();
            if !crate::inputs::accepts(kind, &props, &edit.value) {
                invalid.insert(path.clone());
            }
        }
        self.check_size()?;
        Ok(invalid)
    }

    pub fn compose(&self, confirmed: Value) -> Result<Value, String> {
        if self.0.is_empty() {
            return Ok(confirmed);
        }
        overlay_model(
            confirmed,
            self.0.iter().map(|(p, e)| (p.as_str(), &e.value)),
        )
        .map_err(|e| e.to_string())
    }

    fn remember(&mut self, confirmed: &Value, path: String, edit: Edit) {
        if optional_equal(
            confirmed.pointer(&path),
            (!edit.value.is_null()).then_some(&edit.value),
        ) {
            self.0.remove(&path);
        } else {
            self.0.insert(path, edit);
        }
    }

    fn check_size(&self) -> Result<(), String> {
        if self.0.len() > 10_000 {
            return Err("too many active inputs".into());
        }
        serde_json::to_writer(Budget(MAX_DRAFT_BYTES), &self.0).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn discard_scopes(&mut self, parent: &str) {
        self.0.retain(|_, edit| !covers(parent, &edit.scope));
    }

    pub fn edit(
        mut self,
        confirmed: &Value,
        path: &str,
        scope: &str,
        component: &str,
        value: &Value,
    ) -> Result<Self, String> {
        let path = absolute("", path);
        let mut target = path.clone();
        for (key, entry) in &self.0 {
            if covers(&path, key) || covers(key, &path) {
                if entry.scope != scope {
                    return Err("conflicting row for nested input".into());
                }
                if covers(key, &path) {
                    target.clone_from(key);
                }
            }
        }
        let visible = overlay_model(self.compose(confirmed.clone())?, [(path.as_str(), value)])
            .map_err(|e| e.to_string())?;
        let mut edit = if target == path {
            Edit {
                value: Value::Null,
                scope: scope.to_owned(),
                component: component.to_owned(),
                constraints: Value::Null,
            }
        } else {
            self.0.remove(&target).unwrap()
        };
        edit.value = visible.pointer(&target).cloned().unwrap_or_default();
        self.0.retain(|key, _| !covers(&path, key));
        self.remember(confirmed, target, edit);
        self.check_size()?;
        Ok(self)
    }

    /// Return the candidate and the scopes whose mounted callbacks expire.
    pub fn server(
        &self,
        before: &Value,
        after: &Value,
        body: &Value,
    ) -> Result<(Self, BTreeSet<String>), String> {
        let path = absolute("", body["path"].as_str().unwrap_or("/"));
        if path.is_empty() {
            return Ok((Self::default(), BTreeSet::from([path])));
        }
        let live = if self.0.is_empty() {
            None
        } else {
            Some(self.compose(before.clone())?)
        };
        let mut reset = ambiguous_rows(before, after, &path);
        if let Some(record) = path.strip_suffix("/id") {
            let new = id(after.pointer(&path));
            if !optional_equal(new, id(before.pointer(&path)))
                || live
                    .as_ref()
                    .is_some_and(|model| !optional_equal(new, id(model.pointer(&path))))
            {
                reset.insert(record.into());
            }
        }
        let container = |v: &Value| v.is_object() || v.is_array();
        let parent = path.rsplit_once('/').unwrap().0;
        if before.pointer(&path).is_some_and(container)
            || live
                .as_ref()
                .and_then(|v| v.pointer(&path))
                .is_some_and(container)
            || container(&body["value"])
            || after.pointer(parent).is_some_and(Value::is_array)
        {
            reset.insert(path.clone());
        }
        let Some(live) = live else {
            return Ok((Self::default(), reset));
        };
        // The original server path must be valid on both models.
        let mut visible =
            overlay_model(live, [(path.as_str(), &body["value"])]).map_err(|e| e.to_string())?;
        // Replace whole records even when a larger edited list owns the row.
        for row in &reset {
            if row == &path {
                continue;
            }
            if let Some(value) = after.pointer(row) {
                if let Some(slot) = visible.pointer_mut(row) {
                    slot.clone_from(value);
                }
            } else {
                discard_local_row(&mut visible, row);
            }
        }
        let mut next = Self::default();
        for (key, edit) in &self.0 {
            if covers(&path, key) || invalidated(&reset, key) || invalidated(&reset, &edit.scope) {
                continue;
            }
            let value = visible.pointer(key).cloned().unwrap_or_default();
            next.remember(
                after,
                key.clone(),
                Edit {
                    value,
                    scope: edit.scope.clone(),
                    component: edit.component.clone(),
                    constraints: edit.constraints.clone(),
                },
            );
        }
        if body["value"].is_null() {
            let projected = next.compose(after.clone())?;
            for (end, _) in path.match_indices('/').skip(1) {
                let parent = &path[..end];
                if visible.pointer(parent).is_some_and(container)
                    && !projected.pointer(parent).is_some_and(container)
                {
                    reset.insert(parent.to_owned());
                    next.discard_scopes(parent);
                    break;
                }
            }
        }
        if next.0.len() < self.0.len() {
            next.prune_scopes(after, &mut reset)?;
        }
        next.check_size()?;
        Ok((next, reset))
    }

    // A row-scoped write may itself create another list. Every iteration
    // removes at least one unreachable owner, including collapsed null rows.
    pub fn prune_scopes(
        &mut self,
        confirmed: &Value,
        reset: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        while self.0.values().any(|e| !e.scope.is_empty()) {
            let projected = self.compose(confirmed.clone())?;
            let previous = self.0.len();
            self.0.retain(|_, edit| {
                if projected.pointer(&edit.scope).is_none() {
                    reset.insert(edit.scope.clone());
                    return false;
                }
                true
            });
            if self.0.len() == previous {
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
        let drafts = Drafts::default()
            .edit(&before, "/note", "", "", &json!("draft"))
            .unwrap();
        let after = json!({"id":1.0,"note":"initial"});
        let (next, reset) = drafts
            .server(&before, &after, &json!({"path":"/id","value":1.0}))
            .unwrap();
        assert!(reset.is_empty());
        assert_eq!(next.compose(after).unwrap()["note"], "draft");
        let rows = ambiguous_rows(
            &json!({"a":[{"n":1},{"n":2}]}),
            &json!({"a":[{"n":1},{"n":1.0}]}),
            "/a/1/n",
        );
        assert_eq!(rows, BTreeSet::from(["/a/0".into(), "/a/1".into()]));
    }

    #[test]
    fn discard_a_new_row_without_resetting_existing_rows() {
        let before = json!({"items":[{"id":"A"}]});
        let edited = json!([{"id":"A","note":"edited"},{"id":"B"}]);
        let drafts = Drafts::default()
            .edit(&before, "/items", "", "", &edited)
            .unwrap();
        let (drafts, _) = drafts
            .server(
                &before,
                &before,
                &json!({"path":"/items/1/id","value":null}),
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
        let drafts = Drafts::default()
            .edit(&before, "/a/0/name", "", "a", &json!("A"))
            .unwrap()
            .edit(&before, "/b/0/name", "/a/0", "b", &json!("B"))
            .unwrap()
            .edit(&before, "/selection", "/b/0", "c", &json!("edited"))
            .unwrap();
        let (next, _) = drafts
            .server(&before, &before, &json!({"path":"/a/0/name","value":null}))
            .unwrap();
        assert!(next.is_empty());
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
                    let drafts = surface
                        .drafts
                        .clone()
                        .edit(
                            surface.snapshot.data_model("main").unwrap(),
                            edit["path"].as_str().unwrap(),
                            "",
                            "",
                            &edit["value"],
                        )
                        .unwrap();
                    let next = Surface::compile(
                        surface.snapshot.clone(),
                        drafts,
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
                        assert!(surface.drafts.0.is_empty(), "{name}");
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
