import {
  DataModel,
  batchWrite,
  peekValue,
  setValue,
  signal,
  type Signal,
} from '@a2ui/web_core';
import {
  SessionFault,
  dataPath,
  isArrayIndex,
  jsonStringBytes,
  materializeJson,
  measureJson,
  planDataPatch,
  type JsonKeyPolicy,
  type RenderBudget,
} from '@omochi-ui/core/browser';

const modelLimit = 16 * 1024 * 1024;
const draftLimit = 4 * 1024 * 1024;
const fieldLimit = 10000;

function pointer(path: string) {
  return dataPath(path, true)
    .map((key) => '/' + key.replaceAll('~', '~0').replaceAll('/', '~1'))
    .join('');
}

function covers(parent: string, path: string) {
  return path === parent || path.startsWith(parent + '/');
}

// A local edit to an ID cannot grant ownership of another record.
function affectedPath(update: string, before: DataModel, value: unknown) {
  const id = (v: unknown) =>
    typeof v === 'string' || typeof v === 'number' ? v : undefined;
  return update.endsWith('/id') && id(before.get(update)) !== id(value)
    ? update.slice(0, update.lastIndexOf('/'))
    : update;
}

// Build a sparse read-only view for sizing. Copy just the containers on
// affected paths, once per container. Leave gaps unexpanded and payloads
// shared until planDataPatch has admitted the complete normalized message.
function overlay(base: DataModel, edits: Map<string, Draft>, restore?: string) {
  const owned = new WeakSet<object>();
  function put(
    node: unknown,
    parts: readonly string[],
    i: number,
    value: unknown,
  ): unknown {
    if (i === parts.length) return value;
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
    if (next === undefined) delete copy[key];
    else copy[key] = next;
    return copy;
  }
  let root = base.get<unknown>('/');
  for (const [path, edit] of edits)
    root = put(root, dataPath(path, true), 0, edit.value);
  if (restore !== undefined)
    root = put(root, dataPath(restore, true), 0, base.get(restore));
  return root;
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
  return (
    Object.keys(a).length === Object.keys(b).length &&
    Object.entries(a).every(
      ([key, v]) =>
        Object.hasOwn(b, key) && equal(v, (b as Record<string, unknown>)[key]),
    )
  );
}

type Draft = { value: unknown; bytes: number };
type Field = { path: string; revision: Signal<number>; incomplete: boolean };

function remember(
  edits: Map<string, Draft>,
  base: DataModel,
  path: string,
  value: unknown,
) {
  if (equal(base.get(path), value)) {
    edits.delete(path);
    return;
  }
  const original = base.get<unknown>(path);
  let bytes = jsonStringBytes(path) + measureJson(value, 'literal').byteSize;
  // Keep the list shape, but share unchanged entries with the detached
  // server baseline and charge only the privately retained payload.
  if (Array.isArray(value) && Array.isArray(original)) {
    for (const [i, item] of value.entries()) {
      if (i < original.length && equal(item, original[i]))
        bytes -= measureJson(item, 'literal').byteSize;
    }
  }
  let total = bytes;
  for (const [key, draft] of edits) if (key !== path) total += draft.bytes;
  if (total > draftLimit || (!edits.has(path) && edits.size >= fieldLimit))
    throw new SessionFault('CapacityExceeded');
  const stored =
    Array.isArray(value) && Array.isArray(original)
      ? value.map((item, i) =>
          i < original.length && equal(item, original[i])
            ? original[i]
            : materializeJson(item, 'literal'),
        )
      : materializeJson(value, 'literal');
  edits.set(path, { value: stored, bytes });
}

// Disjoint writes: changing a parent supersedes its children. Editing a
// child later folds it into the parent, including any list length change.
function nested(value: unknown, suffix: string, next: unknown) {
  const plan = planDataPatch(
    { value },
    '/value' + suffix,
    next !== undefined,
    next,
    true,
    'literal',
  );
  return (plan.materialize() as { value: unknown }).value;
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
  private fields = new Set<Field>();
  private liveBytes?: number;
  private writing = false;
  private installingRoot = false;
  private version = 0;
  changed() {
    this.version++;
  }
  capture() {
    const version = this.version;
    const ready = this.ready;
    return () => ready && this.ready && version === this.version;
  }

  constructor(private model: DataModel) {}

  get confirmed() {
    return (this.base ?? this.model).get<unknown>('/');
  }
  get size() {
    return this.edits.size;
  }
  get ready() {
    return !this.writing && ![...this.fields].some((field) => field.incomplete);
  }

  field(path: string) {
    const field = {
      path: pointer(path),
      revision: signal(0),
      incomplete: false,
    };
    return {
      revision: field.revision,
      mount: () => {
        this.fields.add(field);
        return () => {
          this.fields.delete(field);
        };
      },
      incomplete: (value: boolean) => {
        field.incomplete = value;
      },
    };
  }

  write(
    path: string,
    value: unknown,
    preserveNull: boolean | undefined,
    apply: (replacement?: unknown) => DataModel,
  ) {
    if (this.installingRoot && path === '/') {
      this.installingRoot = false;
      return apply();
    }
    if (this.writing) throw new SessionFault('RenderError');
    const target = pointer(path.startsWith('/') ? path : '/' + path);
    const present =
      value !== undefined && (value !== null || preserveNull === true);
    // Typing into an existing scalar cannot grow the tree or create gaps.
    const previous = this.model.get<unknown>(target);
    const bytes =
      this.liveBytes !== undefined &&
      target &&
      present &&
      previous !== undefined &&
      typeof previous !== 'object' &&
      typeof value !== 'object'
        ? this.liveBytes -
          measureJson(previous).byteSize +
          measureJson(value).byteSize
        : planDataPatch(
            this.model.get('/'),
            target,
            present,
            value,
            true,
            'literal',
          ).byteSize;
    if (bytes > modelLimit) throw new SessionFault('CapacityExceeded');
    const base = this.base ?? new DataModel(this.model.get('/'));
    const edits = new Map(this.edits);
    let parent = target;
    for (const key of edits.keys()) {
      if (covers(target, key)) edits.delete(key);
      else if (covers(key, target)) parent = key;
    }
    const edit = present ? value : undefined;
    remember(
      edits,
      base,
      parent,
      parent === target
        ? edit
        : nested(edits.get(parent)!.value, target.slice(parent.length), edit),
    );
    // Removing a local addition must also remove any placeholder parents.
    const restore =
      !present && !edits.has(parent) && edits.size < this.edits.size;
    this.publish(base, edits, () => {
      apply(
        restore ? materializeJson(overlay(base, edits), 'literal') : undefined,
      );
      this.liveBytes = restore ? undefined : bytes;
    });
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
    const live = planDataPatch(
      this.model.get('/'),
      path,
      value !== null,
      value,
      true,
      keys,
    );
    const confirmed =
      this.base &&
      planDataPatch(this.confirmed, path, value !== null, value, true, keys);
    if (confirmed && confirmed.byteSize > modelLimit)
      throw new SessionFault('CapacityExceeded');
    const old = this.base ?? this.model;
    const affected = affectedPath(update, old, value);
    const invalidates = (path: string) => covers(affected, path);
    const edits = new Map(this.edits);
    let ancestor: string | undefined;
    for (const key of edits.keys()) {
      if (invalidates(key)) edits.delete(key);
      else if (covers(key, affected)) ancestor = key;
    }
    const restore =
      ancestor !== undefined && affected !== update ? affected : undefined;
    const recompose = restore !== undefined || edits.size !== this.edits.size;
    const projected =
      this.base && recompose
        ? planDataPatch(
            overlay(this.base, edits, restore),
            path,
            value !== null,
            value,
            true,
            keys,
          )
        : live;
    if (projected.byteSize > modelLimit)
      throw new SessionFault('CapacityExceeded');
    const release = budget?.reserve(wrapperBytes + projected.byteSize);
    try {
      const fields = [...this.fields].filter((field) =>
        invalidates(field.path),
      );
      const base =
        confirmed && edits.size
          ? new DataModel(confirmed.materialize() as Record<string, unknown>)
          : undefined;
      const root = projected.materialize();
      if (base && ancestor !== undefined) {
        let current = root;
        for (const part of dataPath(ancestor, true))
          current = (current as Record<string, unknown>)[part];
        remember(edits, base, ancestor, current);
      }
      this.publish(base, edits, () => {
        this.installingRoot = true;
        apply(root);
        this.liveBytes = projected.byteSize;
        for (const field of fields) {
          field.incomplete = false;
          setValue(field.revision, peekValue(field.revision) + 1);
        }
      });
    } finally {
      release?.();
    }
  }

  private publish(
    base: DataModel | undefined,
    edits: Map<string, Draft>,
    apply: () => void,
  ) {
    this.writing = true;
    try {
      batchWrite(() => {
        apply();
        this.base = edits.size ? base : undefined;
        this.edits = edits;
        this.version++;
      });
    } finally {
      this.installingRoot = false;
      this.writing = false;
    }
  }
}
