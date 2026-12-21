import { SessionFault } from './browser-session.js';
import { isArrayIndex, MAX_PATH_INDICES } from './data-model.js';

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

/** Preserve empty pointer segments; only the whole '' and '/' denote the root. */
export function dataPath(path: string, modern = false): readonly string[] {
  if (path === '' || path === '/') return [];
  if (typeof path !== 'string' || !path.startsWith('/'))
    throw new SessionFault('ProtocolError');
  const parts = path
    .slice(1)
    .split('/')
    .map((part) => part.replaceAll('~1', '/').replaceAll('~0', '~'));
  if (parts.length > MAX_JSON_DEPTH) throw new SessionFault('ProtocolError');
  let indices = 0;
  for (const part of parts) {
    if (PROHIBITED_KEYS.has(part)) throw new SessionFault('ProtocolError');
    if (!modern && isArrayIndex(part)) indices += Number(part);
    if (indices > MAX_PATH_INDICES) throw new SessionFault('ProtocolError');
  }
  return parts;
}
