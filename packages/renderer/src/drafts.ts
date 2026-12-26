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

function compose(
  base: DataModel,
  edits: Map<string, Draft>,
  keys: JsonKeyPolicy,
) {
  if (!edits.size) return base.get('/');
  const projection = new DataModel(base.get('/'));
  for (const [key, edit] of edits) projection.set(key, edit.value, true);
  return materializeJson(projection.get('/'), keys);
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
  const bytes = jsonStringBytes(path) + measureJson(value, 'literal').byteSize;
  let total = bytes;
  for (const [key, draft] of edits) if (key !== path) total += draft.bytes;
  if (total > draftLimit || (!edits.has(path) && edits.size >= fieldLimit))
    throw new SessionFault('CapacityExceeded');
  edits.set(path, { value: materializeJson(value, 'literal'), bytes });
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
  private writing = false;
  private installingRoot = false;
  version = 0;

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
    const plan = planDataPatch(
      this.model.get('/'),
      target,
      present,
      value,
      true,
      'literal',
    );
    if (plan.byteSize > modelLimit) throw new SessionFault('CapacityExceeded');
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
    const restore = !present && !edits.has(parent) && this.edits.has(parent);
    this.publish(base, edits, () =>
      apply(restore ? compose(base, edits, 'literal') : undefined),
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
    // An ID change can restore a much larger server record. Account for
    // the record before allocating either candidate.
    let bytes = live.byteSize;
    if (confirmed && affected !== update) {
      const row = old.get(affected);
      if (row && typeof row === 'object') {
        const accepted = planDataPatch(
          row,
          '/id',
          value !== null,
          value,
          true,
          keys,
        );
        const visible = this.model.get(affected);
        const replaced =
          visible && typeof visible === 'object'
            ? planDataPatch(visible, '/id', value !== null, value, true, keys)
                .byteSize
            : 0;
        bytes += accepted.byteSize - replaced;
      }
    }
    if (bytes > modelLimit) throw new SessionFault('CapacityExceeded');
    const release = budget?.reserve(wrapperBytes + bytes);
    try {
      const fields = [...this.fields].filter((field) =>
        invalidates(field.path),
      );
      const edits = new Map(this.edits);
      const base =
        confirmed && update
          ? new DataModel(confirmed.materialize() as Record<string, unknown>)
          : undefined;
      let rebuild = false;
      if (base) {
        for (const [key, edit] of edits) {
          if (invalidates(key)) {
            edits.delete(key);
            rebuild = true;
          } else if (covers(key, affected)) {
            const next = base.get(affected);
            remember(
              edits,
              base,
              key,
              nested(edit.value, affected.slice(key.length), next),
            );
            rebuild = true;
          }
        }
      } else edits.clear();
      const root =
        base && rebuild ? compose(base, edits, keys) : live.materialize();
      this.publish(base, edits, () => {
        this.installingRoot = true;
        apply(root);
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
