import { isArrayIndex } from '@omochi-ui/core/browser';
import { DeclarationError } from './errors.js';
import type { JsonObject, JsonValue } from './types.js';

type Change = { path: string; value?: JsonValue };
function identity(row: JsonValue) {
  if (
    !row ||
    typeof row !== 'object' ||
    Array.isArray(row) ||
    typeof row.id === 'string' ||
    typeof row.id === 'number'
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
    const next = apply(fields[key], keys, at + 1, change);
    if (next === undefined) return;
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
  const lastNested = new Map<string, number>();
  const ops = changes.map((change, i) => {
    const fields = change.path.slice(path.length + 1).split('/');
    const index = Number(fields.shift());
    const keys = fields.map((k) =>
      k.replaceAll('~1', '/').replaceAll('~0', '~'),
    );
    // Preserve the order already validated for each nested array.
    let prefix = path + '/' + index;
    let value: JsonValue | undefined = rows[index];
    let dependency: number | undefined;
    for (const key of keys) {
      if (Array.isArray(value)) {
        dependency = lastNested.get(prefix);
        lastNested.set(prefix, i);
        break;
      }
      if (!value || typeof value !== 'object') break;
      prefix += '/' + key.replaceAll('~', '~0').replaceAll('/', '~1');
      value = value[key];
    }
    return { index, keys, dependency };
  });
  const done = new Set<number>();
  const order: Change[] = [];
  function remove(index: number) {
    const key = identity(rows[index]!);
    if (key === undefined) return;
    const group = occupied.get(key)!;
    group.delete(index);
    if (!group.size) occupied.delete(key);
  }
  function advance(i: number) {
    const { index, keys, dependency } = ops[i]!;
    if (dependency !== undefined && !done.has(dependency)) return false;
    const next = apply(rows[index], keys, 0, changes[i]!);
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
    order.push(changes[i]!);
    return true;
  }
  // Memoize small multi-column conflicts. For a large list, defer blocked
  // writes in bounded sweeps; a backwards sweep resolves a shift in one pass.
  const failed = new Set<number>();
  function search(mask: number): boolean {
    if (order.length === changes.length) return true;
    if (failed.has(mask)) return false;
    for (let i = 0; i < changes.length; i++) {
      if (done.has(i)) continue;
      const { index } = ops[i]!;
      const old = rows[index]!;
      if (!advance(i)) continue;
      if (search(mask | (1 << i))) return true;
      order.pop();
      done.delete(i);
      remove(index);
      put(index, old);
    }
    failed.add(mask);
    return false;
  }
  if (changes.length <= 10) search(0);
  else {
    let pending = changes.map((_, i) => i);
    for (let pass = 0; pending.length && pass < 32; pass++) {
      const blocked = pending.filter((i) => !advance(i));
      if (blocked.length === pending.length) break;
      pending = blocked.reverse();
    }
  }
  if (order.length !== changes.length)
    throw new DeclarationError('ambiguous intermediate array rows');
  return order;
}
