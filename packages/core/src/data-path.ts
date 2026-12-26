import { SessionFault } from './browser-session.js';
import {
  isArrayIndex,
  MAX_PATH_INDICES,
  MAX_V1_PATH_SEGMENTS,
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

/** 1.0 ignores empty segments but still bounds the original wire string. */
export function dataPath(path: string, modern = false): readonly string[] {
  if (path === '' || path === '/') return [];
  if (typeof path !== 'string' || !path.startsWith('/'))
    throw new SessionFault('ProtocolError');
  const encoder = new TextEncoder();
  if (modern && encoder.encode(path).length > 8192)
    throw new SessionFault('ProtocolError');
  const decoded = pointerParts(path);
  const parts = modern ? decoded.filter(Boolean) : decoded;
  if (parts.length > (modern ? MAX_V1_PATH_SEGMENTS : MAX_JSON_DEPTH))
    throw new SessionFault('ProtocolError');
  let indices = 0;
  for (const part of parts) {
    if (
      PROHIBITED_KEYS.has(part) ||
      (modern && encoder.encode(part).length > 1024)
    )
      throw new SessionFault('ProtocolError');
    if (!modern && isArrayIndex(part)) indices += Number(part);
    if (indices > MAX_PATH_INDICES) throw new SessionFault('ProtocolError');
  }
  return parts;
}
