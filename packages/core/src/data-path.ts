import { SessionFault } from './browser-session.js';
import {
  isArrayIndex,
  MAX_PATH_INDICES,
  v1PointerParts,
  pointerParts,
} from './data-model.js';

export { isArrayIndex, MAX_PATH_INDICES };
export const MAX_JSON_DEPTH = 128;
// The native JSON decoder requires container nesting strictly below 128.
// A replayed data root sits inside the service frame, message and body.
export const MAX_REPLAY_DEPTH = MAX_JSON_DEPTH - 1;
export const REPLAY_BODY_DEPTH = 3;
export const PROHIBITED_KEYS: ReadonlySet<string> = new Set([
  '__proto__',
  'prototype',
  'constructor',
]);

/** Compare model rows independently of object key order, treating holes as null. */
export function canonicalRow(value: unknown): string {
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

/** The scalar value identifies its row. Objects can receive sibling edits. */
export function replacedRowValue(previous: unknown, next: unknown) {
  return (
    Array.isArray(previous) !== Array.isArray(next) ||
    (previous !== next &&
      (previous == null ||
        next == null ||
        typeof previous !== 'object' ||
        typeof next !== 'object'))
  );
}

/** New duplicate row groups, including rows whose ID can be a map key. */
export function* changedDuplicateRowGroups(
  parent: string,
  previous: unknown,
  next: unknown,
) {
  if (!Array.isArray(previous) || !Array.isArray(next) || next.length < 2)
    return;
  const groups = new Map<string, number[]>();
  next.forEach((row, index) => {
    if (!row || typeof row !== 'object' || Array.isArray(row)) return;
    const key = canonicalRow(row);
    const group = groups.get(key) ?? [];
    group.push(index);
    groups.set(key, group);
  });
  for (const [key, indices] of groups) {
    if (indices.length < 2) continue;
    const id = next[indices[0]!]!.id;
    if (indices.some((i) => canonicalRow(previous[i] ?? null) !== key))
      yield {
        identified: typeof id === 'string' || typeof id === 'number',
        rows: indices.map((index) => parent + '/' + index),
      };
  }
}

/** An ID distinguishes duplicates only when it identifies each record. */
export function isAmbiguousRowGroup(
  identified: boolean,
  rows: readonly string[],
  isMap: (row: string) => boolean,
): boolean {
  return !identified || rows.some(isMap);
}

/** A new duplicate of an anonymous row makes every matching position ambiguous. */
export function* ambiguousRows(
  parent: string,
  previous: unknown,
  next: unknown,
  collections: ReadonlySet<string>,
) {
  for (const { identified, rows } of changedDuplicateRowGroups(
    parent,
    previous,
    next,
  )) {
    if (isAmbiguousRowGroup(identified, rows, (row) => collections.has(row)))
      yield* rows;
  }
}

/** 1.0 ignores empty segments but still bounds the original wire string. */
export function dataPath(
  path: string,
  modern = false,
  resolved = false,
): readonly string[] {
  let parts: string[];
  try {
    parts = modern
      ? v1PointerParts(path, resolved ? 'resolved' : 'wire')
      : pointerParts(path);
  } catch {
    throw new SessionFault('ProtocolError');
  }
  if (parts.length > MAX_JSON_DEPTH) throw new SessionFault('ProtocolError');
  let indices = 0;
  for (const part of parts) {
    if (PROHIBITED_KEYS.has(part)) throw new SessionFault('ProtocolError');
    if (!modern && isArrayIndex(part)) indices += Number(part);
    if (indices > MAX_PATH_INDICES) throw new SessionFault('ProtocolError');
  }
  return parts;
}
