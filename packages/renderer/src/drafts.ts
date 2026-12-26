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

function pointer(path: string) {
  return dataPath(path, true)
    .map((key) => '/' + key.replaceAll('~', '~0').replaceAll('/', '~1'))
    .join('');
}

function covers(parent: string, path: string) {
  return path === parent || path.startsWith(parent + '/');
}

// A local edit to an ID cannot grant ownership of another record.
function ownerChanged(
  path: string,
  update: string,
  before: DataModel,
  value: unknown,
) {
  if (!update.endsWith('/id') || !covers(update.slice(0, -3), path))
    return false;
  const id = (v: unknown) =>
    typeof v === 'string' || typeof v === 'number' ? v : undefined;
  return id(before.get(update)) !== id(value);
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
  if (total > 4 * 1024 * 1024 || (!edits.has(path) && edits.size >= 10000))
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
    apply: () => DataModel,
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
    if (plan.byteSize > 16 * 1024 * 1024)
      throw new SessionFault('CapacityExceeded');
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
    this.publish(base, edits, apply);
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
    if (confirmed && confirmed.byteSize > 16 * 1024 * 1024)
      throw new SessionFault('CapacityExceeded');
    const release = budget?.reserve(wrapperBytes + live.byteSize);
    let extra: (() => void) | undefined;
    try {
      const old = this.base ?? this.model;
      const fields = [...this.fields].filter(
        (field) =>
          covers(update, field.path) ||
          ownerChanged(field.path, update, old, value),
      );
      const edits = new Map(this.edits);
      let root = live.materialize();
      let base: DataModel | undefined;
      if (confirmed && update) {
        base = new DataModel(
          confirmed.materialize() as Record<string, unknown>,
        );
        let rebuild = false;
        for (const [key, edit] of edits) {
          if (covers(update, key) || ownerChanged(key, update, old, value)) {
            edits.delete(key);
            rebuild = true;
          } else if (covers(key, update)) {
            remember(
              edits,
              base,
              key,
              nested(edit.value, update.slice(key.length), value ?? undefined),
            );
          }
        }
        if (rebuild) {
          // Restore from accepted server data, never by undoing old edits.
          const projection = new DataModel(base.get('/'));
          for (const [key, edit] of edits)
            projection.set(key, edit.value, true);
          const size = measureJson(projection.get('/'), keys).byteSize;
          if (size > live.byteSize)
            extra = budget?.reserve(size - live.byteSize);
          root = materializeJson(projection.get('/'), keys);
        }
      } else edits.clear();
      this.publish(base, edits, () => {
        this.installingRoot = true;
        apply(root);
        for (const field of fields) {
          field.incomplete = false;
          setValue(field.revision, peekValue(field.revision) + 1);
        }
      });
    } finally {
      extra?.();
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
