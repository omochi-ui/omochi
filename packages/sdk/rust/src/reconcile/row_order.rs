//! Plan anonymous row updates without transient collisions.
use super::{Change, row_id};
use crate::{Error, Result};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

struct Operation {
    index: usize,
    keys: Vec<String>,
    nested: Vec<NestedArray>,
}

struct NestedArray {
    relative: String,
    path: String,
    index: usize,
}

impl NestedArray {
    // Reordering an outer row must preserve the edits in each child array.
    fn collision(&self, before: &Value, after: &Value, protected: &BTreeSet<String>) -> bool {
        let Some(rows) = after.pointer(&self.relative).and_then(Value::as_array) else {
            return false;
        };
        let row = &rows[self.index];
        if !anonymous(row)
            || before
                .pointer(&self.relative)
                .and_then(|a| a.get(self.index))
                == Some(row)
        {
            return false;
        }
        let kept = protected.contains(&format!("{}/{}", self.path, self.index));
        rows.iter().enumerate().any(|(i, other)| {
            i != self.index
                && row == other
                && (kept || protected.contains(&format!("{}/{i}", self.path)))
        })
    }
}

// Match the SDK's JSON equality for integer and floating representations.
fn normalize(value: &mut Value) {
    match value {
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap();
            if f.fract() == 0.0 {
                if let Some(integer) = serde_json::Number::from_i128(f as i128) {
                    *n = integer;
                }
            }
        }
        Value::Object(map) => map.values_mut().for_each(normalize),
        Value::Array(array) => array.iter_mut().for_each(normalize),
        _ => {}
    }
}

fn anonymous(value: &Value) -> bool {
    value.is_object() && row_id(value).is_none()
}

// A numeric key cannot create a missing object. Its non-numeric sibling
// must have run first.
fn apply(row: &Value, op: &Operation, change: &Change) -> Option<Value> {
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

struct Plan<'a> {
    rows: Vec<Value>,
    protected: Vec<bool>,
    paths: &'a BTreeSet<String>,
    active: Vec<usize>,
    occupied: HashMap<Value, (usize, usize)>,
    changes: &'a [Change],
    ops: Vec<Operation>,
    done: Vec<bool>,
    order: Vec<usize>,
}

#[derive(Default)]
struct Waiting {
    by_identity: HashMap<Value, Vec<usize>>,
    by_row: HashMap<usize, Vec<usize>>,
}

impl Plan<'_> {
    fn register(&mut self, index: usize) {
        let row = &self.rows[index];
        if anonymous(row) {
            let counts = self.occupied.entry(row.clone()).or_default();
            counts.0 += 1;
            counts.1 += usize::from(self.protected[index]);
        }
    }
    fn replace(&mut self, index: usize, row: Value) -> Value {
        let prior = std::mem::replace(&mut self.rows[index], row);
        if anonymous(&prior) {
            let counts = self.occupied.get_mut(&prior).unwrap();
            counts.0 -= 1;
            counts.1 -= usize::from(self.protected[index]);
            if counts.0 == 0 {
                self.occupied.remove(&prior);
            }
        }
        self.register(index);
        prior
    }
    fn advance(&mut self, i: usize, waiting: Option<&mut Waiting>) -> Option<Value> {
        let op = &self.ops[i];
        let index = op.index;
        let Some(value) = apply(&self.rows[index], op, &self.changes[i]).filter(|value| {
            !op.nested
                .iter()
                .any(|array| array.collision(&self.rows[index], value, self.paths))
        }) else {
            if let Some(queue) = waiting {
                queue.by_row.entry(index).or_default().push(i);
            }
            return None;
        };
        if value != self.rows[index]
            && self
                .occupied
                .get(&value)
                .is_some_and(|(_, kept)| self.protected[index] || *kept > 0)
        {
            if let Some(queue) = waiting {
                queue.by_identity.entry(value).or_default().push(i);
            }
            return None;
        }
        self.done[i] = true;
        self.order.push(i);
        Some(self.replace(index, value))
    }
    // Retry writes on the same row and those waiting for its old identity.
    // Limit total work rather than the length of a dependency chain.
    fn schedule(&mut self) -> Waiting {
        let mut waiting = Waiting::default();
        let mut queue: std::collections::VecDeque<_> = self
            .active
            .iter()
            .copied()
            .filter(|&i| !self.done[i])
            .collect();
        for _ in 0..self.active.len() * 32 {
            let Some(i) = queue.pop_front() else { break };
            if let Some(old) = self.advance(i, Some(&mut waiting)) {
                if let Some(ready) = waiting.by_row.remove(&self.ops[i].index) {
                    queue.extend(ready);
                }
                if let Some(ready) = waiting.by_identity.remove(&old) {
                    queue.extend(ready);
                }
            }
        }
        waiting
    }

    fn retry_conflicts(&mut self, waiting: Waiting, before: &[Value]) {
        // Backtrack only over blocked rows and the rows holding their targets.
        let blocked: HashSet<_> = self
            .active
            .iter()
            .filter(|&&i| !self.done[i])
            .map(|&i| self.ops[i].index)
            .collect();
        let conflict: Vec<_> = self
            .active
            .iter()
            .copied()
            .filter(|&i| {
                let index = self.ops[i].index;
                blocked.contains(&index) || waiting.by_identity.contains_key(&self.rows[index])
            })
            .collect();
        if conflict.len() > 10 {
            return;
        }
        let mut restored = HashSet::new();
        for i in std::mem::take(&mut self.order) {
            self.done[i] = false;
            let index = self.ops[i].index;
            if restored.insert(index) {
                let mut row = before[index].clone();
                normalize(&mut row);
                self.replace(index, row);
            }
        }
        let group = std::mem::replace(&mut self.active, conflict);
        let found = self.search(0, &mut HashSet::new()) || {
            // A non-conflicting row can release an identity needed by
            // the search. Try those writes first as well.
            let others = group
                .iter()
                .copied()
                .filter(|i| !self.active.contains(i))
                .collect();
            let conflict = std::mem::replace(&mut self.active, others);
            self.schedule();
            self.active = conflict;
            self.search(0, &mut HashSet::new())
        };
        self.active = group;
        if found {
            self.schedule();
        }
    }

    // Disjoint leaves make the model depend only on the completed subset.
    fn search(&mut self, mask: u16, failed: &mut HashSet<u16>) -> bool {
        if mask.count_ones() as usize == self.active.len() {
            return true;
        }
        if failed.contains(&mask) {
            return false;
        }
        for bit in 0..self.active.len() {
            let i = self.active[bit];
            if self.done[i] {
                continue;
            }
            if let Some(old) = self.advance(i, None) {
                if self.search(mask | (1 << bit), failed) {
                    return true;
                }
                self.done[i] = false;
                self.order.pop();
                self.replace(self.ops[i].index, old);
            }
        }
        failed.insert(mask);
        false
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
    for op in ops {
        let index = op.index;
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
    let mut start = 0;
    while start < ops.len() {
        let index = ops[start].index;
        let mut end = start + 1;
        while end < ops.len() && ops[end].index == index {
            end += 1;
        }
        if !fixed[index] {
            groups
                .entry(signatures[&index].clone())
                .or_default()
                .extend(start..end);
        }
        start = end;
    }
    groups.into_values().collect()
}

pub(super) fn order_rows(
    before: &[Value],
    after: &[Value],
    path: &str,
    protected: &BTreeSet<String>,
    changes: Vec<Change>,
) -> Result<Vec<Change>> {
    if changes.is_empty() || before.len() < 2 {
        return Ok(changes);
    }
    let mut rows = before.to_vec();
    rows.iter_mut().for_each(normalize);
    // Stable identified rows cannot collide here. Keep their validated
    // inner order without counting them towards the search budget.
    let mut fixed: Vec<_> = rows.iter().map(|row| row_id(row).is_some()).collect();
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
        ops.push(Operation {
            index,
            keys,
            nested,
        });
    }
    let groups = collision_groups(&rows, after, &ops, &fixed);
    if groups.is_empty() {
        return Ok(changes);
    }
    let mut plan = Plan {
        rows,
        paths: protected,
        active: Vec::new(),
        protected: (0..before.len())
            .map(|i| protected.contains(&format!("{path}/{i}")))
            .collect(),
        occupied: HashMap::new(),
        changes: &changes,
        ops,
        done: vec![false; changes.len()],
        order: Vec::new(),
    };
    for i in 0..before.len() {
        plan.register(i);
    }
    let mut order: Vec<_> = (0..changes.len()).map(|i| (i, i)).collect();
    for group in groups {
        plan.order.clear();
        plan.active = group;
        if plan.active.len() <= 10 {
            plan.search(0, &mut HashSet::new());
        } else {
            let waiting = plan.schedule();
            if plan.order.len() != plan.active.len() {
                plan.retry_conflicts(waiting, before);
            }
        }
        if plan.order.len() != plan.active.len() {
            return Err(Error::Declaration(
                "ambiguous intermediate array rows".into(),
            ));
        }
        // A stable sort by the greatest prerequisite index merges the
        // available group heads in declaration order.
        let mut rank = 0;
        for (&slot, &op) in plan.active.iter().zip(&plan.order) {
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
