//! Plan anonymous row updates without transient collisions.
pub(super) const AMBIGUOUS_ROWS: &str = "ambiguous intermediate array rows";

use super::{Change, InputProtection, row_id};
use crate::data_path::normalize_json_numbers as normalize;
use crate::{Error, Result};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

const SEARCH_BUDGET: usize = 100_000;

struct Operation {
    index: usize,
    keys: Vec<String>,
    nested: Vec<NestedArray>,
    initial_ids: Vec<String>,
}

struct NestedArray {
    relative: String,
    path: String,
    index: usize,
}

impl NestedArray {
    // Reordering an outer row must preserve the edits in each child array.
    fn collision(&self, before: &Value, after: &Value, protection: &InputProtection) -> bool {
        let Some(rows) = after.pointer(&self.relative).and_then(Value::as_array) else {
            return false;
        };
        let row = &rows[self.index];
        if !row.is_object()
            || before
                .pointer(&self.relative)
                .and_then(|a| a.get(self.index))
                == Some(row)
        {
            return false;
        }
        let child = format!("{}/{}", self.path, self.index);
        let kept = protection.parents.contains(&child);
        let maps = &protection.collections;
        let anonymous = maps.contains(&child) || row_id(row).is_none();
        rows.iter().enumerate().any(|(i, other)| {
            if i == self.index || row != other {
                return false;
            }
            let sibling = format!("{}/{i}", self.path);
            let mut group = Occupants::default();
            group.add(
                protection.parents.contains(&sibling),
                maps.contains(&sibling),
            );
            group.conflicts(anonymous, kept)
        })
    }
}

// A record can also collide with a map sibling carrying the same id key.
struct RowKinds {
    mapped: Vec<bool>,
    map_ids: HashSet<Value>,
}

impl RowKinds {
    fn stable(&self, row: &Value) -> bool {
        row_id(row).is_some_and(|id| !self.map_ids.contains(id))
    }
}

// A numeric key cannot create a missing object. Its non-numeric sibling
// must have run first.
fn apply(row: &Value, op: &Operation, change: &Change) -> Option<Value> {
    if op.initial_ids.iter().any(|id| row.pointer(id).is_none()) {
        return None;
    }
    let mut result = row.clone();
    let mut node = &mut result;
    for (at, key) in op.keys.iter().enumerate() {
        if node.is_null() {
            if crate::snapshot::is_array_index(key) {
                return None;
            }
            *node = Value::Object(Default::default());
        }
        if let Value::Array(array) = node {
            node = array.get_mut(key.parse::<usize>().ok()?)?;
        } else {
            let object = node.as_object_mut()?;
            if at + 1 == op.keys.len() && change.value.is_none() {
                object.remove(key);
                return Some(result);
            }
            node = object.entry(key.clone()).or_insert(Value::Null);
        }
    }
    *node = change.value.clone()?;
    normalize(node);
    Some(result)
}

// Keep collision queries constant-time even when many unprotected rows
// share a value. Identified records need only check the map subset.
#[derive(Default)]
struct Occupants {
    total: usize,
    protected: usize,
    maps: usize,
    protected_maps: usize,
}

impl Occupants {
    fn add(&mut self, protected: bool, mapped: bool) {
        self.total += 1;
        self.protected += usize::from(protected);
        if mapped {
            self.maps += 1;
            self.protected_maps += usize::from(protected);
        }
    }
    fn conflicts(&self, anonymous: bool, protected: bool) -> bool {
        match (anonymous, protected) {
            (true, true) => self.total > 0,
            (true, false) => self.protected > 0,
            (false, true) => self.maps > 0,
            (false, false) => self.protected_maps > 0,
        }
    }
}

struct Plan<'a> {
    rows: Vec<Value>,
    protected: Vec<bool>,
    protection: &'a InputProtection,
    kinds: RowKinds,
    occupied: HashMap<Value, Occupants>,
    changes: &'a [Change],
    ops: Vec<Operation>,
    remaining: usize,
}

#[derive(Default)]
struct Waiting {
    by_identity: HashMap<Value, usize>,
    by_row: HashMap<usize, usize>,
}

impl Waiting {
    fn defer(&mut self, index: usize, target: Option<Value>, pos: usize) {
        let earliest = |p: &mut usize| *p = pos.min(*p);
        self.by_row.entry(index).and_modify(earliest).or_insert(pos);
        if let Some(key) = target {
            self.by_identity
                .entry(key)
                .and_modify(earliest)
                .or_insert(pos);
        }
    }
}

impl Plan<'_> {
    fn register(&mut self, index: usize) {
        let row = &self.rows[index];
        if row.is_object() && !self.kinds.stable(row) {
            let group = self.occupied.entry(row.clone()).or_default();
            group.add(self.protected[index], self.kinds.mapped[index]);
        }
    }
    fn replace(&mut self, index: usize, row: Value) -> Value {
        let prior = std::mem::replace(&mut self.rows[index], row);
        if let Some(group) = self.occupied.get_mut(&prior) {
            group.total -= 1;
            group.protected -= usize::from(self.protected[index]);
            if self.kinds.mapped[index] {
                group.maps -= 1;
                group.protected_maps -= usize::from(self.protected[index]);
            }
            if group.total == 0 {
                self.occupied.remove(&prior);
            }
        }
        self.register(index);
        prior
    }
    fn collides(&self, index: usize, value: &Value) -> bool {
        let anonymous = self.kinds.mapped[index] || row_id(value).is_none();
        self.occupied
            .get(value)
            .is_some_and(|group| group.conflicts(anonymous, self.protected[index]))
    }
    fn schedule(
        &mut self,
        active: &[usize],
        before: &[Value],
        targets: usize,
    ) -> Result<Vec<usize>> {
        let mut waiting = Waiting::default();
        // Disjoint writes commute. Memoize the completed set, not its order.
        let mut done = vec![false; active.len()];
        let mut failed = HashSet::new();
        let mut space = SEARCH_BUDGET;
        // Suffix length identifies its start. Never retain the completed prefix.
        fn state(done: &[bool]) -> &[bool] {
            &done[done.iter().position(|&b| !b).unwrap_or(done.len())..]
        }
        let mut order: Vec<usize> = Vec::new();
        let (mut cursor, mut retry, mut searching) = (0, false, false);
        let mut pending = targets;
        while pending != 0 {
            if cursor < active.len() {
                let pos = cursor;
                cursor += 1;
                if done[pos] {
                    continue;
                }
                if searching {
                    self.remaining = self.remaining.checked_sub(1).ok_or_else(|| {
                        Error::Declaration("row ordering work limit exceeded".into())
                    })?;
                }
                let i = active[pos];
                let op = &self.ops[i];
                let index = op.index;
                let Some(value) = apply(&self.rows[index], op, &self.changes[i]).filter(|value| {
                    !op.nested
                        .iter()
                        .any(|array| array.collision(&self.rows[index], value, self.protection))
                }) else {
                    waiting.defer(index, None, pos);
                    continue;
                };
                if value != self.rows[index] && self.collides(index, &value) {
                    waiting.defer(index, Some(value), pos);
                    continue;
                }
                done[pos] = true;
                if !failed.is_empty() && failed.contains(state(&done)) {
                    done[pos] = false;
                    retry = true;
                    continue;
                }
                // Wake the earliest operation depending on this row or its old identity.
                let old = self.replace(index, value);
                order.push(pos);
                pending -= usize::from(pos < targets);
                cursor = cursor
                    .min(waiting.by_row.remove(&index).unwrap_or(cursor))
                    .min(waiting.by_identity.remove(&old).unwrap_or(cursor));
                if retry {
                    cursor = 0;
                    retry = false;
                }
                continue;
            }

            // A deadlock depends only on blocked rows and the holders of their
            // targets. Jump back to the last such choice. If alternatives were
            // exhausted, resume at the preceding choice.
            // Bound the cache in flags. A full cache only costs more probes.
            let memo = state(&done);
            if memo.len() <= space && failed.insert(memo.to_vec()) {
                space -= memo.len();
            }
            let mut restore = HashSet::new();
            loop {
                let Some(pos) = order.pop() else {
                    return Err(Error::Declaration(AMBIGUOUS_ROWS.into()));
                };
                done[pos] = false;
                pending += usize::from(pos < targets);
                let index = self.ops[active[pos]].index;
                restore.insert(index);
                if retry
                    || waiting.by_row.contains_key(&index)
                    || waiting.by_identity.contains_key(&self.rows[index])
                {
                    cursor = pos + 1;
                    break;
                }
            }
            retry = true;
            searching = true;
            waiting = Waiting::default();
            // Keep the prefix without retaining an entire row per column write.
            for &index in &restore {
                let mut row = before[index].clone();
                normalize(&mut row);
                self.replace(index, row);
            }
            for &pos in &order {
                let i = active[pos];
                let op = &self.ops[i];
                if restore.contains(&op.index) {
                    let value = apply(&self.rows[op.index], op, &self.changes[i])
                        .expect("validated prefix");
                    self.replace(op.index, value);
                }
            }
        }
        Ok(order.into_iter().map(|pos| active[pos]).collect())
    }
}

// Split only containers with writes below them. Intern each segment
// under its parent so escaped keys and nested paths remain distinct.
#[derive(Default)]
struct Columns {
    children: HashMap<(usize, String), usize>,
    branches: HashSet<usize>,
    labels: HashMap<(usize, Value), usize>,
}

impl Columns {
    fn child(&mut self, parent: usize, key: String) -> usize {
        let next = self.children.len() + 1;
        *self.children.entry((parent, key)).or_insert(next)
    }

    fn collect(&mut self, column: usize, value: &Value, cells: &mut HashMap<usize, usize>) {
        let mut token = match value {
            Value::Object(fields) if self.branches.contains(&column) => {
                for (key, item) in fields {
                    let child = self.child(column, key.clone());
                    self.collect(child, item, cells);
                }
                Value::Object(Default::default())
            }
            Value::Array(items) if self.branches.contains(&column) => {
                for (i, item) in items.iter().enumerate() {
                    let child = self.child(column, i.to_string());
                    self.collect(child, item, cells);
                }
                Value::Array(Vec::new())
            }
            item => item.clone(),
        };
        normalize(&mut token);
        let next = self.labels.len() + 1;
        let label = *self.labels.entry((column, token)).or_insert(next);
        cells.insert(column, label);
    }
}

fn collision_groups(
    rows: &[Value],
    after: &[Value],
    ops: &[Operation],
    fixed: &[bool],
    include_stationary: bool,
) -> Vec<Vec<usize>> {
    let mut columns = Columns::default();
    for op in ops {
        if fixed[op.index] {
            continue;
        }
        let mut column = 0;
        for key in &op.keys {
            columns.branches.insert(column);
            column = columns.child(column, key.clone());
        }
    }
    // Disjoint writes leave each path at either its old or new value.
    // Connecting those values gives a signature invariant at every step.
    let mut links = vec![Vec::new()]; // Label zero denotes absence, not null.
    let mut signatures = HashMap::new();
    let candidates = (0..rows.len())
        .take(if include_stationary { rows.len() } else { 0 })
        .chain(ops.iter().map(|op| op.index));
    for index in candidates {
        if fixed[index] || signatures.contains_key(&index) {
            continue;
        }
        let mut left = HashMap::new();
        let mut right = HashMap::new();
        columns.collect(0, &rows[index], &mut left);
        columns.collect(0, &after[index], &mut right);
        links.resize_with(columns.labels.len() + 1, Vec::new);
        let mut connect = |old: usize, new: usize| {
            if old != new {
                links[old].push(new);
                links[new].push(old);
            }
        };
        for (&column, &old) in &left {
            connect(old, right.remove(&column).unwrap_or(0));
        }
        for new in right.into_values() {
            connect(0, new);
        }
        signatures.insert(index, left.into_values().collect::<Vec<_>>());
    }
    let mut classes = vec![usize::MAX; links.len()];
    for first in 0..links.len() {
        if classes[first] != usize::MAX {
            continue;
        }
        let mut pending = vec![first];
        while let Some(current) = pending.pop() {
            if classes[current] == usize::MAX {
                classes[current] = first;
                pending.extend(&links[current]);
            }
        }
    }

    // Omit the component containing absence for both present and missing keys.
    let mut groups: HashMap<Vec<usize>, Vec<usize>> = HashMap::new();
    for signature in signatures.values_mut() {
        for label in signature.iter_mut() {
            *label = classes[*label];
        }
        signature.retain(|&label| label != 0);
        signature.sort_unstable();
    }
    let mut counts = HashMap::new();
    if include_stationary {
        for signature in signatures.values() {
            *counts.entry(signature).or_insert(0usize) += 1;
        }
    }
    let mut start = 0;
    while start < ops.len() {
        let index = ops[start].index;
        let mut end = start + 1;
        while end < ops.len() && ops[end].index == index {
            end += 1;
        }
        if !fixed[index] && (!include_stationary || counts[&signatures[&index]] > 1) {
            groups
                .entry(signatures[&index].clone())
                .or_default()
                .extend(start..end);
        }
        start = end;
    }
    groups.into_values().collect()
}

pub(super) fn possible_collision_rows(
    before: &[Value],
    after: &[Value],
    updates: Vec<(usize, Vec<String>)>,
    candidates: &BTreeSet<usize>,
) -> BTreeSet<usize> {
    let mut ops: Vec<_> = updates
        .into_iter()
        .filter(|(index, _)| candidates.contains(index))
        .map(|(index, keys)| Operation {
            index,
            keys,
            nested: Vec::new(),
            initial_ids: Vec::new(),
        })
        .collect();
    ops.sort_by_key(|op| op.index);
    let fixed: Vec<_> = (0..before.len())
        .map(|i| !candidates.contains(&i))
        .collect();
    collision_groups(before, after, &ops, &fixed, true)
        .into_iter()
        .flatten()
        .map(|op| ops[op].index)
        .collect()
}

pub(super) fn order_rows(
    before: &[Value],
    after: &[Value],
    path: &str,
    protection: &mut InputProtection,
    changes: Vec<Change>,
) -> Result<Vec<Change>> {
    if changes.is_empty() || before.len() < 2 {
        return Ok(changes);
    }
    let mut rows = before.to_vec();
    rows.iter_mut().for_each(normalize);
    // Stable identified rows cannot collide here. Keep their validated
    // inner order without counting them towards the search budget.
    let mut kinds = RowKinds {
        mapped: Vec::with_capacity(rows.len()),
        map_ids: HashSet::new(),
    };
    for (i, row) in rows.iter().enumerate() {
        let mapped = protection.collections.contains(&format!("{path}/{i}"));
        kinds.mapped.push(mapped);
        if mapped {
            for mut id in [row, &after[i]].into_iter().filter_map(row_id).cloned() {
                normalize(&mut id);
                kinds.map_ids.insert(id);
            }
        }
    }
    let mut fixed: Vec<_> = rows.iter().map(|row| kinds.stable(row)).collect();
    let initial_ids: HashSet<_> = changes
        .iter()
        .filter_map(|change| {
            let row = change.path.strip_suffix("/id")?;
            let (parent, _) = row.rsplit_once('/')?;
            let model_at = |key: &str| {
                let relative = key.strip_prefix(path)?.strip_prefix('/')?;
                let (index, rest) = relative.split_once('/').unwrap_or((relative, ""));
                let item = rows.get(index.parse::<usize>().ok()?)?;
                if rest.is_empty() {
                    Some(item)
                } else {
                    item.pointer(&format!("/{rest}"))
                }
            };
            (protection.collections.contains(parent)
                && model_at(parent).is_some_and(Value::is_object)
                && model_at(row).is_some_and(Value::is_null)
                && change
                    .value
                    .as_ref()
                    .is_some_and(|v| v.is_string() || v.is_number()))
            .then_some(change.path.as_str())
        })
        .collect();
    let mut ops = Vec::new();
    for change in &changes {
        let mut parts = change.path[path.len() + 1..].split('/');
        let index = parts.next().unwrap().parse::<usize>().unwrap();
        let mut keys = Vec::new();
        let mut nested = Vec::new();
        let base = path.len() + 1 + index.to_string().len();
        let mut end = base;
        let mut current = Some(&rows[index]);
        for part in parts {
            let key = part.replace("~1", "/").replace("~0", "~");
            current = match current {
                Some(Value::Array(children)) => {
                    let child = key.parse::<usize>().unwrap();
                    nested.push(NestedArray {
                        relative: change.path[base..end].to_owned(),
                        path: change.path[..end].to_owned(),
                        index: child,
                    });
                    children.get(child)
                }
                child => child.and_then(|v| v.get(&key)),
            };
            keys.push(key);
            end += 1 + part.len();
        }
        if keys.is_empty() || keys == ["id"] {
            fixed[index] = false;
        }
        let dependencies = change
            .path
            .match_indices('/')
            .filter(|(at, _)| *at > base)
            .map(|(at, _)| format!("{}/id", &change.path[..at]))
            .filter(|id| id != &change.path && initial_ids.contains(id.as_str()))
            .map(|id| id[base..].to_owned())
            .collect();
        ops.push(Operation {
            index,
            keys,
            nested,
            initial_ids: dependencies,
        });
    }
    let groups = collision_groups(&rows, after, &ops, &fixed, false);
    if groups.is_empty() {
        return Ok(changes);
    }
    let mut plan = Plan {
        rows,
        protection,
        kinds,
        protected: (0..before.len())
            .map(|i| protection.parents.contains(&format!("{path}/{i}")))
            .collect(),
        occupied: HashMap::new(),
        changes: &changes,
        ops,
        // Only speculative probes after deadlock spend this budget.
        remaining: SEARCH_BUDGET,
    };
    // Reordering cannot solve a collision in the final state. Only
    // collisions involving a changed row matter.
    // A release prefix need not reach the final model with the old map roles.
    let changed: BTreeSet<_> = if protection.prerequisites.is_some() {
        BTreeSet::new()
    } else {
        plan.ops.iter().map(|op| op.index).collect()
    };
    for i in 0..before.len() {
        if !changed.contains(&i) {
            plan.register(i);
        }
    }
    for &i in &changed {
        let mut row = after[i].clone();
        normalize(&mut row);
        if plan.collides(i, &row) {
            return Err(Error::Declaration(AMBIGUOUS_ROWS.into()));
        }
        plan.rows[i] = row;
        plan.register(i);
    }
    for i in changed {
        let mut row = before[i].clone();
        normalize(&mut row);
        plan.replace(i, row);
    }
    if let Some(required) = &protection.prerequisites {
        // Prefer releases. Other writes may unblock them but can also
        // require the new roles, so stop after reaching the last release.
        let mut prefix = Vec::new();
        for mut group in groups {
            group.sort_by_key(|&i| !required.contains(&changes[i].path));
            let targets = group.partition_point(|&i| required.contains(&changes[i].path));
            if targets > 0 {
                prefix.extend(plan.schedule(&group, before, targets)?);
            }
        }
        let required = protection.prerequisites.as_mut().unwrap();
        for i in prefix {
            required.extend(super::prefixes(&changes[i].path).map(str::to_owned));
        }
        return Ok(changes);
    }
    let mut order: Vec<_> = (0..changes.len()).map(|i| (i, i)).collect();
    for group in groups {
        let scheduled = plan.schedule(&group, before, group.len())?;
        // A stable sort by the greatest prerequisite index merges the
        // available group heads in declaration order.
        let mut rank = 0;
        for (&slot, &op) in group.iter().zip(&scheduled) {
            rank = rank.max(op);
            order[slot] = (rank, op);
        }
    }
    order.sort_by_key(|&(rank, _)| rank);
    let mut changes: Vec<_> = changes.into_iter().map(Some).collect();
    Ok(order
        .into_iter()
        .map(|(_, i)| changes[i].take().unwrap())
        .collect())
}
