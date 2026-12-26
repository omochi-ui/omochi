//! Bound input edits are disjoint. A child write updates an edited parent
//! in place, and a parent replacement supersedes all earlier child writes.
use crate::expressions::absolute;
use omochi_ui::data_path::overlay_model;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(super) struct Drafts(BTreeMap<String, Edit>);

#[derive(Clone, serde::Serialize)]
struct Edit {
    scope: String,
    value: Value,
}

fn covers(parent: &str, path: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|s| s.starts_with('/'))
}

fn invalidated(paths: &BTreeSet<String>, path: &str) -> bool {
    paths.contains(path)
        || path
            .match_indices('/')
            .any(|(end, _)| paths.contains(&path[..end]))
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
        if id(row.get("id")).is_some() || before.pointer(prefix) == Some(row) {
            continue;
        }
        for (i, sibling) in rows.iter().enumerate() {
            if row == sibling && index != i.to_string() {
                ambiguous.insert(prefix.to_owned());
                ambiguous.insert(format!("{parent}/{i}"));
            }
        }
    }
    ambiguous
}

impl Drafts {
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
        if confirmed.pointer(&path) == (!edit.value.is_null()).then_some(&edit.value) {
            self.0.remove(&path);
        } else {
            self.0.insert(path, edit);
        }
    }

    fn bounded(self) -> Result<Self, String> {
        if self.0.len() > 10_000 {
            return Err("too many active inputs".into());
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
        serde_json::to_writer(Budget(4 * 1024 * 1024), &self.0).map_err(|e| e.to_string())?;
        Ok(self)
    }

    pub fn edit(
        &self,
        confirmed: &Value,
        path: &str,
        scope: &str,
        value: &Value,
    ) -> Result<Self, String> {
        let path = absolute("", path);
        let mut target = path.clone();
        let mut next = self.clone();
        for (key, entry) in &self.0 {
            if covers(&path, key) || covers(key, &path) {
                if entry.scope != scope {
                    return Err("conflicting row for nested input".into());
                }
                if covers(&path, key) {
                    next.0.remove(key);
                } else {
                    target.clone_from(key);
                }
            }
        }
        let visible = overlay_model(self.compose(confirmed.clone())?, [(path.as_str(), value)])
            .map_err(|e| e.to_string())?;
        next.remember(
            confirmed,
            target.clone(),
            Edit {
                value: visible.pointer(&target).cloned().unwrap_or_default(),
                scope: scope.to_owned(),
            },
        );
        next.bounded()
    }

    /// Compute a candidate and whether callbacks may have changed owners.
    pub fn server(
        &self,
        before: &Value,
        after: &Value,
        body: &Value,
    ) -> Result<(Self, bool), String> {
        let path = absolute("", body["path"].as_str().unwrap_or("/"));
        if path.is_empty() {
            return Ok((Self::default(), true));
        }
        let container = |v: &Value| v.is_object() || v.is_array();
        let replaced = before.pointer(&path).is_some_and(container) || container(&body["value"]);
        let mut invalid = ambiguous_rows(before, after, &path);
        if self.0.is_empty() {
            let changed_id =
                path.ends_with("/id") && id(before.pointer(&path)) != id(after.pointer(&path));
            return Ok((
                Self::default(),
                replaced || changed_id || !invalid.is_empty(),
            ));
        }
        let live = self.compose(before.clone())?;
        let owner = path.strip_suffix("/id").filter(|_| {
            let new = id(after.pointer(&path));
            new != id(before.pointer(&path)) || new != id(live.pointer(&path))
        });
        let remount = replaced || owner.is_some() || !invalid.is_empty();
        // The original server path must be valid on both models.
        let mut visible =
            overlay_model(live, [(path.as_str(), &body["value"])]).map_err(|e| e.to_string())?;
        if let Some(record) = owner {
            invalid.insert(record.into());
        }
        // Replace whole records even when a larger edited list owns the row.
        for row in &invalid {
            if let (Some(slot), Some(value)) = (visible.pointer_mut(row), after.pointer(row)) {
                slot.clone_from(value);
            }
        }
        invalid.insert(path.clone());
        let mut next = Self::default();
        for (key, edit) in &self.0 {
            if invalidated(&invalid, key)
                || invalidated(&invalid, &edit.scope)
                || owner.is_some_and(|row| covers(key, row) && after.pointer(row).is_none())
            {
                continue;
            }
            let value = visible.pointer(key).cloned().unwrap_or_default();
            next.remember(
                after,
                key.clone(),
                Edit {
                    value,
                    scope: edit.scope.clone(),
                },
            );
        }
        Ok((next.bounded()?, remount))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omochi_ui::A2uiSnapshot;
    use serde_json::json;

    #[test]
    fn shared_transitions_keep_server_replay_separate_from_live_edits() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/a2ui-v1/draft-state.json"
        ))
        .unwrap();
        for case in cases {
            let name = &case["name"];
            let mut snapshot = A2uiSnapshot::new();
            snapshot
                .apply(&json!({"version":"1.0","createSurface":{
                    "surfaceId":"main","catalogId":crate::BASIC_CATALOG,"dataModel":case["initial"]
                }}))
                .unwrap();
            let mut drafts = Drafts::default();
            for step in case["steps"].as_array().unwrap() {
                let before = snapshot.data_model("main").unwrap().clone();
                if let Some(edit) = step.get("edit") {
                    drafts = drafts
                        .edit(&before, edit["path"].as_str().unwrap(), "", &edit["value"])
                        .unwrap();
                } else {
                    let body = &step["server"];
                    snapshot
                        .apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":body["path"],"value":body["value"]}}))
                        .unwrap();
                    drafts = drafts
                        .server(&before, snapshot.data_model("main").unwrap(), body)
                        .unwrap()
                        .0;
                }
                let replay = snapshot.data_model("main").unwrap();
                assert_eq!(replay, &step["confirmed"], "{name}");
                let model = drafts.compose(replay.clone()).unwrap();
                assert_eq!(model, step["display"], "{name}");
                let path = case["inputPath"].as_str().unwrap_or("");
                assert_eq!(model.pointer(path), step.get("input"), "{name}");
                if &model == replay {
                    assert!(drafts.0.is_empty(), "{name}");
                }
            }
        }
    }
}
