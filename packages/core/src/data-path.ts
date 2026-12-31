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

/** 1.0 ignores empty segments but still bounds the original wire string. */
export function dataPath(path: string, modern = false): readonly string[] {
  let parts: string[];
  try {
    parts = modern ? v1PointerParts(path) : pointerParts(path);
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
