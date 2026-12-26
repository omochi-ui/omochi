//! Plan anonymous row updates without transient collisions.
use super::{Change, row_id};
use crate::{Error, Result};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

struct Operation {
    index: usize,
    keys: Vec<String>,
    dependency: Option<usize>,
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
        if op.dependency.is_some_and(|previous| !self.done[previous]) {
            return None;
        }
        let index = op.index;
        let value = apply(&self.rows[index], op, &self.changes[i])?;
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
        if self.order.len() == self.changes.len() {
            return true;
        }
        if failed.contains(&mask) {
            return false;
        }
        for i in 0..self.changes.len() {
            if self.done[i] {
                continue;
            }
            if let Some(old) = self.advance(i) {
                if self.search(mask | (1 << i), failed) {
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
    let mut last_nested = HashMap::new();
    let mut ops = Vec::new();
    for (i, change) in changes.iter().enumerate() {
        let mut parts = change.path[path.len() + 1..].split('/');
        let index = parts.next().unwrap().parse::<usize>().unwrap();
        let keys: Vec<String> = parts
            .map(|part| part.replace("~1", "/").replace("~0", "~"))
            .collect();
        let mut dependency = None;
        let mut row = &rows[index];
        // Preserve the order already validated for a nested array.
        for (at, key) in keys.iter().enumerate() {
            if row.is_array() {
                dependency = last_nested.insert((index, keys[..at].to_vec()), i);
                break;
            }
            let Some(next) = row.get(key) else {
                break;
            };
            row = next;
        }
        ops.push(Operation {
            index,
            keys,
            dependency,
        });
    }
    let mut plan = Plan {
        rows,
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
    if changes.len() <= 10 {
        plan.search(0, &mut HashSet::new());
    } else {
        // Bound retries on long lists. A reverse sweep handles a shift.
        let mut pending: Vec<_> = (0..changes.len()).collect();
        for _ in 0..32 {
            let len = pending.len();
            pending.retain(|&i| plan.advance(i).is_none());
            if pending.is_empty() || pending.len() == len {
                break;
            }
            pending.reverse();
        }
    }
    if plan.order.len() != changes.len() {
        return Err(Error::Declaration(
            "ambiguous intermediate array rows".into(),
        ));
    }
    let order = plan.order;
    let mut changes: Vec<_> = changes.into_iter().map(Some).collect();
    Ok(order
        .into_iter()
        .map(|i| changes[i].take().unwrap())
        .collect())
}
