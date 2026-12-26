import { isArrayIndex } from '@omochi-ui/core/browser';
import {
  assertDeclarationSurfaceId,
  CapabilityError,
  DeclarationError,
} from './errors.js';
import type { IndexScope } from './v1.js';
import type { WireSites } from './catalog.js';
import { flatten, SurfaceWire } from './wire.js';
import type {
  A2UIMessage,
  WireVersion,
  Declaration,
  JsonObject,
  JsonValue,
} from './types.js';

// Only declarations are known here. Retain possible writes across a
// transition to a confirmation screen, never the client's edited values.
interface InputHistory {
  submittedDrafts: Set<string>;
  gapSamples: Map<string, Set<string>>;
  selections: Set<string>;
}

function emptyInputs(): InputHistory {
  return {
    submittedDrafts: new Set(),
    gapSamples: new Map(),
    selections: new Set(),
  };
}

interface SurfaceSnapshot {
  catalogId: string;
  components: Map<string, JsonObject>;
  scopes: Map<string, IndexScope>;
  inputs: InputHistory;
  data: JsonObject;
  locals: Declaration['locals'];
}

const clone = <T>(value: T): T => structuredClone(value);

// Python and Rust compare Unicode scalars. The JS default compares UTF-16 units.
function compareKeys(left: string, right: string): number {
  let i = 0;
  while (i < left.length && i < right.length) {
    const a = left.codePointAt(i)!;
    const b = right.codePointAt(i)!;
    if (a !== b) return a - b;
    i += a > 0xffff ? 2 : 1;
  }
  return left.length - right.length;
}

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

function object(value: JsonValue | undefined): value is JsonObject {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function lookup(data: JsonObject, path: string): JsonValue | undefined {
  let value: JsonValue | undefined = data;
  for (const segment of path.split('/').slice(1)) {
    const key = segment.replaceAll('~1', '/').replaceAll('~0', '~');
    if (Array.isArray(value) && /^(0|[1-9][0-9]*)$/.test(key))
      value = value[Number(key)];
    else if (object(value) && Object.hasOwn(value, key)) value = value[key];
    else return undefined;
  }
  return value;
}

function resolve(base: string, path: string): string {
  if (!path || path === '.') return base;
  const prefix = path.startsWith('/') ? '' : base;
  return (
    prefix +
    path
      .split('/')
      .filter(Boolean)
      .map((part) => '/' + part)
      .join('')
  );
}

function indexedBelow(path: string, parent: string) {
  return isArrayIndex(path.slice(parent.length + 1).split('/', 1)[0]!);
}

function inputPaths(
  components: Map<string, JsonObject>,
  scopes: Map<string, IndexScope>,
  data: JsonObject,
  inherited: Set<string>,
  gapRows?: Map<string, Set<string>>,
  samples?: Map<string, Set<string>>,
) {
  const paths = new Set<string>();
  const submitted = new Set<string>();
  // A picker or a write below a collection can populate it. Visit
  // its templates whether we found the template or the input first.
  const selections = new Set<string>();
  const templates = new Map<string, string[]>();
  const newRows = new Map<string, Set<string>>();
  // The encoder records ordinary and template edges, including custom slots.
  const visited = new Map<string, Set<string>>();
  const pending: [string, string][] = [['root', '']];

  function visitRow(target: string, collection: string, row: string) {
    // A picker can create arbitrary rows. A direct write, however, gives
    // the exact base for the row's relative bindings and submitted fields.
    paths.add(row);
    selections.add(row);
    pending.push([target, row === collection ? '/$local' : row]);
  }
  function rowsFor(collection: string) {
    let rows = newRows.get(collection);
    if (!rows) {
      rows = new Set<string>();
      newRows.set(collection, rows);
    }
    return rows;
  }
  function markRow(collection: string, row = collection) {
    selections.add(row);
    const rows = rowsFor(collection);
    if (rows.has(row)) return;
    rows.add(row);
    for (const target of templates.get(collection) ?? [])
      visitRow(target, collection, row);
  }
  // A confirmation list may outlive the editor that introduced the row.
  for (const row of inherited)
    if (lookup(data, row) === undefined)
      rowsFor(row.slice(0, row.lastIndexOf('/'))).add(row);
  while (pending.length) {
    const [id, base] = pending.pop()!;
    const node = components.get(id);
    if (!node) continue;
    const seen = visited.get(id) ?? new Set<string>();
    if (seen.has(base)) continue;
    seen.add(base);
    visited.set(id, seen);
    const scope = scopes.get(id);
    if (!scope) continue;
    if (scope.binding !== undefined) {
      const bound = resolve(base, scope.binding);
      paths.add(bound);
      if (!scope.binding.startsWith('/'))
        samples?.get(base)?.add(bound.slice(base.length));
      if (node.component === 'ChoicePicker') markRow(bound);
      for (const parent of ancestorsOf(bound)) {
        const rows = lookup(data, parent);
        if (rows == null) {
          markRow(parent);
        } else if (
          object(rows) ||
          (Array.isArray(rows) && indexedBelow(bound, parent))
        ) {
          const end = bound.indexOf('/', parent.length + 1);
          const row = end < 0 ? bound : bound.slice(0, end);
          if (lookup(data, row) === undefined) markRow(parent, row);
        }
      }
    }
    for (const field of scope.submitted) submitted.add(resolve(base, field));
    for (const child of scope.children) pending.push([child, base]);
    for (const [target, path] of scope.templates) {
      const prefix = resolve(base, path);
      // Local rows are client-owned. A single representative preserves
      // absolute bindings without guessing their current count.
      if (prefix === '/$local' || prefix.startsWith('/$local/')) {
        pending.push([target, '/$local']);
        continue;
      }
      if (inherited.has(prefix)) rowsFor(prefix).add(prefix);
      const targets = templates.get(prefix) ?? [];
      targets.push(target);
      templates.set(prefix, targets);
      for (const row of newRows.get(prefix) ?? [])
        visitRow(target, prefix, row);
      for (const row of gapRows?.get(prefix) ?? []) pending.push([target, row]);
      const rows = lookup(data, prefix);
      if (Array.isArray(rows)) {
        for (let i = 0; i < rows.length; i++)
          pending.push([target, prefix + '/' + i]);
      } else if (object(rows)) {
        for (const key of Object.keys(rows)) {
          if (!key) continue;
          const segment = key.replaceAll('~', '~0').replaceAll('/', '~1');
          pending.push([target, prefix + '/' + segment]);
        }
      }
    }
  }
  return { paths, submitted, selections };
}

function ancestorsOf(path: string) {
  const ancestors: string[] = [];
  for (let i = path.indexOf('/', 1); i >= 0; i = path.indexOf('/', i + 1))
    ancestors.push(path.slice(0, i));
  return ancestors;
}

function submitsPath(submitted: Set<string>, path: string) {
  return (
    submitted.has('') ||
    submitted.has(path) ||
    ancestorsOf(path).some((p) => submitted.has(p))
  );
}

function arrayRow(path: string) {
  const last = path.lastIndexOf('/');
  const key = path.slice(last + 1);
  if (!isArrayIndex(key) || Number(key) > 10000) return;
  return { collection: path.slice(0, last), index: Number(key) };
}

// Sparse writes mount editable null rows. Only revisit rows that a
// live field or action can read.
function referencedGapRows(
  old: Set<string>,
  previous: SurfaceSnapshot,
  after: JsonObject,
  current: ReturnType<typeof inputPaths>,
  samples: Map<string, Set<string>>,
) {
  const gaps = new Map<string, { start: number; end: number }>();
  for (const path of [...old, ...previous.inputs.gapSamples.keys()]) {
    const row = arrayRow(path);
    if (!row) continue;
    // The creating write lies just outside the gap. A saved sample lies inside.
    const end = previous.inputs.gapSamples.has(path)
      ? row.index + 1
      : row.index;
    const rows = lookup(previous.data, row.collection);
    if (Array.isArray(rows) && end > rows.length)
      gaps.set(row.collection, {
        start: rows.length,
        end: Math.max(end, gaps.get(row.collection)?.end ?? 0),
      });
  }
  const referenced = new Map<string, Set<string>>();
  if (!gaps.size) return referenced;
  // A submission of the entire list has no index. Check newly declared
  // rows and use the last gap row to represent any still-absent suffix.
  for (const [collection, { start, end }] of gaps) {
    if (!submitsPath(current.submitted, collection)) continue;
    const sample = collection + '/' + (end - 1);
    const rows = new Set([sample]);
    const next = lookup(after, collection);
    if (Array.isArray(next)) {
      if (next.length < end)
        samples.set(sample, new Set(previous.inputs.gapSamples.get(sample)));
      for (let i = start; i < Math.min(next.length, end); i++)
        rows.add(collection + '/' + i);
    }
    referenced.set(collection, rows);
  }
  for (const field of [...current.paths, ...current.submitted]) {
    for (const path of [...ancestorsOf(field), field]) {
      const row = arrayRow(path);
      if (!row) continue;
      const gap = gaps.get(row.collection);
      if (!gap || row.index < gap.start || row.index >= gap.end) continue;
      const rows = referenced.get(row.collection) ?? new Set<string>();
      rows.add(path);
      referenced.set(row.collection, rows);
    }
  }
  // Only relative template bindings repeat. An absolute editor may
  // target the sample itself without applying to any other row.
  for (const [sample, suffixes] of previous.inputs.gapSamples) {
    const { collection, index } = arrayRow(sample)!;
    for (const row of referenced.get(collection) ?? [])
      if (arrayRow(row)!.index <= index)
        for (const suffix of suffixes) old.add(row + suffix);
  }
  return referenced;
}

function protectInputs(
  previous: SurfaceSnapshot,
  components: Map<string, JsonObject>,
  scopes: Map<string, IndexScope>,
  data: JsonObject,
) {
  const inputs = emptyInputs();
  const { submittedDrafts, selections, gapSamples } = inputs;
  const { paths: old, selections: prior } = inputPaths(
    previous.components,
    previous.scopes,
    previous.data,
    previous.inputs.selections,
  );
  // A confirmation action can retain a selection without mounting its picker or list.
  for (const path of previous.inputs.selections) prior.add(path);
  for (const path of prior)
    if (!equal(lookup(previous.data, path), lookup(data, path)))
      prior.delete(path);
  const current = inputPaths(components, scopes, data, prior);
  for (const path of current.selections) selections.add(path);
  const gaps = referencedGapRows(old, previous, data, current, gapSamples);
  if (gaps.size) {
    // Resolve the actual editor paths so submissions of a parent object
    // or a selected child use the same rules as declared rows.
    const expanded = inputPaths(
      previous.components,
      previous.scopes,
      previous.data,
      previous.inputs.selections,
      gaps,
      gapSamples,
    );
    for (const path of expanded.paths) old.add(path);
  }
  for (const path of previous.inputs.submittedDrafts) old.add(path);
  const candidates = new Set(old);
  // A row created by a closed editor may still be mounted in the list.
  for (const path of prior) if (current.paths.has(path)) candidates.add(path);
  // Builder inputs can also be consumed directly by action contexts.
  if (object(previous.data.inputs)) {
    for (const key of Object.keys(previous.data.inputs)) {
      const path = '/inputs/' + key.replaceAll('~', '~0').replaceAll('/', '~1');
      candidates.add(path);
    }
  }
  // Reading one selected item still depends on the entire edited selection.
  const submittedParents = new Set<string>();
  for (const field of current.submitted)
    for (const parent of ancestorsOf(field)) submittedParents.add(parent);
  const parents = new Set<string>();
  for (const path of candidates) {
    // Missing in both declarations still permits a local edit.
    if (equal(lookup(previous.data, path), lookup(data, path))) {
      const ancestors = ancestorsOf(path);
      // A confirmation screen may remove an editor but still submit its
      // value or a containing object. Read-only fields never create drafts.
      if (old.has(path) && !current.paths.has(path)) {
        if (
          !submittedParents.has(path) &&
          !submitsPath(current.submitted, path)
        )
          continue;
        submittedDrafts.add(path);
        if (prior.has(path)) selections.add(path);
      }
      for (const parent of ancestors) {
        // An indexed draft creates a missing or null parent as an array.
        if (
          indexedBelow(path, parent) &&
          lookup(previous.data, parent) == null &&
          object(lookup(data, parent))
        )
          throw new DeclarationError('draft parent may already be an array');
        parents.add(parent);
      }
    }
  }
  return { parents, inputs };
}

function rowId(value: JsonValue): JsonValue | undefined {
  return object(value) && Object.hasOwn(value, 'id') ? value.id : undefined;
}

function dataDiff(
  before: JsonValue | undefined,
  after: JsonValue,
  protectedParents: Set<string>,
  modern: boolean,
  path = '',
): DataChange[] {
  if (equal(before, after)) return [];
  // Keep array positions stable when patching siblings of a live input.
  if (
    protectedParents.has(path) &&
    Array.isArray(before) &&
    Array.isArray(after) &&
    before.length === after.length
  )
    return before.flatMap((item, index) => {
      if (index > 10000) {
        if (!equal(item, after[index]))
          throw new DeclarationError('array index limit exceeded');
        return [];
      }
      const rowPath = `${path}/${index}`;
      const next = after[index]!;
      // Patching just the ID would attach an unsent edit to another row.
      if (protectedParents.has(rowPath) && !equal(rowId(item), rowId(next)))
        throw new DeclarationError('edited row identity changed');
      return dataDiff(item, next, protectedParents, modern, rowPath);
    });
  const creating = before == null && protectedParents.has(path);
  if (object(after) && (creating || object(before))) {
    const left = before ?? {};
    const right = after;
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
      !protectedParents.has(path)
    )
      return [{ path, value: clone(right) }];
    const keys = [
      ...new Set([...Object.keys(left), ...Object.keys(right)]),
    ].sort(modern ? compareKeys : undefined);
    if (creating) {
      // A numeric first write would create an array on a client with no draft.
      const first = keys.findIndex((key) => !isArrayIndex(key));
      if (first < 0)
        throw new DeclarationError('cannot create a protected object');
      if (first > 0) keys.unshift(...keys.splice(first, 1));
    }
    return keys.flatMap((key) => {
      const escaped = key.replaceAll('~', '~0').replaceAll('/', '~1');
      const childPath = `${path}/${escaped}`;
      if (!Object.hasOwn(right, key)) return [{ path: childPath }];
      return dataDiff(
        Object.hasOwn(left, key) ? left[key] : undefined,
        right[key]!,
        protectedParents,
        modern,
        childPath,
      );
    });
  }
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
    const { components, scopes } = flatten(
      this.version,
      declaration.root,
      declaration.catalogId,
      sites,
    );
    let previous = this.surfaces.get(surfaceId);
    const messages: A2UIMessage[] = [];
    let inputs = emptyInputs();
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
      const protection =
        this.version === '1.0'
          ? protectInputs(previous, components, scopes, declaration.data)
          : { parents: new Set<string>(), inputs };
      inputs = protection.inputs;
      const protectedParents = protection.parents;
      for (const change of dataDiff(
        previous.data,
        declaration.data,
        protectedParents,
        this.version === '1.0',
      )) {
        if (protectedParents.has(change.path))
          throw new DeclarationError('replacement would reset an input');
        messages.push(wire.data(change.path, change.value));
      }
      const localKeys = [
        ...new Set([
          ...Object.keys(previous.locals),
          ...Object.keys(declaration.locals),
        ]),
      ].sort(this.version === '1.0' ? compareKeys : undefined);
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
      scopes,
      inputs,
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
