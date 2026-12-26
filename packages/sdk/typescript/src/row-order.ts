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
  // JSON object member order is not part of a row's identity.
  return JSON.stringify(row, (_, v) =>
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

// All operations affect disjoint leaves. A subset of completed operations
// determines the same model regardless of the order that led to it.
export function orderRows(
  before: JsonValue[],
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
  // Two rows with different untouched fields can never collide.
  // Search each group separately, then merge in declaration order.
  const changed = new Set<string | undefined>(ops.map((op) => op.keys[0]));
  const groups = new Map<string | undefined, number[]>();
  let group: number[] = [];
  let last = -1;
  ops.forEach(({ index }, i) => {
    if (fixed[index]) return;
    if (last !== index) {
      const row = before[index];
      const key =
        !changed.has(undefined) &&
        row &&
        typeof row === 'object' &&
        !Array.isArray(row)
          ? identity(
              Object.fromEntries(
                Object.entries(row).filter(([k]) => !changed.has(k)),
              ),
            )
          : changed.has(undefined)
            ? undefined
            : '{}';
      group = groups.get(key) ?? [];
      groups.set(key, group);
      last = index;
    }
    group.push(i);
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
  function advance(i: number) {
    const { index, keys } = ops[i]!;
    const next = apply(
      rows[index],
      keys,
      0,
      changes[i]!,
      path + '/' + index,
      protectedPaths,
    );
    if (next === undefined) return false;
    const key = identity(next);
    if (key !== undefined) {
      const group = occupied.get(key);
      if (
        group?.size &&
        !group.has(index) &&
        (protectedRow[index] || [...group].some((j) => protectedRow[j]))
      )
        return false;
    }
    remove(index);
    put(index, next);
    done.add(i);
    order.push(i);
    return true;
  }
  // Memoize small multi-column conflicts. For a large list, defer blocked
  // writes in bounded sweeps; a backwards sweep resolves a shift in one pass.
  const failed = new Set<number>();
  function search(mask: number): boolean {
    if (order.length === active.length) return true;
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
  for (active of groups.values()) {
    failed.clear();
    order.length = 0;
    if (active.length <= 10) search(0);
    else {
      let pending = active;
      for (let pass = 0; pending.length && pass < 32; pass++) {
        const blocked = pending.filter((i) => !advance(i));
        if (blocked.length === pending.length) break;
        pending = blocked.reverse();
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
