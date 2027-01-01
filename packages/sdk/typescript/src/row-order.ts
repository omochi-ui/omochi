import {
  canonicalRow as canonical,
  isArrayIndex,
} from '@omochi-ui/core/browser';
import { DeclarationError } from './errors.js';
import type { JsonObject, JsonValue } from './types.js';

export const AMBIGUOUS_ROWS = 'ambiguous intermediate array rows';

// JSON represents a missing array slot as null, unlike an out-of-bounds read.
export function arrayItem(rows: JsonValue[], index: number): JsonValue {
  return Object.hasOwn(rows, index) ? rows[index]! : null;
}

type Protection = {
  parents: ReadonlySet<string>;
  collections: ReadonlySet<string>;
  prerequisites?: Set<string>;
};

type Change = { path: string; value?: JsonValue };
export function rowId(value: JsonValue | undefined, mapped = false) {
  if (mapped) return;
  const id =
    value && typeof value === 'object' && !Array.isArray(value)
      ? value.id
      : undefined;
  return typeof id === 'string' || typeof id === 'number' ? id : undefined;
}

// Equal siblings are ambiguous only if a draft is at risk and one
// side lacks a record ID. Apply the same rule at every array depth.
function conflicts(
  protection: Protection,
  path: string,
  other: string,
  value: JsonValue,
) {
  const { parents, collections } = protection;
  return (
    (parents.has(path) || parents.has(other)) &&
    (rowId(value, collections.has(path)) === undefined ||
      collections.has(other))
  );
}

// Copy just the updated branch. A numeric key cannot create a missing
// object: that operation must wait for its non-numeric sibling.
function apply(
  row: JsonValue | undefined,
  keys: string[],
  at: number,
  change: Change,
  path: string,
  protection: Protection,
): JsonValue | undefined {
  if (at === keys.length) return change.value;
  const key = keys[at]!;
  if (row == null && isArrayIndex(key)) return;
  const result: JsonObject | JsonValue[] = Array.isArray(row)
    ? row.slice()
    : { ...(row as JsonObject) };
  const fields = result as JsonObject;
  if (at + 1 === keys.length && change.value === undefined) delete fields[key];
  else {
    const child = path + '/' + key.replaceAll('~', '~0').replaceAll('/', '~1');
    const next = apply(fields[key], keys, at + 1, change, child, protection);
    if (next === undefined) return;
    // Reordering the outer row must also preserve each inner draft.
    if (Array.isArray(row)) {
      if (next && typeof next === 'object' && !Array.isArray(next)) {
        const id = canonical(next);
        if (
          id !== canonical(row[Number(key)]!) &&
          row.some((sibling, i) => {
            const other = path + '/' + i;
            return (
              i !== Number(key) &&
              conflicts(protection, child, other, next) &&
              canonical(sibling) === id
            );
          })
        )
          return;
      }
    }
    fields[key] = next;
  }
  return result;
}

// Split only containers with writes below them. Intern each segment
// under its parent so escaped keys and nested paths remain distinct.
function collisionGroups(
  rows: JsonValue[],
  after: JsonValue[],
  ops: { index: number; keys: string[] }[],
  fixed: boolean[],
  includeStationary = false,
) {
  const children = new Map<string, number>();
  const branches = new Set<number>();
  function child(parent: number, key: string) {
    const edge = parent + '/' + key;
    const id = children.get(edge) ?? children.size + 1;
    children.set(edge, id);
    return id;
  }
  for (const { index, keys } of ops) {
    if (fixed[index]) continue;
    let column = 0;
    for (const key of keys) {
      branches.add(column);
      column = child(column, key);
    }
  }
  const labels = new Map<string, number>();
  const links: number[][] = [[]]; // Label zero denotes absence, not null.
  function collect(
    column: number,
    value: JsonValue,
    cells: Map<number, number>,
  ) {
    if (branches.has(column) && value && typeof value === 'object') {
      if (Array.isArray(value)) {
        for (let i = 0; i < value.length; i++)
          collect(child(column, String(i)), arrayItem(value, i), cells);
        value = [];
      } else {
        for (const [key, item] of Object.entries(value))
          collect(child(column, key), item, cells);
        value = {};
      }
    }
    const token = column + '/' + canonical(value);
    let label = labels.get(token);
    if (label === undefined) {
      label = links.length;
      links.push([]);
      labels.set(token, label);
    }
    cells.set(column, label);
  }

  // Disjoint writes leave each path at either its old or new value.
  // Connecting those values gives a signature invariant at every step.
  const signatures = new Map<number, number[]>();
  const indices = includeStationary
    ? rows.keys()
    : ops.map(({ index }) => index);
  for (const index of indices) {
    if (fixed[index] || signatures.has(index)) continue;
    const left = new Map<number, number>();
    const right = new Map<number, number>();
    collect(0, rows[index]!, left);
    collect(0, after[index]!, right);
    signatures.set(index, [...left.values()]);
    for (const column of new Set([...left.keys(), ...right.keys()])) {
      const old = left.get(column) ?? 0;
      const next = right.get(column) ?? 0;
      if (old !== next) {
        links[old]!.push(next);
        links[next]!.push(old);
      }
    }
  }

  const classes = links.map(() => -1);
  for (let first = 0; first < links.length; first++) {
    if (classes[first] !== -1) continue;
    const pending = [first];
    while (pending.length) {
      const current = pending.pop()!;
      if (classes[current] !== -1) continue;
      classes[current] = first;
      for (const next of links[current]!) pending.push(next);
    }
  }

  // Omit the component containing absence for both present and missing keys.
  const groups = new Map<string, number[]>();
  const byRow = new Map<number, number[]>();
  const counts = new Map<number[], number>();
  for (const [index, values] of signatures) {
    const signature = values
      .map((v) => classes[v]!)
      .filter(Boolean)
      .sort((a, b) => a - b)
      .join(',');
    const group = groups.get(signature) ?? [];
    groups.set(signature, group);
    byRow.set(index, group);
    counts.set(group, (counts.get(group) ?? 0) + 1);
  }
  ops.forEach(({ index }, i) => byRow.get(index)?.push(i));
  return [...groups.values()].filter(
    (group) => !includeStationary || counts.get(group)! > 1,
  );
}

export function possibleCollisionRows(
  before: JsonValue[],
  after: JsonValue[],
  ops: { index: number; keys: string[] }[],
  candidates: Set<number>,
) {
  const groups = collisionGroups(
    before,
    after,
    ops,
    before.map((_, index) => !candidates.has(index)),
    true,
  );
  return new Set(groups.flatMap((group) => group.map((op) => ops[op]!.index)));
}

// All operations affect disjoint leaves. A subset of completed operations
// determines the same model regardless of the order that led to it.
function modelAt(value: JsonValue | undefined, relative: string) {
  for (const encoded of relative.split('/').slice(1)) {
    const key = encoded.replaceAll('~1', '/').replaceAll('~0', '~');
    if (Array.isArray(value)) value = value[Number(key)];
    else if (value && typeof value === 'object' && Object.hasOwn(value, key))
      value = value[key];
    else return undefined;
  }
  return value;
}

export function orderRows(
  before: JsonValue[],
  after: JsonValue[],
  path: string,
  protection: Protection,
  changes: Change[],
): Change[] {
  if (!changes.length || before.length < 2) return changes;
  const paths = before.map((_, i) => path + '/' + i);
  const mapped = paths.map((key) => protection.collections.has(key));
  // A record can also collide with a map sibling carrying the same id key.
  const mapIds = new Set(
    mapped.flatMap((map, i) =>
      map ? [rowId(before[i]), rowId(after[i])] : [],
    ),
  );
  function stable(row: JsonValue) {
    const id = rowId(row);
    return id !== undefined && !mapIds.has(id);
  }
  function identity(row: JsonValue) {
    if (row && typeof row === 'object' && !Array.isArray(row) && !stable(row))
      return canonical(row);
  }
  const occupied = new Map<string, Set<number>>();
  const rows = before.slice();
  function put(index: number, row: JsonValue) {
    rows[index] = row;
    const key = identity(row);
    if (key === undefined) return;
    const group = occupied.get(key) ?? new Set<number>();
    group.add(index);
    occupied.set(key, group);
  }
  // Stable identified rows cannot collide here. Keep their validated
  // inner order.
  const fixed = before.map(stable);
  const initialIds = new Set<string>();
  for (const { path: write, value } of changes) {
    if (
      !write.endsWith('/id') ||
      (typeof value !== 'string' && typeof value !== 'number')
    )
      continue;
    const row = write.slice(0, -3);
    const parent = row.slice(0, row.lastIndexOf('/'));
    if (!protection.collections.has(parent)) continue;
    const parentValue = modelAt(before, parent.slice(path.length));
    if (
      parentValue &&
      typeof parentValue === 'object' &&
      !Array.isArray(parentValue) &&
      modelAt(before, row.slice(path.length)) === null
    )
      initialIds.add(write);
  }
  const ops = changes.map((change) => {
    const fields = change.path.slice(path.length + 1).split('/');
    const index = Number(fields.shift());
    const keys = fields.map((k) =>
      k.replaceAll('~1', '/').replaceAll('~0', '~'),
    );
    if (!keys.length || (keys.length === 1 && keys[0] === 'id'))
      fixed[index] = false;
    return { index, keys };
  });
  const required = protection.prerequisites;
  function remove(index: number) {
    const key = identity(rows[index]!);
    if (key === undefined) return;
    const group = occupied.get(key)!;
    group.delete(index);
    if (!group.size) occupied.delete(key);
  }
  function collides(index: number, key: string | undefined, row: JsonValue) {
    if (key === undefined) return false;
    const group = occupied.get(key);
    if (!group || group.has(index)) return false;
    for (const j of group)
      if (conflicts(protection, paths[index]!, paths[j]!, row)) return true;
    return false;
  }

  // A collision in the final state cannot be solved by reordering. Ignore
  // duplicates among untouched rows, which receive no new writes.
  // A release prefix need not reach the final model with the old map roles.
  const changed = new Set(required ? [] : ops.map((op) => op.index));
  rows.forEach((row, i) => {
    if (!changed.has(i)) put(i, row);
  });
  for (const i of changed) {
    if (collides(i, identity(after[i]!), after[i]!))
      throw new DeclarationError(AMBIGUOUS_ROWS);
    put(i, after[i]!);
  }
  for (const i of changed) {
    remove(i);
    put(i, before[i]!);
  }

  function candidate(i: number) {
    const { index, keys } = ops[i]!;
    const write = changes[i]!.path;
    const base = path + '/' + index;
    for (
      let at = write.lastIndexOf('/');
      at > base.length;
      at = write.lastIndexOf('/', at - 1)
    ) {
      const id = write.slice(0, at) + '/id';
      if (
        id !== write &&
        initialIds.has(id) &&
        modelAt(rows[index], id.slice(base.length)) === undefined
      )
        return;
    }
    return apply(
      rows[index],
      keys,
      0,
      changes[i]!,
      path + '/' + index,
      protection,
    );
  }
  const result = changes.map((change, rank) => ({ change, rank }));
  // The normal pass is independent of group width. Only speculative probes
  // after a deadlock spend the per-array backtracking budget.
  const searchBudget = 100_000;
  let remaining = searchBudget;
  for (const active of collisionGroups(rows, after, ops, fixed)) {
    // Prefer releases. Other writes may unblock them but can also
    // require the new roles, so stop after reaching the last release.
    let targets = active.length;
    if (required) {
      const goal = (i: number) => required.has(changes[i]!.path);
      active.sort((a, b) => Number(goal(b)) - Number(goal(a)));
      targets = active.filter(goal).length;
      if (!targets) continue;
    }
    let pending = targets;
    const order: number[] = [];
    // Disjoint writes commute. Two prefixes with the same completed
    // writes have the same remaining choices, regardless of their order.
    const done = new Uint8Array(active.length);
    const failed = new Set<string>();
    let space = searchBudget;
    // The suffix length identifies its starting position in this group.
    // Completed prefixes consume neither probes nor memo storage.
    function state() {
      const first = done.indexOf(0);
      return first < 0 ? '' : done.subarray(first).join('');
    }
    const waiting = new Map<number | string, number>();
    function defer(key: number | string, pos: number) {
      waiting.set(key, Math.min(pos, waiting.get(key) ?? pos));
    }
    let cursor = 0,
      retry = false,
      searching = false;
    function wake(key: number | string) {
      cursor = Math.min(cursor, waiting.get(key) ?? cursor);
      waiting.delete(key);
    }
    while (pending) {
      if (cursor < active.length) {
        const pos = cursor++;
        if (done[pos]) continue;
        if (searching && --remaining < 0)
          throw new DeclarationError('row ordering work limit exceeded');
        const i = active[pos]!;
        const { index } = ops[i]!;
        const next = candidate(i);
        const target = next === undefined ? undefined : identity(next);
        // Either a sibling write or a released identity can unblock this
        // operation. Keep just the earliest cursor for each dependency.
        if (next === undefined || collides(index, target, next)) {
          defer(index, pos);
          if (target !== undefined) defer(target, pos);
          continue;
        }
        done[pos] = 1;
        if (failed.size && failed.has(state())) {
          done[pos] = 0;
          retry = true;
          continue;
        }
        const old = identity(rows[index]!);
        remove(index);
        put(index, next);
        order.push(pos);
        if (pos < targets) pending--;
        wake(index);
        if (old !== undefined) wake(old);
        if (retry) {
          cursor = 0;
          retry = false;
        }
        continue;
      }

      // A deadlock only depends on blocked rows and the holders of their
      // targets. Jump back to the last such choice. If its alternatives
      // were exhausted, continue at the preceding choice.
      // Bound the cache in flags. A full cache only costs more probes.
      const key = state();
      if (key.length <= space && !failed.has(key)) {
        failed.add(key);
        space -= key.length;
      }
      const restore = new Set<number>();
      for (;;) {
        const pos = order.pop();
        if (pos === undefined) throw new DeclarationError(AMBIGUOUS_ROWS);
        if (pos < targets) pending++;
        done[pos] = 0;
        const { index } = ops[active[pos]!]!;
        restore.add(index);
        const key = identity(rows[index]!);
        if (
          retry ||
          waiting.has(index) ||
          (key !== undefined && waiting.has(key))
        ) {
          cursor = pos + 1;
          break;
        }
      }
      retry = searching = true;
      waiting.clear();
      // Keep the prefix. Reconstruct touched rows only, without holding a
      // copy of the entire row for every single-column write.
      for (const index of restore) {
        remove(index);
        put(index, before[index]!);
      }
      for (const pos of order) {
        const i = active[pos]!;
        const { index } = ops[i]!;
        if (restore.has(index)) {
          const next = candidate(i)!;
          remove(index);
          put(index, next);
        }
      }
    }
    if (required) {
      for (const pos of order) {
        let key = changes[active[pos]!]!.path;
        while (key && !required.has(key)) {
          required.add(key);
          key = key.slice(0, key.lastIndexOf('/'));
        }
      }
      continue;
    }
    // A write waits only for earlier writes in its group. Stable sorting
    // by their greatest original index merges all available heads in order.
    let rank = 0;
    active.forEach((slot, i) => {
      const op = active[order[i]!]!;
      rank = Math.max(rank, op);
      result[slot] = { change: changes[op]!, rank };
    });
  }
  return result.sort((a, b) => a.rank - b.rank).map(({ change }) => change);
}
