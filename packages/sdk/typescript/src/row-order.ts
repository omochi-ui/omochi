import { isArrayIndex } from '@omochi-ui/core/browser';
import { DeclarationError } from './errors.js';
import type { JsonObject, JsonValue } from './types.js';

type Change = { path: string; value?: JsonValue };
export function rowId(value: JsonValue | undefined): JsonValue | undefined {
  const id =
    value && typeof value === 'object' && !Array.isArray(value)
      ? value.id
      : undefined;
  return typeof id === 'string' || typeof id === 'number' ? id : undefined;
}

function identity(row: JsonValue) {
  if (
    !row ||
    typeof row !== 'object' ||
    Array.isArray(row) ||
    rowId(row) !== undefined
  )
    return;
  return canonical(row);
}

// JSON object member order is not part of a row's identity.
function canonical(value: JsonValue): string {
  return JSON.stringify(value, (_, v) =>
    v && typeof v === 'object' && !Array.isArray(v)
      ? Object.fromEntries(
          Object.keys(v)
            .sort()
            .map((k) => [k, v[k]]),
        )
      : v,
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
  protectedPaths: Set<string>,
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
    const next = apply(
      fields[key],
      keys,
      at + 1,
      change,
      child,
      protectedPaths,
    );
    if (next === undefined) return;
    // Reordering the outer row must also preserve each inner draft.
    if (Array.isArray(row)) {
      const id = identity(next);
      if (
        id !== undefined &&
        id !== identity(row[Number(key)]!) &&
        row.some(
          (sibling, i) =>
            i !== Number(key) &&
            (protectedPaths.has(child) || protectedPaths.has(path + '/' + i)) &&
            identity(sibling) === id,
        )
      )
        return;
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
      for (const [key, item] of Object.entries(value))
        collect(child(column, key), item, cells);
      value = Array.isArray(value) ? [] : {};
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
  for (const { index } of ops) {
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
  for (const [index, values] of signatures) {
    const signature = values
      .map((v) => classes[v]!)
      .filter(Boolean)
      .sort((a, b) => a - b)
      .join(',');
    const group = groups.get(signature) ?? [];
    groups.set(signature, group);
    byRow.set(index, group);
  }
  ops.forEach(({ index }, i) => byRow.get(index)?.push(i));
  return groups.values();
}

// All operations affect disjoint leaves. A subset of completed operations
// determines the same model regardless of the order that led to it.
export function orderRows(
  before: JsonValue[],
  after: JsonValue[],
  path: string,
  protectedPaths: Set<string>,
  changes: Change[],
): Change[] {
  if (!changes.length || before.length < 2) return changes;
  const protectedRow = before.map((_, i) => protectedPaths.has(path + '/' + i));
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
  rows.forEach((row, index) => put(index, row));
  // Stable identified rows cannot collide here. Keep their validated
  // inner order without counting them towards the search budget.
  const fixed = before.map((row) => rowId(row) !== undefined);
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
  let active: number[] = [];
  const done = new Set<number>();
  const order: number[] = [];
  function remove(index: number) {
    const key = identity(rows[index]!);
    if (key === undefined) return;
    const group = occupied.get(key)!;
    group.delete(index);
    if (!group.size) occupied.delete(key);
  }
  type Waiting = Map<string | number, number[]>;
  function advance(i: number, waiting?: Waiting) {
    function defer(key: string | number) {
      if (waiting) {
        const queue = waiting.get(key) ?? [];
        queue.push(i);
        waiting.set(key, queue);
      }
      return false;
    }
    const { index, keys } = ops[i]!;
    const next = apply(
      rows[index],
      keys,
      0,
      changes[i]!,
      path + '/' + index,
      protectedPaths,
    );
    if (next === undefined) return defer(index);
    const key = identity(next);
    if (key !== undefined) {
      const group = occupied.get(key);
      if (
        group?.size &&
        !group.has(index) &&
        (protectedRow[index] || [...group].some((j) => protectedRow[j]))
      )
        return defer(key);
    }
    remove(index);
    put(index, next);
    done.add(i);
    order.push(i);
    return true;
  }
  // Unblock writes on this row and those waiting for its old identity.
  // Bound total work instead of limiting the length of a dependency chain.
  function schedule(group: number[]) {
    const waiting: Waiting = new Map();
    const queue = group.filter((i) => !done.has(i));
    function wake(key: number | string) {
      for (const i of waiting.get(key) ?? []) queue.push(i);
      waiting.delete(key);
    }
    for (let at = 0; at < queue.length && at < group.length * 32; at++) {
      const i = queue[at]!;
      const index = ops[i]!.index;
      const old = identity(rows[index]!);
      if (advance(i, waiting)) {
        wake(index);
        if (old !== undefined) wake(old);
      }
    }
    return waiting;
  }
  const failed = new Set<number>();
  function search(mask: number): boolean {
    if (mask === (1 << active.length) - 1) return true;
    if (failed.has(mask)) return false;
    for (const [bit, i] of active.entries()) {
      if (done.has(i)) continue;
      const { index } = ops[i]!;
      const old = rows[index]!;
      if (!advance(i)) continue;
      if (search(mask | (1 << bit))) return true;
      order.pop();
      done.delete(i);
      remove(index);
      put(index, old);
    }
    failed.add(mask);
    return false;
  }
  const result = changes.map((change, rank) => ({ change, rank }));
  for (const group of collisionGroups(rows, after, ops, fixed)) {
    active = group;
    failed.clear();
    order.length = 0;
    if (active.length <= 10) search(0);
    else {
      const waiting = schedule(group);
      if (order.length !== group.length) {
        // Backtrack only over blocked rows and the rows holding their targets.
        const conflict = new Set(
          group.filter((i) => !done.has(i)).map((i) => ops[i]!.index),
        );
        active = group.filter((i) => {
          const index = ops[i]!.index;
          const key = identity(rows[index]!);
          return conflict.has(index) || (key !== undefined && waiting.has(key));
        });
        if (active.length <= 10) {
          for (const index of new Set(order.map((i) => ops[i]!.index))) {
            remove(index);
            put(index, before[index]!);
          }
          for (const i of order) done.delete(i);
          order.length = 0;
          if (!search(0)) {
            // A non-conflicting row can release an identity needed by
            // the search. Try those writes first as well.
            schedule(group.filter((i) => !active.includes(i)));
            failed.clear();
            search(0);
          }
          if (active.every((i) => done.has(i))) schedule(group);
        }
        active = group;
      }
    }
    if (order.length !== active.length)
      throw new DeclarationError('ambiguous intermediate array rows');
    // A write waits only for earlier writes in its group. Stable sorting
    // by their greatest original index merges all available heads in order.
    let rank = 0;
    active.forEach((slot, i) => {
      const op = order[i]!;
      rank = Math.max(rank, op);
      result[slot] = { change: changes[op]!, rank };
    });
  }
  return result.sort((a, b) => a.rank - b.rank).map(({ change }) => change);
}
