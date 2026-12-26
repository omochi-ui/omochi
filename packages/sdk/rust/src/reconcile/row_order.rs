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
    fn advance(&mut self, i: usize) -> Option<Value> {
        let op = &self.ops[i];
        let index = op.index;
        let value = apply(&self.rows[index], op, &self.changes[i])?;
        if op
            .nested
            .iter()
            .any(|array| array.collision(&self.rows[index], &value, self.paths))
        {
            return None;
        }
        if value != self.rows[index]
            && self
                .occupied
                .get(&value)
                .is_some_and(|(_, kept)| self.protected[index] || *kept > 0)
        {
            return None;
        }
        self.done[i] = true;
        self.order.push(i);
        Some(self.replace(index, value))
    }
    // Disjoint leaves make the model depend only on the completed subset.
    fn search(&mut self, mask: u16, failed: &mut HashSet<u16>) -> bool {
        if self.order.len() == self.active.len() {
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
            if let Some(old) = self.advance(i) {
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

// In each column, connect old and new values. Each row stays in the
// same component after any subset of writes. Omit columns that can
// appear or disappear.
fn collision_groups(
    rows: &[Value],
    changes: &[Change],
    ops: &[Operation],
    fixed: &[bool],
) -> Vec<Vec<usize>> {
    // Nested writes may change contents in stages or create an object
    // from null. Still distinguish containers from scalars in that column.
    let nested: HashSet<_> = ops
        .iter()
        .filter(|op| !fixed[op.index] && op.keys.len() > 1)
        .map(|op| op.keys[0].as_str())
        .collect();
    let object = Value::Object(Default::default());
    let array = Value::Array(Vec::new());
    fn label_value<'a>(
        value: &'a Value,
        nested: bool,
        object: &'a Value,
        array: &'a Value,
    ) -> &'a Value {
        match value {
            Value::Null | Value::Object(_) if nested => object,
            Value::Array(_) if nested => array,
            _ => value,
        }
    }
    let mut columns: HashMap<&str, HashMap<Value, Vec<Value>>> = HashMap::new();
    let mut ignored = HashSet::new();
    for (op, change) in ops.iter().zip(changes) {
        if fixed[op.index] {
            continue;
        }
        let Some(key) = op.keys.first() else {
            return vec![(0..ops.len()).filter(|&i| !fixed[ops[i].index]).collect()];
        };
        let Some(old) = rows[op.index].get(key) else {
            ignored.insert(key);
            continue;
        };
        if op.keys.len() > 1 {
            continue;
        }
        let Some(new) = &change.value else {
            ignored.insert(key);
            continue;
        };
        let container = nested.contains(key.as_str());
        let old = label_value(old, container, &object, &array);
        let mut new = label_value(new, container, &object, &array).clone();
        normalize(&mut new);
        let links = columns.entry(key).or_default();
        links.entry(old.clone()).or_default().push(new.clone());
        links.entry(new).or_default().push(old.clone());
    }
    // Use small labels, so a large value never gets copied into every row.
    let mut classes = HashMap::new();
    for (&key, links) in &columns {
        for first in links.keys() {
            let label = classes.len();
            let mut pending = vec![first];
            while let Some(current) = pending.pop() {
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    classes.entry((key, current))
                {
                    entry.insert(label);
                    pending.extend(&links[current]);
                }
            }
        }
    }
    let mut groups: HashMap<Vec<usize>, Vec<usize>> = HashMap::new();
    let mut start = 0;
    while start < ops.len() {
        let index = ops[start].index;
        let mut end = start + 1;
        while end < ops.len() && ops[end].index == index {
            end += 1;
        }
        if !fixed[index] {
            let mut stable = Vec::new();
            if let Some(row) = rows[index].as_object() {
                for (key, value) in row {
                    if !ignored.contains(key) {
                        let value =
                            label_value(value, nested.contains(key.as_str()), &object, &array);
                        let label = classes.len();
                        stable.push(*classes.entry((key.as_str(), value)).or_insert(label));
                    }
                }
            }
            stable.sort_unstable();
            groups.entry(stable).or_default().extend(start..end);
        }
        start = end;
    }
    groups.into_values().collect()
}

pub(super) fn order_rows(
    before: &[Value],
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
    let groups = collision_groups(&rows, &changes, &ops, &fixed);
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
            // Bound retries on long lists. A reverse sweep handles a shift.
            let mut pending = plan.active.clone();
            for _ in 0..32 {
                let len = pending.len();
                pending.retain(|&i| plan.advance(i).is_none());
                if pending.is_empty() || pending.len() == len {
                    break;
                }
                pending.reverse();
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
