import {
  DataModel,
  DataContext,
  type ComponentModel,
  batchWrite,
  peekValue,
  setValue,
  signal,
  type Signal,
} from '@a2ui/web_core';
import {
  SessionFault,
  changedDuplicateRowGroups,
  replacedRowValue,
  dataPath,
  isArrayIndex,
  jsonStringBytes,
  materializeJson,
  measureJson,
  planDataPatch,
  type JsonKeyPolicy,
  type RenderBudget,
} from '@omochi-ui/core/browser';

import { limitDateTime } from './clock.js';
import { validateExpansion } from './expansion.js';

const modelLimit = 16 * 1024 * 1024;
const draftLimit = 4 * 1024 * 1024;
const blockedEditorLimit = 64 * 1024;
const overflowWords = 1024;
const overflowOwnerBudget = 16 * 1024;
const ownerEncoder = new TextEncoder();
const ownerDecoder = new TextDecoder();

// The fallback only answers whether an ID might still guard a draft.
// Collisions keep a restriction in force until its rebind can be verified.
function overflowBits(
  id: string,
  path: string,
  scope: string,
): [number, number] {
  let first = 2166136261;
  let second = 5381;
  for (const value of [id, '\u0000', path, '\u0000', scope]) {
    for (let i = 0; i < value.length; i++) {
      const ch = value.charCodeAt(i);
      first = Math.imul(first ^ ch, 16777619);
      second = Math.imul(second, 33) ^ ch;
    }
  }
  const mask = overflowWords * 32 - 1;
  return [first & mask, second & mask];
}
function hasOverflowMember(
  buffer: Uint8Array,
  used: number,
  member: Uint8Array,
): boolean {
  for (let start = 0; start < used;) {
    const end = buffer.indexOf(10, start) + 1;
    if (
      end - start === member.length &&
      member.every((byte, index) => byte === buffer[start + index])
    )
      return true;
    start = end;
  }
  return false;
}

const fieldLimit = 10000;

export function pointer(path: string) {
  return dataPath(path, true, true)
    .map((key) => '/' + key.replaceAll('~', '~0').replaceAll('/', '~1'))
    .join('');
}

export function inputPath(context: DataContext, value: unknown) {
  if (
    value &&
    typeof value === 'object' &&
    '@path' in value &&
    typeof value['@path'] === 'string'
  )
    return pointer(context.resolvePath(value['@path']));
}

function parentPath(path: string) {
  return path.slice(0, path.lastIndexOf('/'));
}

function fillsMapRow(
  row: string,
  write: string,
  before: unknown,
  after: unknown,
  collection: unknown,
) {
  return (
    before === null &&
    fillsVacantRow(row, write, before, after != null) &&
    collection != null &&
    typeof collection === 'object' &&
    !Array.isArray(collection)
  );
}

function fillsVacantRow(
  row: string,
  write: string,
  before: unknown,
  populated: boolean,
) {
  return row !== write && covers(row, write) && before == null && populated;
}

function covers(parent: string, path: string) {
  return path === parent || path.startsWith(parent + '/');
}

function overlaps(a: string, b: string) {
  return covers(a, b) || covers(b, a);
}

function recordId(v: unknown) {
  return typeof v === 'string' || typeof v === 'number' ? v : undefined;
}

// A map key is independent of its siblings even if the editor lives
// outside the template.
function dictionary(parent: string, collections?: ReadonlySet<string>) {
  return (
    parent === '/$local' || parent === '/inputs' || !!collections?.has(parent)
  );
}

type ModelRead = (path: string) => unknown;

function replacedOwnerRow(
  row: string,
  before: ModelRead,
  after: ModelRead,
  maps: ReadonlySet<string>,
  write?: string,
  inRow = false,
  temporaryId?: string,
) {
  const next = after(row);
  if (next === undefined) return true;
  for (let record = row; ; record = parentPath(record)) {
    const previous = before(record);
    const current = record === row ? next : after(record);
    const parent = parentPath(record);
    const fills =
      write !== undefined &&
      fillsVacantRow(record, write, previous, current != null);
    const keepsVacancy =
      fills &&
      ((previous === null &&
        maps.has(parent) &&
        !Array.isArray(before(parent))) ||
        (inRow && Array.isArray(before(parent))));
    if (
      !keepsVacancy &&
      ((record === row && replacedRowValue(previous, current)) ||
        Array.isArray(previous) !== Array.isArray(current) ||
        (!dictionary(record, maps) &&
          temporaryId !== record + '/id' &&
          recordId(before(record + '/id')) !== recordId(after(record + '/id'))))
    )
      return true;
    if (!record) return false;
  }
}

function affectedIdPath(
  update: string,
  before: DataModel,
  live: DataModel,
  value: unknown,
) {
  const parent = parentPath(update);
  // A template added after an edit cannot change the edit's record boundary.
  if (dictionary(parent)) return update;
  const id = recordId(before.get(update));
  // An edit to the ID itself never transfers ownership to the local ID.
  // Removing a local-only ID can also cancel the row that contained it.
  const removed =
    before.get(parent) == null && recordId(live.get(update)) !== undefined;
  return id !== recordId(value) || removed ? parent : update;
}

export type DraftOwner = {
  template: string;
  binding: string;
  row: string;
};
type Owners = readonly DraftOwner[];
type TemplateScope = {
  id: string;
  owners: Owners;
  path: string;
  vacantRows: ReadonlySet<string>;
  maps: ReadonlySet<string>;
  mounts: number;
};

function sameRows(a: Owners, b: Owners) {
  return (
    a.length === b.length && a.every((owner, i) => owner.row === b[i]!.row)
  );
}

// A static child inherits its parent's path. A template edge introduces a
// new owner even when its row has exactly the same path as its parent.
function foreignInput(
  context: DataContext,
  reads: (string | null)[],
  templateParents: ReadonlyMap<DataContext, TemplateScope>,
  edits: Map<string, Draft>,
  inactive: ReadonlySet<string>,
) {
  if (!edits.size || !reads.length) return false;
  const rows: string[] = [];
  for (let c: DataContext | undefined = context; c; c = c.parent)
    if (
      c.path !== '/' &&
      (c.path !== c.parent?.path || (c.parent && templateParents.has(c.parent)))
    )
      rows.push(pointer(c.path));
  if (!rows.length) return false;
  rows.reverse();
  for (const read of reads) {
    // An unknown dependency (computed interpolation) cannot claim
    // the whole-list exception merely because it might read any path.
    const path = read ?? '';
    for (const [key, edit] of edits) {
      if (inactive.has(key) || !overlaps(path, key)) continue;
      for (const [index, { row }] of edit.owners.entries()) {
        const reader = rows[index];
        if (reader === undefined || reader === row) continue;
        // A whole-list save carries each input under its own row.
        if (
          read === null ||
          !covers(path, reader) ||
          !covers(path, row) ||
          !covers(row, key)
        )
          return true;
      }
    }
  }
  return false;
}

// Build a sparse read-only view for sizing. Copy just the containers on
// affected paths, once per container. Leave gaps unexpanded and payloads
// shared until planDataPatch has admitted the complete normalized message.
function overlay(
  base: unknown,
  edits: Iterable<[string, { value: unknown }]>,
  restore: Iterable<string> = [],
) {
  const owned = new WeakSet<object>();
  function put(
    node: unknown,
    parts: readonly string[],
    i: number,
    value: unknown,
  ): unknown {
    if (i === parts.length) return value;
    if (value === undefined && (!node || typeof node !== 'object')) return node;
    const key = parts[i]!;
    const parent =
      node && typeof node === 'object' ? node : isArrayIndex(key) ? [] : {};
    const copy = (
      owned.has(parent)
        ? parent
        : Array.isArray(parent)
          ? parent.slice()
          : { ...parent }
    ) as Record<string, unknown>;
    owned.add(copy);
    const next = put(
      Object.hasOwn(copy, key) ? copy[key] : undefined,
      parts,
      i + 1,
      value,
    );
    if (next === undefined) {
      delete copy[key];
      if (Array.isArray(copy) && Number(key) === copy.length - 1) {
        // A hole in the middle keeps its index. Undoing a local append
        // must not turn it into a trailing wire null.
        while (copy.length && !Object.hasOwn(copy, copy.length - 1)) copy.pop();
      }
    } else copy[key] = next;
    return copy;
  }
  let root = base;
  for (const [path, edit] of edits)
    root = put(root, dataPath(path, true, true), 0, edit.value);
  for (const row of restore)
    root = put(root, dataPath(row, true, true), 0, lookup(base, row));
  return root;
}

function lookup(root: unknown, path: string) {
  let current = root;
  for (const part of dataPath(path, true, true)) {
    if (!current || typeof current !== 'object') return undefined;
    if (Object.hasOwn(current, part))
      current = (current as Record<string, unknown>)[part];
    else if (
      Array.isArray(current) &&
      isArrayIndex(part) &&
      Number(part) < current.length
    )
      current = null;
    else return undefined;
  }
  return current;
}

function equal(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (
    !a ||
    !b ||
    typeof a !== 'object' ||
    typeof b !== 'object' ||
    Array.isArray(a) !== Array.isArray(b)
  )
    return false;
  if (Array.isArray(a) && Array.isArray(b)) {
    // Only visit present indices. Gaps will materialize as JSON nulls.
    return (
      a.length === b.length &&
      a.every((v, i) => equal(v ?? null, b[i] ?? null)) &&
      b.every((v, i) => i in a || v == null)
    );
  }
  return (
    Object.keys(a).length === Object.keys(b).length &&
    Object.entries(a).every(
      ([key, v]) =>
        Object.hasOwn(b, key) && equal(v, (b as Record<string, unknown>)[key]),
    )
  );
}

type Ownership = {
  owners: Owners;
  maps: ReadonlySet<string>;
  localIds: ReadonlyMap<string, ReturnType<typeof recordId>>;
  vacantRows: ReadonlySet<string>;
};
type Rule = Pick<ComponentModel, 'type' | 'properties'>;
type Binding = {
  saved?: ReturnType<typeof saveRule>;
  id: string;
  base: string;
  index?: number;
  path: string;
  owners: Owners;
  key: string;
};
type Editor = Binding & Ownership;
type OverflowOwner = {
  path: string;
  templates: readonly string[];
  collections: readonly string[];
  baseOverride?: string;
  bytes: number;
  members: Uint8Array;
  used: number;
};

function* overflowMembers({ members, used }: OverflowOwner) {
  for (let start = 0; start < used;) {
    const end = members.indexOf(10, start) + 1;
    const keys = JSON.parse(
      ownerDecoder.decode(members.subarray(start, end - 1)),
    ) as string[];
    yield { start, end, keys };
    start = end;
  }
}

function overflowRows(owner: OverflowOwner, keys: readonly string[]) {
  return owner.collections.map(
    (collection, index) =>
      (collection === '/' ? '' : collection) + '/' + keys[index],
  );
}

type Draft = Ownership & {
  value: unknown;
  bytes: number;
  editors: Map<string, Editor>;
  capacityBlocked?: 'tracked' | 'unknown';
};

function choiceValues(options: { value: string }[]) {
  return new Set(options.map((item) => item.value));
}

function constrained({ type, properties }: Rule) {
  return (
    ['ChoicePicker', 'DateTimeInput', 'Slider'].includes(type) ||
    (type === 'TextField' && properties.variant === 'number')
  );
}

// A component ID may be reused for a confirmation label. Keep only the
// last input's restrictions, including paths to dynamic date bounds.
function saveRule({ type, properties }: Rule) {
  const props = Object.fromEntries(
    ['variant', 'options', 'min', 'max', 'steps', 'enableDate', 'enableTime']
      .filter((key) => properties[key] !== undefined)
      .map((key) => [key, properties[key]]),
  );
  if (type === 'ChoicePicker')
    props.options = [...choiceValues(properties.options)].map((value) => ({
      value,
    }));
  return {
    type,
    properties: props,
    bytes: measureJson(props, 'literal').byteSize,
  };
}

function reportEditorError(context: DataContext, error: SessionFault) {
  const surface = context.surface;
  if (surface)
    void surface.dispatchError({
      code:
        error.code === 'CapacityExceeded'
          ? 'CAPACITY_EXCEEDED'
          : 'VALIDATION_FAILED',
      surfaceId: surface.id,
      message: error.message,
    });
}

// Recover a decimal tick before subtracting nearly equal endpoints.
// Keep the floating-point result for values produced by the slider itself.
function onSliderTick(min: number, max: number, steps: number, value: number) {
  if (value === min || value === max) return true;
  const index = Math.round(((value - min) / (max - min)) * steps);
  if (
    !Number.isSafeInteger(index) ||
    !Number.isSafeInteger(steps) ||
    index <= 0 ||
    index >= steps
  )
    return false;
  const tick = min + (index / steps) * (max - min);
  const error = Math.abs(tick - value);
  if (
    error <=
    Math.min(
      Number.EPSILON * Math.max(Math.abs(min), Math.abs(max)) * 8,
      ((max - min) / steps) * 1e-6,
    )
  )
    return true;
  for (let scale = 1; scale <= 1e15; scale *= 10) {
    const lo = Math.round(min * scale),
      hi = Math.round(max * scale);
    if (Math.abs(lo) + Math.abs(hi) > Number.MAX_SAFE_INTEGER) break;
    if (lo / scale !== min || hi / scale !== max) continue;
    const n = BigInt(hi - lo) * BigInt(index),
      d = BigInt(steps);
    if (n % d === 0n) return (lo + Number(n / d)) / scale === value;
  }
  return false;
}

// Re-read the declaration and resolve relative bounds in the editor's row.
// The editor can be unmounted by the time a confirmation screen submits.
function validInput(context: DataContext, editor: Binding) {
  const { path } = editor;
  const surface = context.surface;
  const component = editor.saved ?? surface?.componentsModel.get(editor.id);
  if (!surface || !component) return true;
  const props = component.properties;
  const data = new DataContext(surface, editor.base, editor.index);
  if (!editor.saved && inputPath(data, props.value) !== path) return true;
  const value = data.dataModel.get<unknown>(path);
  // Absence is handled by the form's required check.
  if (value == null) return true;
  switch (component.type) {
    case 'TextField':
      return (
        props.variant !== 'number' ||
        value === '' ||
        Number.isFinite(value) ||
        (typeof value === 'string' &&
          // HTML number inputs sanitize whitespace and a leading + to ''.
          /^-?(?:\d+|\d*\.\d+)(?:e[+-]?\d+)?$/i.test(value) &&
          Number.isFinite(Number(value)))
      );
    case 'Slider': {
      const min = props.min ?? 0;
      if (typeof value !== 'number' || value < min || value > props.max)
        return false;
      if (!props.steps || props.max === min) return true;
      return onSliderTick(min, props.max, props.steps, value);
    }
    case 'ChoicePicker': {
      const options = choiceValues(props.options);
      return (
        Array.isArray(value) &&
        (props.variant === 'multipleSelection' || value.length <= 1) &&
        new Set(value).size === value.length &&
        value.every((item) => options.has(item))
      );
    }
    case 'DateTimeInput': {
      if (value === '') return true;
      if (typeof value !== 'string') return false;
      const min = data.resolveDynamicValue(props.min);
      const max = data.resolveDynamicValue(props.max);
      if (
        (props.min !== undefined && typeof min !== 'string') ||
        (props.max !== undefined && typeof max !== 'string')
      )
        return false;
      return (
        limitDateTime(value, {
          enableDate: props.enableDate,
          enableTime: props.enableTime,
          min,
          max,
        }) === value
      );
    }
    default:
      return true;
  }
}

type Field = Ownership & {
  path: string;
  editor?: Pick<Editor, 'id' | 'base'>;
  mounted: boolean;
  revision: Signal<number>;
  incomplete: boolean;
};

function clearFieldOwnership(field: Field) {
  field.localIds = new Map();
  field.maps = new Set();
  field.vacantRows = new Set();
}

function inherited(edits: Map<string, Draft>, base: DataModel, path: string) {
  for (let at = path; at;) {
    at = parentPath(at);
    const ancestor = edits.get(at);
    if (ancestor) return lookup(ancestor.value, path.slice(at.length));
  }
  return base.get<unknown>(path);
}

function dropBranch(edits: Map<string, Draft>, key: string) {
  for (const path of edits.keys()) if (covers(key, path)) edits.delete(path);
}

// A template has one declaration even if many edited rows use it.
function checkDraftBudget(edits: Map<string, Draft>) {
  const seen = new Set<ReturnType<typeof saveRule>>();
  let total = 0;
  function count(draft: Draft) {
    total += draft.bytes;
    for (const { saved } of draft.editors.values()) {
      if (saved && !seen.has(saved)) {
        total += saved.bytes;
        seen.add(saved);
      }
    }
  }
  for (const draft of edits.values()) count(draft);
  if (total > draftLimit) throw new SessionFault('CapacityExceeded');
  return total;
}

function dependencyBytes({
  maps,
  localIds,
  vacantRows,
}: Pick<Ownership, 'maps' | 'localIds' | 'vacantRows'>) {
  let bytes = 0;
  for (const map of maps) bytes += jsonStringBytes(map);
  for (const [id, value] of localIds)
    bytes +=
      jsonStringBytes(id) +
      (typeof value === 'string' ? jsonStringBytes(value) : 8);
  for (const row of vacantRows) bytes += jsonStringBytes(row);
  return bytes;
}

function editorBytes(editor: Editor) {
  return jsonStringBytes(editor.key) + dependencyBytes(editor);
}

// A standalone draft can outlive a constraint contributed by a template row.
function reviseEditors(
  edits: Map<string, Draft>,
  revise: (editor: Editor) => Editor | undefined,
) {
  let changed = false;
  for (const [path, draft] of edits) {
    let bytes = draft.bytes;
    const editors = new Map<string, Editor>();
    let revised = false;
    for (const editor of draft.editors.values()) {
      const next = revise(editor);
      if (next) editors.set(next.key, next);
      if (next !== editor) {
        bytes += (next ? editorBytes(next) : 0) - editorBytes(editor);
        revised = true;
      }
    }
    if (revised) {
      edits.set(path, { ...draft, bytes, editors });
      changed = true;
    }
  }
  if (changed) checkDraftBudget(edits);
  return changed;
}

function dropEditors(
  edits: Map<string, Draft>,
  expired: (editor: Editor) => boolean,
) {
  reviseEditors(edits, (editor) => (expired(editor) ? undefined : editor));
}

function remember(
  edits: Map<string, Draft>,
  base: DataModel,
  path: string,
  value: unknown,
  {
    owners,
    maps,
    localIds,
    vacantRows,
    editors,
    capacityBlocked,
  }: Omit<Draft, 'bytes' | 'value'>,
) {
  const original = inherited(edits, base, path);
  if (equal(original, value)) {
    edits.delete(path);
    return;
  }
  let bytes = jsonStringBytes(path) + measureJson(value, 'literal').byteSize;
  for (const editor of editors.values()) bytes += editorBytes(editor);
  for (const { template, binding, row } of owners)
    bytes +=
      jsonStringBytes(template) +
      jsonStringBytes(binding) +
      jsonStringBytes(row);
  bytes += dependencyBytes({ maps, localIds, vacantRows });
  // Reuse every unchanged subtree of the detached baseline, including
  // siblings nested inside list selections. Do not retain old baselines.
  function retain(next: unknown, old: unknown): unknown {
    if (equal(next, old)) {
      bytes -= measureJson(next, 'literal').byteSize;
      return old;
    }
    if (Array.isArray(next))
      return next.map((child, i) =>
        retain(child, Array.isArray(old) ? old[i] : undefined),
      );
    if (next && typeof next === 'object')
      return Object.fromEntries(
        Object.entries(next).map(([key, child]) => [
          key,
          retain(
            child,
            old && typeof old === 'object' && Object.hasOwn(old, key)
              ? (old as Record<string, unknown>)[key]
              : undefined,
          ),
        ]),
      );
    return next;
  }
  const stored = retain(value, original);
  if (!edits.has(path) && edits.size >= fieldLimit)
    throw new SessionFault('CapacityExceeded');
  const draft = {
    value: stored,
    bytes,
    owners,
    maps,
    localIds,
    vacantRows,
    editors,
    capacityBlocked,
  };
  edits.set(path, draft);
}

// A pre-existing gap can still own an edit. A row that becomes a gap cannot.
function missingRow(next: unknown, previouslyEmpty: boolean) {
  return next === undefined || (next === null && !previouslyEmpty);
}

// When an update makes two anonymous rows identical either position
// could represent the old record. Invalidate both, regardless of patch order.
function invalidatedBranches(
  before: DataModel,
  paths: Iterable<string>,
  after: unknown,
  live: DataModel,
  writing: boolean,
  collections: ReadonlySet<string>,
) {
  const rows = new Set<string>();
  const identifiedGroups = new Map<string, ReadonlySet<string>>();
  const arrays = new Set<string>();
  for (const path of paths) {
    let prefix = '';
    for (const key of path.split('/').filter(Boolean)) {
      const siblings = before.get<unknown>(prefix);
      // A draft may create or delete the container. Reject a shape that
      // would reinterpret a confirmed numeric map key as an array index.
      const local = live.get<unknown>(prefix);
      if (
        writing &&
        (local == null
          ? siblings != null
          : typeof local !== 'object' ||
            Array.isArray(local) !== Array.isArray(lookup(after, prefix)))
      ) {
        rows.add(prefix);
        break;
      }
      if (Array.isArray(siblings)) arrays.add(prefix);
      prefix += '/' + key;
    }
    // Whole-array replacement and leaf updates have the same ambiguity.
    for (const collection of collections)
      for (
        let parent = collection;
        covers(path, parent);
        parent = parentPath(parent)
      ) {
        arrays.add(parent);
        if (parent === path) break;
      }
  }
  for (const parent of arrays) {
    for (const group of changedDuplicateRowGroups(
      parent,
      before.get(parent),
      lookup(after, parent),
    )) {
      if (!group.identified) {
        for (const row of group.rows) rows.add(row);
      } else if (group.rows.some((row) => collections.has(row))) {
        const members = new Set(group.rows);
        for (const row of members) identifiedGroups.set(row, members);
      }
    }
  }
  return { rows, identifiedGroups };
}

function invalidatedBranch(
  path: string,
  maps: ReadonlySet<string>,
  rows: ReadonlySet<string>,
  identified: ReadonlyMap<string, ReadonlySet<string>>,
) {
  for (let record = path; ; record = parentPath(record)) {
    if (rows.has(record)) return true;
    const group = identified.get(record);
    if (group) for (const map of maps) if (group.has(map)) return true;
    if (!record) return false;
  }
}

const states = new WeakMap<DataModel, SurfaceDrafts>();
export function draftsFor(model: DataModel) {
  let state = states.get(model);
  if (!state) states.set(model, (state = new SurfaceDrafts(model)));
  return state;
}

class SurfaceDrafts {
  // Before the first edit the live root already is the confirmed model.
  // Detach it once, then keep only the current changed branches per input.
  private base?: DataModel;
  private edits = new Map<string, Draft>();
  private inactive: ReadonlySet<string> = new Set();
  private draftBytes?: number;

  private installEdits(edits: Map<string, Draft>) {
    this.edits = edits;
    this.draftBytes = undefined;
    if (
      this.overflow &&
      ![...edits.values()].some((draft) => draft.capacityBlocked)
    )
      this.overflow = undefined;
    if (this.blockedEditors.size) {
      const paths = [...edits.keys()];
      for (const [key, editor] of this.blockedEditors)
        if (!paths.some((path) => overlaps(path, editor.path)))
          this.clearBlockedEditor(key);
    }
  }
  private fields = new Set<Field>();
  private liveBytes?: number;
  private writing = false;
  private installingRoot?: { target: string; remount: boolean };
  private version = 0;
  private source: Owners = [];
  private constraints = new Set<Binding>();
  private blockedEditors = new Map<string, Editor>();
  private blockedEditorBytes = 0;
  private overflow?: {
    bits: Uint32Array;
    owners: Map<string, OverflowOwner>;
    ownerBytes: number;
  };

  private retainOverflowOwners(
    edits: Map<string, Draft>,
    retain: (owner: OverflowOwner, rows: readonly string[]) => boolean,
    overflow = this.overflow,
  ) {
    if (!overflow) return;
    const owners = new Map<string, OverflowOwner>();
    const guarded = new Set<string>();
    let ownerBytes = 0;
    for (const [key, owner] of overflow.owners) {
      if (edits.get(owner.path)?.capacityBlocked !== 'tracked') continue;
      let copy: Uint8Array | undefined;
      let used = 0;
      for (const member of overflowMembers(owner)) {
        if (!retain(owner, overflowRows(owner, member.keys))) {
          // The old buffer belongs to the admitted state until this update
          // commits. Allocate at most its existing capacity for the plan.
          if (!copy) copy = owner.members.slice();
          continue;
        }
        copy?.set(owner.members.subarray(member.start, member.end), used);
        used += member.end - member.start;
      }
      if (!used) continue;
      guarded.add(owner.path);
      const members = copy?.slice(0, used) ?? owner.members;
      owners.set(key, copy ? { ...owner, members, used } : owner);
      ownerBytes += owner.bytes + members.length;
    }
    for (const [path, draft] of edits)
      if (draft.capacityBlocked === 'tracked' && !guarded.has(path))
        edits.set(path, { ...draft, capacityBlocked: undefined });
    return { ...overflow, owners, ownerBytes };
  }

  private clearBlockedEditor(key: string) {
    const editor = this.blockedEditors.get(key);
    if (!editor) return;
    this.blockedEditorBytes -= editorBytes(editor);
    this.blockedEditors.delete(key);
  }
  private templates = new Map<DataContext, TemplateScope>();
  private templateScopes = new Map<string, TemplateScope>();
  private mountedTemplates = new Set<TemplateScope>();
  private mountedLayouts = new Map<
    string,
    Map<DataContext, () => number | boolean>
  >();

  bindLayout(
    context: DataContext,
    id: string,
    selected: () => number | boolean,
  ) {
    const key = JSON.stringify([id, pointer(context.path)]);
    const views = this.mountedLayouts.get(key) ?? new Map();
    this.mountedLayouts.set(key, views);
    views.set(context, selected);
    return () => {
      views.delete(context);
      if (!views.size) this.mountedLayouts.delete(key);
    };
  }

  private templateOwners(context: DataContext): Owners {
    for (let child = context; child.parent; child = child.parent) {
      const parent = this.templates.get(child.parent);
      if (parent)
        return [
          ...parent.owners,
          {
            template: parent.id,
            binding: parent.path || '/',
            row: child.path,
          },
        ];
    }
    return [];
  }
  private surface?: DataContext['surface'];
  private resolvedCollections?: ReadonlySet<string>;

  bindTemplate(
    context: DataContext,
    id: string,
    owners: Owners,
    binding: string,
  ) {
    this.surface = context.surface;
    const key = JSON.stringify([id, owners]);
    const path = pointer(context.resolvePath(binding));
    const previous = this.templateScopes.get(key);
    const scope =
      previous?.path === path
        ? previous
        : {
            id,
            owners,
            path,
            vacantRows: this.vacantOwners(owners),
            maps: new Set([path, ...this.ownership(path, owners).maps]),
            mounts: 0,
          };
    scope.mounts++;
    this.mountedTemplates.add(scope);
    this.templates.set(context, scope);
    this.templateScopes.set(key, scope);
    this.resolvedCollections = undefined;
    return () => {
      if (--scope.mounts === 0) this.mountedTemplates.delete(scope);
      this.templates.delete(context);
    };
  }

  // Keep only paths actually displayed. A hidden definition cannot acquire
  // a new collection just because its children binding changed.
  private collections(): ReadonlySet<string> {
    return (this.resolvedCollections ??= new Set(
      Array.from(this.templateScopes.values(), (scope) => scope.path),
    ));
  }

  private ownershipCollections(live = this.collections()) {
    // Preserve the collection roles captured by surviving drafts.
    const collections = new Set(live);
    for (const draft of this.edits.values()) {
      for (const map of draft.maps) collections.add(map);
      for (const editor of draft.editors.values())
        for (const map of editor.maps) collections.add(map);
    }
    for (const field of this.fields)
      if (field.incomplete) for (const map of field.maps) collections.add(map);
    for (const editor of this.blockedEditors.values())
      for (const map of editor.maps) collections.add(map);
    for (const scope of this.templateScopes.values())
      for (const map of scope.maps) collections.add(map);
    return collections;
  }

  private vacantOwners(owners: Owners): ReadonlySet<string> {
    const confirmed = this.base ?? this.model;
    const wasVacant = (row: string) => {
      if (this.model.get(row) == null) return true;
      let retained = false;
      for (const [path, edit] of this.edits) {
        retained ||= edit.vacantRows.has(row);
        const relative = edit.owners.some((owner) => owner.row === row);
        if (
          !relative &&
          ((covers(row, path) && edit.value != null) ||
            (covers(path, row) &&
              lookup(edit.value, row.slice(path.length)) != null))
        )
          return false;
      }
      return retained;
    };
    return new Set(
      owners
        .filter(
          ({ row }) =>
            Array.isArray(this.model.get(parentPath(row))) &&
            (confirmed.get(row) === null ||
              (confirmed.get(row) === undefined && wasVacant(row))),
        )
        .map(({ row }) => row),
    );
  }

  // A sibling edited after an ID change belongs to the displayed record.
  private ownership(
    path: string,
    owners: Owners,
    collections: ReadonlySet<string> = this.collections(),
  ): Ownership {
    const localIds = new Map<string, ReturnType<typeof recordId>>();
    // Enclosing rows belong only to this binding. The resolved List paths
    // can be shared by all constraints captured during the same write.
    const maps = new Set(owners.map(({ row }) => parentPath(row)));
    for (let record of [path, ...owners.map((owner) => owner.row)]) {
      for (;;) {
        const id = record + '/id';
        if (collections.has(record)) maps.add(record);
        else if (
          this.base &&
          !dictionary(record, maps) &&
          id !== path &&
          recordId(this.base.get(id)) !== recordId(this.model.get(id))
        )
          localIds.set(id, recordId(this.model.get(id)));
        if (!record) break;
        record = parentPath(record);
      }
    }
    return { localIds, maps, owners, vacantRows: this.vacantOwners(owners) };
  }

  // Capture the collection roles when the constraint starts guarding an edit.
  private retain(
    editor: Binding | Editor,
    collections?: ReadonlySet<string>,
  ): Editor {
    return 'maps' in editor
      ? editor
      : {
          ...editor,
          ...this.ownership(editor.path, editor.owners, collections),
        };
  }

  // Other writes to the public model have no implicit template owner.
  bindEditor(
    context: DataContext,
    owners: Owners,
    id?: string,
    rejected?: (value: unknown) => void,
  ) {
    const set = context.set;
    const field = id ? context.surface?.componentsModel.get(id) : undefined;
    const path = inputPath(context, field?.properties.value);
    let cleanup: (() => void) | undefined;
    if (field && path !== undefined && constrained(field)) {
      this.surface = context.surface;
      const binding = {
        path,
        id: field.id,
        base: context.path,
        index: context.explicitIndex,
        owners,
      };
      // An exact tuple keeps space for more blocked bindings without
      // storing property names once per registration.
      const key = JSON.stringify([
        path,
        field.id,
        binding.base,
        binding.index,
        ...owners.map(({ template, row, binding }) => [template, row, binding]),
      ]);
      const editor = { ...binding, key };
      // Each new editor has no saved rule. Charge just its own binding
      // once per overlapping draft, after admitting the complete addition.
      const targets: [string, Draft][] = [];
      for (const [key, draft] of this.edits)
        if (overlaps(path, key) && !draft.editors.has(editor.key))
          targets.push([key, draft]);
      if (targets.length) {
        const retained = this.retain(editor);
        const bytes = editorBytes(retained);
        const total =
          (this.draftBytes ?? checkDraftBudget(this.edits)) +
          bytes * targets.length;
        if (total > draftLimit) {
          // Retain one editor identity across the affected drafts, even
          // after its view unmounts. Rebinding can then release the block.
          const previous = this.blockedEditors.get(editor.key);
          const needed =
            this.blockedEditorBytes +
            bytes -
            (previous ? editorBytes(previous) : 0);
          if (
            needed <=
            blockedEditorLimit - overflowWords * 4 - overflowOwnerBudget
          ) {
            this.blockedEditors.set(editor.key, retained);
            this.blockedEditorBytes = needed;
          } else {
            const overflow = (this.overflow ??= {
              bits: new Uint32Array(overflowWords),
              owners: new Map(),
              ownerBytes: 0,
            });
            const templates = editor.owners.map(({ template }) => template);
            const collections = editor.owners.map(({ binding }) => binding);
            const base = pointer(editor.base);
            const baseOverride =
              base === (editor.owners.at(-1)?.row ?? '') ? undefined : base;
            const members = ownerEncoder.encode(
              JSON.stringify(
                editor.owners.map(({ row }) =>
                  row.slice(row.lastIndexOf('/') + 1),
                ),
              ) + '\n',
            );
            for (const [target, draft] of targets) {
              // A relative binding can only overlap from a prefix of the
              // draft or from inside it. Deeper bases can share one marker.
              const scope = covers(target, base)
                ? 'descendant'
                : covers(base, target)
                  ? base
                  : 'disjoint';
              for (const key of ['any', scope])
                for (const bit of overflowBits(editor.id, target, key))
                  overflow.bits[bit >>> 5] =
                    overflow.bits[bit >>> 5]! | (1 << (bit & 31));
              draft.capacityBlocked ??= 'tracked';
              if (draft.capacityBlocked !== 'unknown') {
                const key = JSON.stringify([
                  target,
                  templates,
                  collections,
                  baseOverride,
                ]);
                const prior = overflow.owners.get(key);
                if (
                  prior &&
                  hasOverflowMember(prior.members, prior.used, members)
                )
                  continue;
                const bytes = prior ? 0 : 64 + jsonStringBytes(key) * 2;
                const required = (prior?.used ?? 0) + members.length;
                const capacity = prior?.members.length ?? 0;
                const available =
                  overflowOwnerBudget - overflow.ownerBytes - bytes + capacity;
                if (required > available) {
                  // Keep the rebind guard if its owner chain cannot be
                  // represented within the reserved memory.
                  draft.capacityBlocked = 'unknown';
                } else {
                  const owner = prior ?? {
                    path: target,
                    templates,
                    collections,
                    baseOverride,
                    bytes,
                    members: new Uint8Array(0),
                    used: 0,
                  };
                  if (required > capacity) {
                    const buffer = new Uint8Array(
                      Math.min(
                        available,
                        Math.max(required, capacity * 2, 128),
                      ),
                    );
                    buffer.set(owner.members.subarray(0, owner.used));
                    owner.members = buffer;
                    overflow.ownerBytes += buffer.length - capacity;
                  }
                  owner.members.set(members, owner.used);
                  owner.used += members.length;
                  if (!prior) {
                    overflow.owners.set(key, owner);
                    overflow.ownerBytes += bytes;
                  }
                }
              }
            }
          }
          reportEditorError(context, new SessionFault('CapacityExceeded'));
        } else {
          for (const [, draft] of targets) {
            draft.editors.set(editor.key, retained);
            draft.bytes += bytes;
          }
          this.draftBytes = total;
          this.clearBlockedEditor(editor.key);
        }
      }
      this.constraints.add(editor);
      cleanup = () => this.constraints.delete(editor);
    }
    context.set = (path, value) => {
      this.source = owners;
      try {
        // The Basic picker toggles against its last selection, including
        // removed options. Keep filtered but still offered choices.
        const choices =
          field?.type === 'ChoicePicker'
            ? choiceValues(field.properties.options)
            : undefined;
        const next =
          choices && Array.isArray(value)
            ? value.filter((item) => choices.has(item))
            : value;
        set.call(context, path, next);
      } catch (error) {
        rejected?.(context.dataModel.get(context.resolvePath(path)));
        if (!rejected || !(error instanceof SessionFault)) throw error;
        reportEditorError(context, error);
      } finally {
        this.source = [];
      }
    };
    return () => {
      cleanup?.();
      context.set = set;
    };
  }

  private projectDrafts(base: unknown, edits: Map<string, Draft>) {
    const confirmed = (path: string) => lookup(base, path);
    const optimistic = overlay(base, edits);
    const foreign = [...edits].filter(([path, edit]) =>
      this.foreignIdentity(path, edit.owners),
    );
    let inactive = new Set<string>();
    let projection = optimistic;
    if (foreign.length === 0) return { optimistic, projection, inactive };
    for (let attempt = 0; attempt <= edits.size; attempt++) {
      const hidden = new Set<string>();
      for (const [key, draft] of edits) {
        if (
          foreign.some(([id]) => {
            const record = parentPath(id);
            if (covers(key, id) || dictionary(record, draft.maps)) return false;
            const current = recordId(lookup(projection, id));
            if (draft.localIds.has(id))
              return current !== draft.localIds.get(id);
            if (
              !covers(record, key) &&
              !draft.owners.some(({ row }) => covers(record, row))
            )
              return false;
            if (
              draft.maps.has(parentPath(record)) &&
              fillsMapRow(
                record,
                id,
                confirmed(record),
                lookup(projection, record),
                confirmed(parentPath(record)),
              )
            )
              return false;
            return current !== recordId(confirmed(id));
          })
        )
          hidden.add(key);
      }
      if (
        inactive.size === hidden.size &&
        [...hidden].every((key) => inactive.has(key))
      )
        return { optimistic, projection, inactive };
      inactive = hidden;
      projection = overlay(
        base,
        [...edits].filter(([key]) => !inactive.has(key)),
      );
    }
    throw new SessionFault('RenderError');
  }

  private foreignIdentity(path: string, owners: Owners) {
    return (
      path.endsWith('/id') &&
      owners.length > 0 &&
      owners.every(({ row }) => !overlaps(row, parentPath(path)))
    );
  }

  // Every recomposition can change the owner of a surviving edit, even
  // when the trigger only changes a template or another collection.
  private projectRemaining(
    base: unknown,
    edits: Map<string, Draft>,
    reset: Set<Field>,
    {
      path,
      collections = this.ownershipCollections(),
      collisions = [],
      ownWrite,
    }: {
      path?: string;
      collections?: ReadonlySet<string>;
      collisions?: ReturnType<typeof invalidatedBranches>[];
      ownWrite?: string;
    } = {},
  ) {
    const previous = this.edits;
    const live = this.model;
    for (;;) {
      const { optimistic, projection, inactive } = this.projectDrafts(
        base,
        edits,
      );
      const before = edits.size;
      const readBefore = (path: string) => live.get(path);
      const readAfter = (path: string) => lookup(projection, path);
      const paths = new Set(path === undefined ? [] : [path]);
      for (const key of previous.keys())
        if (!edits.has(key) || inactive.has(key) !== this.inactive.has(key))
          paths.add(key);
      const collision = invalidatedBranches(
        live,
        paths,
        projection,
        live,
        false,
        collections,
      );
      if (collision.rows.size || collision.identifiedGroups.size)
        collisions.push(collision);
      function ambiguous(row: string, maps: ReadonlySet<string>) {
        return collisions.some(({ rows, identifiedGroups }) =>
          invalidatedBranch(row, maps, rows, identifiedGroups),
        );
      }
      const toggled = (path: string) =>
        edits.has(path) &&
        previous.has(path) &&
        inactive.has(path) !== this.inactive.has(path);
      function expired(path: string, { owners, localIds, maps }: Ownership) {
        if (
          path !== ownWrite &&
          (ambiguous(path, maps) ||
            owners.some(({ row }) => ambiguous(row, maps)))
        )
          return true;
        for (const [id, expected] of localIds)
          if (recordId(lookup(optimistic, id)) !== expected) return true;
        return owners.some(({ row }) => {
          const next = lookup(projection, row);
          const prior = readBefore(row);
          const collection = parentPath(row);
          const indexed = Array.isArray(readBefore(collection));
          if (indexed !== Array.isArray(readAfter(collection))) return true;
          // A row's own value can be suspended with its parent. Other
          // bindings belong to the value or vacant position they saw.
          if (path === row && toggled(path)) return false;
          if (missingRow(next, prior == null)) return true;
          if (
            path !== ownWrite &&
            (prior != null || (indexed && !covers(row, path))) &&
            replacedRowValue(prior, next)
          )
            return true;
          for (let parent = row; ; parent = parentPath(parent)) {
            if (previous.has(parent) && !edits.has(parent))
              return (
                replacedOwnerRow(row, readBefore, readAfter, maps) ||
                !equal(live.get(row), next)
              );
            if (!parent) return false;
          }
        });
      }
      for (const [key, draft] of edits)
        if (expired(key, draft)) edits.delete(key);
      if (edits.size !== before) continue;
      dropEditors(edits, (editor) => expired(editor.path, editor));
      // In-progress controls cannot be suspended like stored drafts. Check
      // every record on both the binding and its enclosing template rows.
      function changedIdentity(target: string, maps: ReadonlySet<string>) {
        for (let record = target; ; record = parentPath(record)) {
          const id = record + '/id';
          if (
            id !== path &&
            !dictionary(record, maps) &&
            recordId(readBefore(id)) !== recordId(readAfter(id))
          )
            return true;
          if (!record) return false;
        }
      }
      for (const field of this.fields)
        if (
          expired(field.path, field) ||
          changedIdentity(field.path, field.maps) ||
          field.owners.some(({ row }) => changedIdentity(row, field.maps))
        )
          reset.add(field);
      return {
        projection,
        inactive,
        ambiguous,
        remount: collisions.length > 0,
      };
    }
  }

  // The component graph updates before React commits its effects.
  private templateVisibility() {
    const surface = this.surface;
    let visible: Set<string> | undefined;
    return ({ id, owners, path, mounts }: TemplateScope) => {
      // An unselected tab can be reachable from the graph but unmounted.
      if (!mounts) return false;
      if (!surface) return true;
      if (!visible) {
        const instances = new Set<string>();
        const layouts = new Map<string, Map<string, Set<number | boolean>>>();
        for (const [key, views] of this.mountedLayouts) {
          const scopes = new Map<string, Set<number | boolean>>();
          for (const [context, read] of views) {
            const owner = JSON.stringify(this.templateOwners(context));
            let active = scopes.get(owner);
            if (!active) scopes.set(owner, (active = new Set()));
            active.add(read());
          }
          layouts.set(key, scopes);
        }
        validateExpansion(
          surface,
          [],
          undefined,
          undefined,
          undefined,
          (template, chain, path) =>
            instances.add(JSON.stringify([template, chain, path])),
          (id, path, owners) =>
            layouts
              .get(JSON.stringify([id, pointer(path)]))
              ?.get(JSON.stringify(owners)),
        );
        visible = instances;
      }
      return visible.has(JSON.stringify([id, owners, path]));
    };
  }

  // The final binding can equal the currently mounted one after several
  // updates in one React commit, so its insertion effect may not run again.
  private restoreMountedTemplates() {
    const visible = this.templateVisibility();
    for (const scope of this.mountedTemplates) {
      const key = JSON.stringify([scope.id, scope.owners]);
      if (this.templateScopes.get(key) !== scope && visible(scope)) {
        this.templateScopes.set(key, scope);
        this.resolvedCollections = undefined;
      }
    }
  }

  private retiringTemplates(replaced: (scope: TemplateScope) => boolean) {
    const retired: string[] = [];
    for (const [key, scope] of this.templateScopes)
      if (replaced(scope)) retired.push(key);
    return retired;
  }

  private retireTemplates(keys: string[]) {
    this.resolvedCollections = undefined;
    for (const key of keys) this.templateScopes.delete(key);
  }

  planComponents(
    components: readonly { id: string; children?: unknown; value?: unknown }[],
  ) {
    if (!this.edits.size && !this.fields.size && !this.templateScopes.size)
      return;
    const changes = new Map(
      components.map((component) => [component.id, component]),
    );
    function moved(
      id: string,
      base: DataContext,
      path: string,
      retireStatic: boolean,
    ) {
      const component = changes.get(id);
      if (!component) return false;
      const next = component.children;
      if (
        !next ||
        typeof next !== 'object' ||
        !('path' in next) ||
        typeof next.path !== 'string'
      )
        return retireStatic;
      return pointer(base.resolvePath(next.path)) !== path;
    }
    const ownerReassigned = (
      template: string,
      binding: string,
      parent: string | undefined,
      retireStatic: boolean,
    ) =>
      changes.has(template) &&
      moved(
        template,
        new DataContext(this.model, parent ?? '/'),
        pointer(binding),
        retireStatic,
      );
    const reassigned = ({ owners }: { owners: Owners }, retireStatic = false) =>
      owners.some(({ template, binding }, index) =>
        ownerReassigned(
          template,
          binding,
          owners[index - 1]?.row,
          retireStatic,
        ),
      );
    const retired = this.retiringTemplates(
      (scope) =>
        reassigned(scope, true) ||
        moved(
          scope.id,
          new DataContext(this.model, scope.owners.at(-1)?.row ?? '/'),
          scope.path,
          true,
        ),
    );
    const edits = new Map(this.edits);
    function rebound(
      model: DataModel,
      editor: Pick<Editor, 'id' | 'base'>,
      path: string,
    ) {
      const next = changes.get(editor.id);
      return (
        next !== undefined &&
        'value' in next &&
        inputPath(new DataContext(model, editor.base), next.value) !== path
      );
    }
    for (const [key, edit] of edits) if (reassigned(edit)) edits.delete(key);
    const saved = new Map<string, ReturnType<typeof saveRule>>();
    const rulesChanged = reviseEditors(edits, (editor) => {
      if (reassigned(editor) || rebound(this.model, editor, editor.path))
        return;
      const next = changes.get(editor.id);
      if (!next) return editor;
      if ('value' in next)
        return editor.saved ? { ...editor, saved: undefined } : editor;
      if (editor.saved) return editor;
      let rule = saved.get(editor.id);
      if (!rule) {
        const field = this.surface?.componentsModel.get(editor.id);
        if (!field || !constrained(field)) return;
        rule = saveRule(field);
        saved.set(editor.id, rule);
      }
      return { ...editor, saved: rule };
    });
    const cleared = [...this.blockedEditors.values()]
      .filter(
        (editor) =>
          reassigned(editor) || rebound(this.model, editor, editor.path),
      )
      .map((editor) => editor.key);
    const bits = this.overflow?.bits;
    const models = this.surface?.componentsModel;
    const mayGuard = (id: string, path: string, scope: string) =>
      overflowBits(id, path, scope).every(
        (bit) => bits![bit >>> 5]! & (1 << (bit & 31)),
      );
    const guardBindings = new Map<string, { id: string; value: unknown }[]>();
    const bindingsFor = (path: string) => {
      let bindings = guardBindings.get(path);
      if (!bindings) {
        bindings = [];
        if (bits && models)
          for (const [id, component] of models.entries) {
            if (!mayGuard(id, path, 'any')) continue;
            const props = changes.get(id) ?? component.properties;
            // Hidden declarations keep their last input's restriction.
            bindings.push({
              id,
              value: 'value' in props ? props.value : undefined,
            });
          }
        guardBindings.set(path, bindings);
      }
      return bindings;
    };

    const overflow = this.retainOverflowOwners(edits, (owner, rows) => {
      if (
        owner.templates.some((template, index) =>
          ownerReassigned(
            template,
            owner.collections[index]!,
            rows[index - 1],
            false,
          ),
        )
      )
        return false;
      if (!models) return true;
      const base = owner.baseOverride ?? rows.at(-1) ?? '';
      const scope = covers(owner.path, base)
        ? 'descendant'
        : covers(base, owner.path)
          ? base
          : 'disjoint';
      const context = new DataContext(this.model, base || '/');
      return bindingsFor(owner.path).some(({ id, value }) => {
        if (!mayGuard(id, owner.path, scope)) return false;
        if (value === undefined) return true;
        const resolved = inputPath(context, value);
        return resolved !== undefined && overlaps(owner.path, resolved);
      });
    });
    // If the exact summaries filled their budget, keep the conservative
    // fallback until the definitions rule out every possible guard.
    if (bits && models)
      for (const [path, draft] of edits) {
        if (draft.capacityBlocked !== 'unknown') continue;
        const ancestors: string[] = [];
        for (let base = path; base;) {
          base = parentPath(base);
          ancestors.push(base);
        }
        const possible = bindingsFor(path).some(({ id, value }) => {
          if (value === undefined) return true;
          if (
            !value ||
            typeof value !== 'object' ||
            !('@path' in value) ||
            typeof value['@path'] !== 'string'
          )
            return false;
          if (value['@path'].startsWith('/'))
            return overlaps(path, pointer(value['@path']));
          return (
            mayGuard(id, path, 'descendant') ||
            ancestors.some((base) => {
              if (!mayGuard(id, path, base)) return false;
              return overlaps(
                path,
                inputPath(new DataContext(this.model, base || '/'), value)!,
              );
            })
          );
        });
        if (!possible)
          edits.set(path, { ...draft, capacityBlocked: undefined });
      }
    const reset = new Set<Field>();
    for (const field of this.fields) {
      if (!field.incomplete) continue;
      if (reassigned(field)) reset.add(field);
      const editor = field.editor;
      if (!editor) continue;
      if (rebound(this.model, editor, field.path)) reset.add(field);
    }
    if (edits.size === this.edits.size)
      return rulesChanged ||
        overflow ||
        reset.size ||
        retired.length ||
        cleared.length
        ? { edits, reset, retired, cleared, overflow }
        : undefined;
    const { projection, inactive, ambiguous, remount } = this.projectRemaining(
      this.confirmed,
      edits,
      reset,
    );
    for (const [key, editor] of this.blockedEditors)
      if (
        ambiguous(editor.path, editor.maps) ||
        editor.owners.some(({ row }) => ambiguous(row, editor.maps))
      )
        cleared.push(key);
    if (measureJson(projection, 'literal').byteSize > modelLimit)
      throw new SessionFault('CapacityExceeded');
    return {
      root: materializeJson(projection, 'literal'),
      ambiguous,
      remount,
      inactive,
      edits,
      reset,
      retired,
      cleared,
      overflow,
    };
  }

  changed(plan?: {
    root?: unknown;
    ambiguous?: (path: string, maps: ReadonlySet<string>) => boolean;
    remount?: boolean;
    inactive?: ReadonlySet<string>;
    edits: Map<string, Draft>;
    reset: Set<Field>;
    retired: string[];
    cleared: string[];
    overflow?: SurfaceDrafts['overflow'];
  }) {
    this.retireTemplates(plan?.retired ?? []);
    for (const key of plan?.cleared ?? []) this.clearBlockedEditor(key);
    if (plan?.root === undefined) {
      if (plan) {
        this.overflow = plan.overflow;
        this.installEdits(plan.edits);
        this.resetFields(plan.reset);
      }
      this.restoreMountedTemplates();
      this.version++;
      return;
    }
    this.publish(
      this.base,
      plan.edits,
      () => {
        this.installingRoot = { target: '', remount: plan.remount ?? false };
        this.model.set('/', plan.root);
        this.resetFields(plan.reset);
        this.liveBytes = undefined;
        this.restoreMountedTemplates();
      },
      {
        readAfter: (path) => lookup(plan.root, path),
        overflow: plan.overflow,
        invalidOwnerBranch: plan.ambiguous,
        inactive: plan.inactive,
      },
    );
  }

  // A whole-value write supersedes the old field's hidden rules. Editing
  // one element still has to satisfy the rules on its enclosing selection.
  private editors(remaining = this.edits, target?: string) {
    const editors = new Map<string, Binding | Editor>();
    for (const [path, draft] of this.edits)
      for (const editor of draft.editors.values())
        if (
          !this.inactive.has(path) &&
          (remaining.has(path) ||
            (target !== undefined && !covers(target, editor.path)))
        )
          editors.set(editor.key, editor);
    for (const editor of this.constraints) editors.set(editor.key, editor);
    return [...editors.values()];
  }

  capture(context: DataContext, reads: (string | null)[]) {
    const version = this.version;
    const paths = reads.map((read) =>
      read === null ? null : pointer(context.resolvePath(read)),
    );
    const uses = (key: string) =>
      paths.some((path) => path === null || overlaps(path, key));
    const ready = () => {
      if (this.writing || version !== this.version) return false;
      for (const field of this.fields)
        if (field.incomplete && uses(field.path)) return false;
      for (const editor of this.blockedEditors.values())
        if (uses(editor.path)) return false;
      for (const [path, draft] of this.edits)
        if (!this.inactive.has(path) && draft.capacityBlocked && uses(path))
          return false;
      return true;
    };
    // Confirmation can remove some or all editors. A server echo can
    // remove the draft while leaving a stricter editor on screen.
    const admitted =
      ready() &&
      !foreignInput(
        context,
        paths,
        this.templates,
        this.edits,
        this.inactive,
      ) &&
      this.editors().every(
        (editor) => !uses(editor.path) || validInput(context, editor),
      );
    return () => admitted && ready();
  }

  constructor(private model: DataModel) {}

  get confirmed() {
    return (this.base ?? this.model).get<unknown>('/');
  }
  get size() {
    return this.edits.size;
  }
  get ready() {
    return !this.writing;
  }

  field(
    path: string | undefined,
    owners: Owners = [],
    editor?: Pick<Editor, 'id' | 'base'>,
  ) {
    // A literal has local DOM state but no path that an action can read.
    if (path === undefined) {
      let pending = false;
      return {
        revision: signal(0),
        mount: () => () => undefined,
        get isIncomplete() {
          return pending;
        },
        incomplete: (value: boolean) => {
          pending = value;
        },
      };
    }
    const field: Field = {
      path: pointer(path),
      editor,
      owners,
      localIds: new Map(),
      maps: new Set(),
      vacantRows: new Set(),
      mounted: false,
      revision: signal(0),
      incomplete: false,
    };
    return {
      revision: field.revision,
      mount: () => {
        if (this.fields.size >= fieldLimit)
          throw new SessionFault('CapacityExceeded');
        this.fields.add(field);
        field.mounted = true;
        return () => {
          // The DOM cannot represent a partial date or number in the model.
          // Keep the pending marker until completion or owner invalidation.
          field.mounted = false;
          if (!field.incomplete) this.fields.delete(field);
        };
      },
      get isIncomplete() {
        return field.incomplete;
      },
      incomplete: (value: boolean, edited = true) => {
        // Blur can reveal a partial value for the first time, but merely
        // revisiting an unfinished field must not change its owner.
        if (value && field.incomplete && !edited) return;
        if (edited) {
          for (const previous of this.fields)
            if (
              !previous.mounted &&
              previous.path === field.path &&
              sameRows(previous.owners, owners)
            )
              this.fields.delete(previous);
        }
        if (value) Object.assign(field, this.ownership(field.path, owners));
        else clearFieldOwnership(field);
        field.incomplete = value;
      },
    };
  }

  write(
    path: string,
    value: unknown,
    preserveNull: boolean | undefined,
    apply: (
      replacement?: unknown,
      remount?: boolean,
      target?: string,
    ) => DataModel,
  ) {
    if (this.installingRoot && path === '/') {
      const { target, remount } = this.installingRoot;
      this.installingRoot = undefined;
      return apply(undefined, remount, target);
    }
    if (this.writing) throw new SessionFault('RenderError');
    const target = pointer(path.startsWith('/') ? path : '/' + path);
    const present =
      value !== undefined && (value !== null || preserveNull === true);
    // Typing into an existing scalar cannot grow the tree or create gaps.
    const previous = this.model.get<unknown>(target);
    const scalar =
      this.liveBytes !== undefined &&
      target &&
      present &&
      previous !== undefined &&
      typeof previous !== 'object' &&
      typeof value !== 'object';
    const patch = scalar
      ? undefined
      : planDataPatch(
          this.model.get('/'),
          target,
          present,
          value,
          true,
          'literal',
          true,
        );
    const bytes =
      patch?.byteSize ??
      this.liveBytes! -
        measureJson(previous).byteSize +
        measureJson(value).byteSize;
    if (bytes > modelLimit) throw new SessionFault('CapacityExceeded');
    const base = this.base ?? new DataModel(this.model.get('/'));
    const edits = new Map(this.edits);
    let nested = false;
    let discarded = false;
    const projected = (path: string) =>
      present ? lookup(value, path.slice(target.length)) : undefined;
    const readBefore = (path: string) => lookup(this.model.get('/'), path);
    const collections = this.collections();
    const ownershipCollections = this.ownershipCollections(collections);
    let replacement: unknown;
    const replacementRoot = () =>
      (replacement ??= overlay(this.model.get('/'), [
        [target, { value: present ? value : undefined }],
      ]));
    const readReplacement = (path: string) => lookup(replacementRoot(), path);
    const { rows, identifiedGroups } =
      this.base || this.fields.size || this.templateScopes.size
        ? invalidatedBranches(
            this.model,
            [target],
            replacementRoot(),
            this.model,
            false,
            ownershipCollections,
          )
        : {
            rows: new Set<string>(),
            identifiedGroups: new Map<string, ReadonlySet<string>>(),
          };
    const collisions: ReturnType<typeof invalidatedBranches>[] = [];
    const invalidOwnerBranch = (row: string, maps: ReadonlySet<string>) =>
      invalidatedBranch(row, maps, rows, identifiedGroups) ||
      collisions.some(({ rows, identifiedGroups }) =>
        invalidatedBranch(row, maps, rows, identifiedGroups),
      );
    const temporaryId = this.foreignIdentity(target, this.source)
      ? target
      : undefined;
    const expires = (path: string, owner: Ownership, pendingId?: string) =>
      invalidOwnerBranch(path, owner.maps) ||
      owner.owners.some(
        ({ row }) =>
          invalidOwnerBranch(row, owner.maps) ||
          replacedOwnerRow(
            row,
            readBefore,
            readReplacement,
            owner.maps,
            target,
            covers(row, path),
            pendingId,
          ) ||
          (covers(target, row) && !equal(readBefore(row), projected(row))) ||
          (owner.vacantRows.has(row) &&
            !covers(row, path) &&
            fillsVacantRow(row, target, readBefore(row), present)),
      );
    for (const [key, draft] of edits) {
      if (expires(key, draft, temporaryId)) {
        edits.delete(key);
        discarded = true;
      } else if (target === key) edits.delete(key);
      else if (covers(target, key) || covers(key, target)) {
        if (!sameRows(draft.owners, this.source))
          throw new SessionFault('RenderError');
        if (covers(target, key)) edits.delete(key);
        else nested = true;
      }
    }
    remember(edits, base, target, present ? value : undefined, {
      ...this.ownership(target, this.source, collections),
      // Retain all the constraints on this binding, including controls
      // that share it with the field used for the edit.
      editors: new Map(
        this.editors(edits, target)
          .filter((editor) => overlaps(editor.path, target))
          .map((editor) => [editor.key, this.retain(editor, collections)]),
      ),
    });
    dropEditors(edits, (editor) => expires(editor.path, editor, temporaryId));
    const restore =
      discarded ||
      nested ||
      this.inactive.size > 0 ||
      (!present && !edits.has(target) && edits.size < this.edits.size) ||
      (target.endsWith('/id') && recordId(previous) !== recordId(value));
    const fields = new Set(
      [...this.fields].filter(
        (field) =>
          expires(field.path, field) ||
          (!field.mounted && covers(target, field.path)),
      ),
    );
    const { projection, inactive } = restore
      ? this.projectRemaining(base.get('/'), edits, fields, {
          path: target,
          collections: ownershipCollections,
          collisions,
          ownWrite: target,
        })
      : { projection: undefined, inactive: this.inactive };
    if (nested) {
      // A child may undo the entire branch while unrelated drafts remain.
      for (let key = target; key;) {
        key = parentPath(key);
        if (
          edits.has(key) &&
          equal(lookup(projection, key), inherited(edits, base, key))
        )
          dropBranch(edits, key);
      }
    }
    if (restore && measureJson(projection, 'literal').byteSize > modelLimit)
      throw new SessionFault('CapacityExceeded');
    const blocked = [...this.blockedEditors].filter(
      ([, editor]) =>
        covers(target, editor.path) || expires(editor.path, editor),
    );
    const readAfter = restore
      ? (path: string) => lookup(projection, path)
      : readReplacement;
    this.publish(
      base,
      edits,
      () => {
        // Web Core leaves holes when extending arrays. Templates skip holes,
        // so publish the same explicit null rows as wire patches do.
        apply(
          restore
            ? materializeJson(projection, 'literal')
            : patch?.createsGaps
              ? patch.materialize()
              : undefined,
          discarded ||
            collisions.length > 0 ||
            !target ||
            Array.isArray(previous) ||
            Array.isArray(value) ||
            Array.isArray(this.model.get(parentPath(target))),
        );
        for (const [key] of blocked) this.clearBlockedEditor(key);
        this.liveBytes = restore ? undefined : bytes;
        this.resetFields(fields);
      },
      { readAfter, write: target, invalidOwnerBranch, inactive },
    );
    return this.model;
  }

  server(
    path: string,
    value: unknown,
    keys: JsonKeyPolicy,
    wrapperBytes: number,
    budget: RenderBudget | undefined,
    apply: (root: unknown) => void,
  ) {
    if (this.writing) throw new SessionFault('RenderError');
    const update = pointer(path);
    const confirmed = planDataPatch(
      this.confirmed,
      path,
      value !== null,
      value,
      true,
      keys,
    );
    if (confirmed.byteSize > modelLimit)
      throw new SessionFault('CapacityExceeded');
    const old = this.base ?? this.model;
    const liveCollections = this.collections();
    const collections = this.ownershipCollections(liveCollections);
    const collisions: ReturnType<typeof invalidatedBranches>[] = [];
    const after = overlay(this.confirmed, [
      [update, { value: value ?? undefined }],
    ]);
    const filledNamedRows = new Set<string>();
    for (let row = parentPath(update); row; row = parentPath(row)) {
      const parent = parentPath(row);
      if (
        collections.has(parent) &&
        fillsMapRow(
          row,
          update,
          old.get(row),
          lookup(after, row),
          old.get(parent),
        )
      )
        filledNamedRows.add(row);
    }
    const affected = update.endsWith('/id')
      ? affectedIdPath(update, old, this.model, value)
      : update;
    const firstNamedId = affected !== update && filledNamedRows.has(affected);
    const liveTarget =
      liveCollections.has(affected) ||
      (firstNamedId && liveCollections.has(parentPath(affected)))
        ? update
        : affected;
    const { rows: invalidated, identifiedGroups } =
      this.base || this.fields.size || this.templateScopes.size
        ? invalidatedBranches(
            old,
            [update],
            after,
            this.model,
            value !== null,
            collections,
          )
        : {
            rows: new Set<string>(),
            identifiedGroups: new Map<string, ReadonlySet<string>>(),
          };
    const replacedConfirmedRow = (row: string) =>
      row !== update &&
      covers(row, update) &&
      !filledNamedRows.has(row) &&
      replacedRowValue(old.get(row), lookup(after, row));
    const fillsVacancy = (row: string) =>
      fillsVacantRow(row, update, old.get(row), lookup(after, row) != null);
    const replacedByChildWrite = (row: string) =>
      replacedConfirmedRow(row) &&
      replacedRowValue(this.model.get(row), lookup(after, row));
    for (const ownership of [...this.edits.values(), ...this.fields])
      for (const { row } of ownership.owners)
        if (replacedByChildWrite(row)) invalidated.add(row);
    for (const draft of this.edits.values())
      for (const editor of draft.editors.values())
        for (const { row } of editor.owners)
          if (replacedByChildWrite(row)) invalidated.add(row);
    // A retained List belongs to its confirmed parents, even before the
    // first edit. Check their IDs before apply mutates the live model.
    const readConfirmed = (path: string) => old.get(path);
    const readCandidate = (path: string) => lookup(after, path);
    function replacedOwner({ row }: DraftOwner, maps: ReadonlySet<string>) {
      if (readConfirmed(row) === undefined && readCandidate(row) === undefined)
        return false;
      if (
        invalidOwnerBranch(row, maps) ||
        replacedOwnerRow(row, readConfirmed, readCandidate, maps, update)
      )
        return true;
      for (let record = row; ; record = parentPath(record)) {
        if (replacedByChildWrite(record)) return true;
        if (!record) return false;
      }
    }
    const visible = this.templateVisibility();
    const retired = this.retiringTemplates(
      (scope) =>
        ([...scope.vacantRows].some(fillsVacancy) ||
          scope.owners.some((owner) => replacedOwner(owner, scope.maps))) &&
        !visible(scope),
    );
    const remount =
      invalidated.size > 0 ||
      identifiedGroups.size > 0 ||
      liveTarget !== update;
    function affectedFor({ maps }: Ownership) {
      return affected !== update &&
        (maps.has(affected) || (firstNamedId && maps.has(parentPath(affected))))
        ? update
        : affected;
    }
    function invalidOwnerBranch(path: string, maps: ReadonlySet<string>) {
      return (
        invalidatedBranch(path, maps, invalidated, identifiedGroups) ||
        collisions.some(({ rows, identifiedGroups }) =>
          invalidatedBranch(path, maps, rows, identifiedGroups),
        )
      );
    }
    function invalidates(
      path: string,
      target: string,
      maps: ReadonlySet<string>,
    ) {
      return covers(target, path) || invalidOwnerBranch(path, maps);
    }
    const confirmedId = recordId(readCandidate(update));
    const confirmsNamedId =
      firstNamedId &&
      confirmedId !== undefined &&
      recordId(this.model.get(update)) === confirmedId;
    // A confirmed ID is no longer supplied by a draft. Release that edge
    // on the candidate only, including hidden constraints and partial fields.
    function confirmedDependency(edit: Ownership) {
      return (
        confirmsNamedId &&
        edit.maps.has(parentPath(affected)) &&
        edit.localIds.get(update) === confirmedId
      );
    }
    function rebase<T extends Ownership>(edit: T): T {
      if (!confirmedDependency(edit)) return edit;
      const localIds = new Map(edit.localIds);
      localIds.delete(update);
      return { ...edit, localIds };
    }
    const expired = (path: string, edit: Ownership) => {
      const target = affectedFor(edit);
      return (
        invalidates(path, target, edit.maps) ||
        edit.owners.some(({ row }) => invalidates(row, target, edit.maps)) ||
        [...edit.vacantRows].some(
          (row) => !covers(row, path) && fillsVacancy(row),
        ) ||
        (edit.localIds.has(update) && !confirmedDependency(edit))
      );
    };
    const fields = new Set(
      [...this.fields].filter((field) => expired(field.path, field)),
    );
    const edits = new Map(this.edits);
    reviseEditors(edits, (editor) =>
      expired(editor.path, editor) ? undefined : rebase(editor),
    );
    for (const [key, draft] of edits) {
      if (expired(key, draft)) {
        edits.delete(key);
      } else {
        const retained = rebase(draft);
        if (retained !== draft) {
          retained.bytes += dependencyBytes(retained) - dependencyBytes(draft);
          edits.set(key, retained);
        }
        // Apply authoritative descendants to the parent itself, without
        // folding later edits or their ownership into that parent.
        const collisions = new Set<ReadonlySet<string>>();
        for (const map of draft.maps) {
          const group = identifiedGroups.get(map);
          if (group) collisions.add(group);
        }
        const replacements = [
          ...invalidated,
          affectedFor(draft),
          ...[...collisions].flatMap((group) => [...group]),
        ].filter((row) => covers(key, row));
        if (!replacements.length) continue;
        const patched = overlay(after, [[key, draft]], replacements);
        edits.set(key, { ...retained, value: lookup(patched, key) });
      }
    }
    // Rebase surviving edits on the accepted server model. An absent key
    // can be a valid deletion there but an invalid index in a local array.
    const remaining =
      this.base &&
      this.projectRemaining(after, edits, fields, {
        path: update,
        collections,
        collisions,
      });
    const projected = remaining
      ? planDataPatch({}, '/', true, remaining.projection, true, keys)
      : confirmed;
    const inactive = remaining ? remaining.inactive : new Set<string>();
    if (projected.byteSize > modelLimit)
      throw new SessionFault('CapacityExceeded');
    const release = budget?.reserve(wrapperBytes + projected.byteSize);
    try {
      const base = edits.size
        ? new DataModel(confirmed.materialize() as Record<string, unknown>)
        : undefined;
      const root = projected.materialize();
      if (base) {
        for (const [key, edit] of edits) {
          if (inactive.has(key)) continue;
          if (typeof edit.value !== 'object' && !covers(key, update)) continue;
          if (equal(lookup(root, key), inherited(edits, base, key))) {
            dropBranch(edits, key);
          } else remember(edits, base, key, edit.value, edit);
        }
      }
      this.publish(
        base,
        edits,
        () => {
          // Core publishes the projected root. Preserve the original path
          // so expansion can still recognize a replaced map or row.
          this.installingRoot = {
            target: liveTarget,
            remount:
              !update ||
              remount ||
              collisions.length > 0 ||
              Array.isArray(old.get(parentPath(update))) ||
              Array.isArray(value),
          };
          apply(root);
          this.retireTemplates(retired);
          for (const [key, editor] of this.blockedEditors) {
            if (expired(editor.path, editor)) this.clearBlockedEditor(key);
            else if (confirmsNamedId) {
              const next = rebase(editor);
              this.blockedEditorBytes +=
                editorBytes(next) - editorBytes(editor);
              this.blockedEditors.set(key, next);
            }
          }
          if (confirmsNamedId)
            for (const field of this.fields)
              field.localIds = rebase(field).localIds;
          this.liveBytes = projected.byteSize;
          this.resetFields(fields);
        },
        {
          readAfter: (path) => lookup(root, path),
          write: update,
          invalidOwnerBranch,
          inactive,
        },
      );
    } finally {
      release?.();
    }
  }

  private resetFields(fields: Iterable<Field>) {
    for (const field of fields) {
      if (!field.mounted) this.fields.delete(field);
      field.incomplete = false;
      clearFieldOwnership(field);
      setValue(field.revision, peekValue(field.revision) + 1);
    }
  }

  private publish(
    base: DataModel | undefined,
    edits: Map<string, Draft>,
    apply: () => void,
    {
      readAfter,
      write,
      overflow = this.overflow,
      invalidOwnerBranch,
      inactive = this.inactive,
    }: {
      readAfter: ModelRead;
      write?: string;
      overflow?: SurfaceDrafts['overflow'];
      invalidOwnerBranch?: (path: string, maps: ReadonlySet<string>) => boolean;
      inactive?: ReadonlySet<string>;
    },
  ) {
    // The candidate is rebuilt in delivery order. Account for every saved
    // constraint once before publishing it, even after rebasing many drafts.
    const bytes = checkDraftBudget(edits);
    this.writing = true;
    try {
      batchWrite(() => {
        const readBefore = (path: string) => lookup(this.model.get('/'), path);
        const replaced = (row: string, maps: ReadonlySet<string>) =>
          invalidOwnerBranch?.(row, maps) ||
          replacedOwnerRow(row, readBefore, readAfter, maps, write);
        const retired = this.retiringTemplates((scope) =>
          scope.owners.some(({ row }) => replaced(row, scope.maps)),
        );
        const remainingOverflow = this.retainOverflowOwners(
          edits,
          (owner, rows) => {
            const captured = new Set(owner.collections.map(pointer));
            return rows.every((row) => !replaced(row, captured));
          },
          overflow,
        );
        apply();
        const visible = this.templateVisibility();
        this.retireTemplates(
          retired.filter((key) => {
            const scope = this.templateScopes.get(key);
            return scope !== undefined && !visible(scope);
          }),
        );
        this.overflow = remainingOverflow;
        this.base = edits.size ? base : undefined;
        this.installEdits(edits);
        this.inactive = new Set([...inactive].filter((key) => edits.has(key)));
        this.draftBytes = bytes;
        this.version++;
      });
    } finally {
      this.installingRoot = undefined;
      this.writing = false;
    }
  }
}
