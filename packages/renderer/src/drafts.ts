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
function overlay(
  base: DataModel,
  edits: Map<string, Draft>,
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
  for (const row of restore)
    root = put(root, dataPath(row, true), 0, base.get(row));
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
  const original = base.get<unknown>(path);
  if (equal(original, value)) {
    edits.delete(path);
    return;
  }
  let bytes = jsonStringBytes(path) + measureJson(value, 'literal').byteSize;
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
  let total = bytes;
  for (const [key, draft] of edits) if (key !== path) total += draft.bytes;
  if (total > draftLimit || (!edits.has(path) && edits.size >= fieldLimit))
    throw new SessionFault('CapacityExceeded');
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

// When a leaf update makes two anonymous rows identical either position
// could represent the old record. Invalidate both, regardless of patch order.
function ambiguousRows(before: DataModel, path: string, value: unknown) {
  const rows = new Set<string>();
  if (value === null && before.get(path) === undefined) return rows;
  let prefix = '';
  let updated: unknown;
  for (const key of path.split('/').filter(Boolean)) {
    const siblings = before.get<unknown>(prefix);
    const parent = prefix;
    prefix += '/' + key;
    if (!Array.isArray(siblings) || !siblings.length) continue;
    updated ??= overlay(
      before,
      new Map([[path, { value: value ?? undefined, bytes: 0 }]]),
    );
    let next = updated;
    for (const part of dataPath(prefix, true))
      next = (next as Record<string, unknown>)[part];
    if (
      !next ||
      typeof next !== 'object' ||
      Array.isArray(next) ||
      ('id' in next &&
        (typeof next.id === 'string' || typeof next.id === 'number')) ||
      equal(before.get(prefix), next)
    )
      continue;
    for (const [index, other] of siblings.entries()) {
      if (String(index) !== key && equal(next, other)) {
        rows.add(prefix);
        rows.add(parent + '/' + index);
      }
    }
  }
  return rows;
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
        );
    const bytes = scalar
      ? this.liveBytes! -
        measureJson(previous).byteSize +
        measureJson(value).byteSize
      : patch!.byteSize;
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
      // Web Core leaves holes when extending arrays. Templates skip holes,
      // so publish the same explicit null rows as wire patches do.
      const extend =
        present &&
        previous === undefined &&
        dataPath(target, true).some(isArrayIndex);
      apply(
        restore
          ? materializeJson(overlay(base, edits), 'literal')
          : extend
            ? patch!.materialize()
            : undefined,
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
    const affected =
      update.endsWith('/id') && this.model.get(update) !== old.get(update)
        ? update.slice(0, update.lastIndexOf('/'))
        : affectedPath(update, old, value);
    const ambiguous =
      update && (this.base || this.fields.size)
        ? ambiguousRows(old, update, value)
        : new Set<string>();
    const invalidates = (path: string) => {
      if (covers(affected, path)) return true;
      while (ambiguous.size && path) {
        if (ambiguous.has(path)) return true;
        path = path.slice(0, path.lastIndexOf('/'));
      }
      return false;
    };
    const edits = new Map(this.edits);
    for (const key of edits.keys()) if (invalidates(key)) edits.delete(key);
    const restore = new Set<string>();
    if (affected !== update) ambiguous.add(affected);
    for (const row of ambiguous) {
      let parent = row;
      while (parent) {
        parent = parent.slice(0, parent.lastIndexOf('/'));
        if (edits.has(parent)) {
          restore.add(row);
          break;
        }
      }
    }
    const recompose = restore.size > 0 || edits.size !== this.edits.size;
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
      if (base) {
        for (const [key, edit] of edits) {
          if (!covers(key, update) && typeof edit.value !== 'object') continue;
          let current = root;
          for (const part of dataPath(key, true))
            current = (current as Record<string, unknown>)[part];
          remember(edits, base, key, current);
        }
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
