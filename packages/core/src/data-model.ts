export function pointerParts(path: string): string[] {
  if (path === '' || path === '/') return [];
  if (!path.startsWith('/'))
    throw new Error(
      `data model path must start with "/": ${JSON.stringify(path)}`,
    );
  return path
    .slice(1)
    .split('/')
    .map((part) => part.replaceAll('~1', '/').replaceAll('~0', '~'));
}

function isArrayIndex(value: string): boolean {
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

/** Materialize a v0.9 wire edit without mutating the previous model. */
export function updateAtPointer(
  root: unknown,
  path: string,
  present: boolean,
  value: unknown,
  prepareArrayWrite?: (array: unknown[], index: number) => void,
): unknown {
  if (path === '' || path === '/')
    return present ? structuredClone(value) : undefined;

  const parts = pointerParts(path);
  let result: unknown = structuredClone(root);
  if (result === null || typeof result !== 'object')
    result = isArrayIndex(parts[0]!) ? [] : {};
  let current = result as Record<string, unknown> | unknown[];

  for (const [index, part] of parts.slice(0, -1).entries()) {
    const nextPart = parts[index + 1]!;
    let child: unknown;
    if (Array.isArray(current)) {
      if (!isArrayIndex(part))
        throw new Error(
          `array data model path segment must be an index: ${JSON.stringify(part)}`,
        );
      child = Object.hasOwn(current, part) ? current[Number(part)] : undefined;
      if (child === null || typeof child !== 'object') {
        child = isArrayIndex(nextPart) ? [] : {};
        prepareArrayWrite?.(current, Number(part));
        setOwn(current, part, child);
      }
    } else {
      child = Object.hasOwn(current, part) ? current[part] : undefined;
      if (child === null || typeof child !== 'object') {
        child = isArrayIndex(nextPart) ? [] : {};
        setOwn(current, part, child);
      }
    }
    current = child as Record<string, unknown> | unknown[];
  }

  const last = parts.at(-1)!;
  if (Array.isArray(current)) {
    if (!isArrayIndex(last))
      throw new Error(
        `array data model path segment must be an index: ${JSON.stringify(last)}`,
      );
    const position = Number(last);
    if (present) {
      prepareArrayWrite?.(current, position);
      setOwn(current, position, structuredClone(value));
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
