export const MAX_PATH_INDICES = 100000;
// Count decoded segments independently of the resulting replay depth. A
// deletion through a missing parent creates no containers.
export const MAX_V1_PATH_SEGMENTS = 127;

export function pointerParts(path: string, relative = false): string[] {
  if (path === '' || path === '/') return [];
  const absolute = path.startsWith('/');
  if (!absolute && !relative)
    throw new Error(
      `data model path must start with "/": ${JSON.stringify(path)}`,
    );
  return path
    .slice(absolute ? 1 : 0)
    .split('/')
    .map((part) => part.replaceAll('~1', '/').replaceAll('~0', '~'));
}

const maxWirePathBytes = 8192;
const maxPathSegmentBytes = 1024;
const pathEncoder = new TextEncoder();

export function fitsV1PathSegment(key: string): boolean {
  return pathEncoder.encode(key).length <= maxPathSegmentBytes;
}

/** Bound raw pointers before normalization. Resolved paths have already
 * consumed their wire budget and can include an enclosing row prefix. */
export function v1PointerParts(
  path: string,
  mode: 'wire' | 'binding' | 'resolved' = 'wire',
): string[] {
  const maxLength =
    mode === 'resolved'
      ? MAX_V1_PATH_SEGMENTS * (2 * maxPathSegmentBytes + 1)
      : maxWirePathBytes;
  if (
    path.length > maxLength ||
    (mode !== 'resolved' && pathEncoder.encode(path).length > maxLength)
  )
    throw new Error('path too long');
  const parts = pointerParts(path, mode === 'binding').filter(Boolean);
  if (parts.length > MAX_V1_PATH_SEGMENTS || !parts.every(fitsV1PathSegment))
    throw new Error('path limit exceeded');
  return parts;
}

export function isArrayIndex(value: string): boolean {
  return /^(0|[1-9]\d*)$/.test(value);
}

function setOwn(target: object, key: string | number, value: unknown): void {
  Object.defineProperty(target, key, {
    value,
    enumerable: true,
    writable: true,
    configurable: true,
  });
}

/** Materialize a wire edit without mutating the previous model. */
export function updateAtPointer(
  root: unknown,
  path: string,
  present: boolean,
  value: unknown,
  modern = false,
  owned = false,
): unknown {
  const parts = modern ? v1PointerParts(path) : pointerParts(path);
  if (!parts.length) {
    if (modern && (!value || Array.isArray(value) || typeof value !== 'object'))
      throw new Error('expected object root');
    return present ? structuredClone(value) : undefined;
  }
  if (modern) root ??= {};

  let remainingGaps = MAX_PATH_INDICES;
  // Every skipped array slot becomes null on the JSON wire. Charge only gaps
  // introduced by this edit, including those in intermediate arrays.
  function writeArrayEntry(array: unknown[], index: number, entry: unknown) {
    const gaps = Math.max(index - array.length, 0);
    if (gaps > remainingGaps || index >= 0xffff_ffff)
      throw new RangeError('Data model array growth exceeds allocation limit');
    remainingGaps -= gaps;
    for (let slot = array.length; slot < index; slot++)
      setOwn(array, slot, null);
    setOwn(array, index, entry);
  }
  let result: unknown = owned ? root : structuredClone(root);
  if (result === null || typeof result !== 'object')
    result = isArrayIndex(parts[0]!) ? [] : {};
  let current = result as Record<string, unknown> | unknown[];

  for (const [index, part] of parts.slice(0, -1).entries()) {
    const nextPart = parts[index + 1]!;
    let child: unknown;
    if (Array.isArray(current)) {
      if (!isArrayIndex(part) || (modern && Number(part) > 10000))
        throw new Error(
          `array data model path segment must be an index: ${JSON.stringify(part)}`,
        );
      child = Object.hasOwn(current, part) ? current[Number(part)] : undefined;
      if (child === null || typeof child !== 'object') {
        if (modern && !present) return result;
        if (modern && child != null) throw new Error('cannot traverse scalar');
        child = isArrayIndex(nextPart) ? [] : {};
        writeArrayEntry(current, Number(part), child);
      }
    } else {
      child = Object.hasOwn(current, part) ? current[part] : undefined;
      if (child === null || typeof child !== 'object') {
        if (modern && !present) return result;
        if (modern && child != null) throw new Error('cannot traverse scalar');
        child = isArrayIndex(nextPart) ? [] : {};
        setOwn(current, part, child);
      }
    }
    current = child as Record<string, unknown> | unknown[];
  }

  const last = parts.at(-1)!;
  if (Array.isArray(current)) {
    if (!isArrayIndex(last) || (modern && (Number(last) > 10000 || !present)))
      throw new Error(
        `array data model path segment must be an index: ${JSON.stringify(last)}`,
      );
    const position = Number(last);
    if (present) {
      writeArrayEntry(current, position, structuredClone(value));
    } else if (position < current.length) {
      // Shift only own indices: splice() would copy inherited entries into the model.
      for (let index = position; index < current.length - 1; index++) {
        if (Object.hasOwn(current, index + 1))
          setOwn(current, index, current[index + 1]);
        else delete current[index];
      }
      delete current[current.length - 1];
      current.length -= 1;
    }
  } else if (present) {
    setOwn(current, last, structuredClone(value));
  } else {
    delete current[last];
  }
  return result;
}

/** Apply an SDK replay edit to a model that the caller exclusively owns. */
export function updateOwnedV1Model(
  root: unknown,
  path: string,
  value: unknown,
): unknown {
  return updateAtPointer(root, path, value !== undefined, value, true, true);
}
