import {
  assertDeclarationSurfaceId,
  CapabilityError,
  DeclarationError,
} from './errors.js';
import type { WireSites } from './catalog.js';
import { flatten, SurfaceWire } from './wire.js';
import type {
  A2UIMessage,
  WireVersion,
  Declaration,
  JsonObject,
  JsonValue,
} from './types.js';

interface SurfaceSnapshot {
  catalogId: string;
  components: Map<string, JsonObject>;
  data: JsonObject;
  locals: Declaration['locals'];
}

const clone = <T>(value: T): T => structuredClone(value);

function equal(
  left: JsonValue | undefined,
  right: JsonValue | undefined,
): boolean {
  if (left === right) return true;
  if (
    left === null ||
    right === null ||
    typeof left !== 'object' ||
    typeof right !== 'object'
  )
    return false;
  if (Array.isArray(left)) {
    return (
      Array.isArray(right) &&
      left.length === right.length &&
      left.every((value, index) => equal(value, right[index]))
    );
  }
  if (Array.isArray(right)) return false;
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every(
      (key) => Object.hasOwn(right, key) && equal(left[key], right[key]),
    )
  );
}

type DataChange = { path: string; value?: JsonValue };

// Relative bindings can be rooted at any template row. Match whole segments.
function mayBind(path: string, bindings: Set<string>): boolean {
  if (bindings.has(path) || bindings.has('')) return true;
  for (let i = path.indexOf('/'); i >= 0; i = path.indexOf('/', i + 1)) {
    if (bindings.has(path.slice(i + 1))) return true;
  }
  return false;
}

// A renderer can edit a bound value without changing the declaration.
function protectsDraft(
  before: JsonValue,
  after: JsonValue,
  path: string,
  bindings: Set<string>,
): boolean {
  if (
    (path.startsWith('/inputs/') || mayBind(path, bindings)) &&
    equal(before, after)
  )
    return true;
  if (
    !before ||
    !after ||
    typeof before !== 'object' ||
    typeof after !== 'object'
  )
    return false;
  return Object.keys(before).some(
    (k) =>
      Object.hasOwn(after, k) &&
      protectsDraft(
        (before as JsonObject)[k]!,
        (after as JsonObject)[k]!,
        path + '/' + k.replaceAll('~', '~0').replaceAll('/', '~1'),
        bindings,
      ),
  );
}

function dataDiff(
  before: JsonValue,
  after: JsonValue,
  bindings: Set<string>,
  modern: boolean,
  path = '',
): DataChange[] {
  if (equal(before, after)) return [];
  const beforeObject =
    before !== null && typeof before === 'object' && !Array.isArray(before);
  const afterObject =
    after !== null && typeof after === 'object' && !Array.isArray(after);
  if (beforeObject && afterObject) {
    const left = before as JsonObject;
    const right = after as JsonObject;
    // A null patch deletes a field. Keep nullable fields by replacing only
    // their server-owned parent, never the root containing client drafts.
    if (
      modern &&
      path &&
      // Unchanged input declarations can have different live values. Keep
      // leaf patches here so the wire codec rejects unrepresentable edits.
      (!equal(left[''], right['']) ||
        Object.keys(right).some(
          (key) => right[key] === null && left[key] !== null,
        )) &&
      !protectsDraft(left, right, path, bindings)
    )
      return [{ path, value: clone(right) }];
    const keys = [
      ...new Set([...Object.keys(left), ...Object.keys(right)]),
    ].sort();
    return keys.flatMap((key) => {
      const escaped = key.replaceAll('~', '~0').replaceAll('/', '~1');
      const childPath = `${path}/${escaped}`;
      if (!Object.hasOwn(right, key)) return [{ path: childPath }];
      if (!Object.hasOwn(left, key))
        return [{ path: childPath, value: clone(right[key]!) }];
      return dataDiff(left[key]!, right[key]!, bindings, modern, childPath);
    });
  }
  if (
    modern &&
    Array.isArray(before) &&
    Array.isArray(after) &&
    !bindings.has(path) &&
    protectsDraft(before, after, path, bindings)
  )
    throw new DeclarationError('array replacement would reset an input');
  return [{ path: path || '/', value: clone(after) }];
}

export class Reconciler {
  readonly capabilities: Set<string>;
  private readonly surfaces = new Map<string, SurfaceSnapshot>();

  constructor(
    capabilities: Iterable<string> = [],
    readonly version: WireVersion = 'v0.9',
  ) {
    if (version !== 'v0.9' && version !== '1.0')
      throw new Error('unsupported A2UI version');
    this.capabilities = new Set(capabilities);
  }

  render(declaration: Declaration, sites?: WireSites): A2UIMessage[] {
    const missing = declaration.requiredCapabilities.filter(
      (value) => !this.capabilities.has(value),
    );
    if (missing.length)
      throw new CapabilityError(
        `renderer lacks required capabilities: ${missing.sort().join(', ')}`,
      );

    const surfaceId = declaration.surfaceId;
    assertDeclarationSurfaceId(surfaceId);
    const wire = new SurfaceWire(surfaceId, this.version);
    const initialData: JsonObject = clone(declaration.data);
    initialData.$local = Object.fromEntries(
      Object.entries(declaration.locals).map(([key, local]) => [
        key,
        clone(local.initial),
      ]),
    );
    const components = flatten(
      this.version,
      declaration.root,
      declaration.catalogId,
      sites,
    );
    let previous = this.surfaces.get(surfaceId);
    const messages: A2UIMessage[] = [];
    if (previous && previous.catalogId !== declaration.catalogId) {
      messages.push(wire.delete());
      previous = undefined;
    }

    if (!previous) {
      messages.push(
        wire.create(declaration.catalogId),
        wire.components([...components.values()]),
        wire.data('/', initialData),
      );
    } else {
      if (
        this.version === '1.0' &&
        !equal(previous.data[''], declaration.data[''])
      )
        throw new DeclarationError('cannot patch the empty root key');
      const changed = [...components]
        .filter(([key, value]) => !equal(previous!.components.get(key), value))
        .map(([, value]) => value);
      if (changed.length) messages.push(wire.components(changed));
      const bindings = new Set<string>();
      for (const node of previous.components.values()) {
        const v = node.value;
        if (
          v &&
          typeof v === 'object' &&
          !Array.isArray(v) &&
          typeof v['@path'] === 'string'
        ) {
          const path = v['@path'];
          bindings.add(path);
        }
      }
      for (const change of dataDiff(
        previous.data,
        declaration.data,
        bindings,
        this.version === '1.0',
      )) {
        messages.push(wire.data(change.path, change.value));
      }
      const localKeys = [
        ...new Set([
          ...Object.keys(previous.locals),
          ...Object.keys(declaration.locals),
        ]),
      ].sort();
      for (const key of localKeys) {
        const before = Object.hasOwn(previous.locals, key)
          ? previous.locals[key]
          : undefined;
        const after = Object.hasOwn(declaration.locals, key)
          ? declaration.locals[key]
          : undefined;
        const path = `/$local/${key.replaceAll('~', '~0').replaceAll('/', '~1')}`;
        if (!after) messages.push(wire.data(path));
        else if (!before || !equal(before.resetKey, after.resetKey))
          messages.push(wire.data(path, clone(after.initial)));
      }
    }

    this.surfaces.set(surfaceId, {
      catalogId: declaration.catalogId,
      components,
      data: clone(declaration.data),
      locals: clone(declaration.locals),
    });
    return messages;
  }

  hasComponent(surfaceId: string, source: string): boolean | undefined {
    return this.surfaces.get(surfaceId)?.components.has(source);
  }

  syncData(surfaceId: string, data: JsonObject): void {
    const surface = this.surfaces.get(surfaceId);
    if (surface) surface.data = clone(data);
  }

  close(surfaceId: string): A2UIMessage[] {
    if (!this.surfaces.delete(surfaceId)) return [];
    return [new SurfaceWire(surfaceId, this.version).delete()];
  }
}
