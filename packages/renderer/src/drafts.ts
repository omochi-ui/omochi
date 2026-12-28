import {
  DataModel,
  DataContext,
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

import { calendarDate, limitClock, parseClock } from './clock.js';

const modelLimit = 16 * 1024 * 1024;
const draftLimit = 4 * 1024 * 1024;
const fieldLimit = 10000;

export function pointer(path: string) {
  return dataPath(path, true)
    .map((key) => '/' + key.replaceAll('~', '~0').replaceAll('/', '~1'))
    .join('');
}

function parentPath(path: string) {
  return path.slice(0, path.lastIndexOf('/'));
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

// A template's map keys remain independent while its editors are hidden.
function dictionary(parent: string, owners: Owners) {
  return (
    parent === '/$local' ||
    parent === '/inputs' ||
    owners.some(({ row }) => parentPath(row) === parent)
  );
}

function affectedPath(
  update: string,
  before: DataModel,
  live: DataModel,
  value: unknown,
  ownership: Iterable<Ownership>,
) {
  if (!update.endsWith('/id')) return update;
  for (const { owners } of ownership)
    if (dictionary(parentPath(update), owners)) return update;
  const id = recordId(before.get(update));
  // An edit to the ID itself never transfers ownership to the local ID.
  // Removing a local-only ID can also cancel the row that contained it.
  const removed =
    before.get(parentPath(update)) == null &&
    recordId(live.get(update)) !== undefined;
  return id !== recordId(value) || removed ? parentPath(update) : update;
}

export type DraftOwner = {
  template: string;
  binding: string;
  row: string;
};
type Owners = readonly DraftOwner[];

function sameRows(a: Owners, b: Owners) {
  return (
    a.length === b.length && a.every((owner, i) => owner.row === b[i]!.row)
  );
}

// A static child inherits its parent's path. A template edge introduces a
// new owner even when its row has exactly the same path as its parent.
const templateParents = new WeakSet<DataContext>();
export function bindTemplate(context: DataContext) {
  templateParents.add(context);
  return () => {
    templateParents.delete(context);
  };
}

function foreignInput(
  context: DataContext,
  reads: (string | null)[],
  edits: Map<string, Draft>,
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
      if (!overlaps(path, key)) continue;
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
    root = put(root, dataPath(path, true), 0, edit.value);
  for (const row of restore)
    root = put(root, dataPath(row, true), 0, lookup(base, row));
  return root;
}

function lookup(root: unknown, path: string) {
  let current = root;
  for (const part of dataPath(path, true)) {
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

type Ownership = { owners: Owners; localIds: ReadonlySet<string> };
type Editor = { id: string; base: string; index?: number };
type Draft = Ownership & { value: unknown; bytes: number; editors: Editor[] };

function choiceValues(options: { value: string }[]) {
  return new Set(options.map((item) => item.value));
}

// Re-read the declaration and resolve relative bounds in the editor's row.
// The editor can be unmounted by the time a confirmation screen submits.
function validInput(context: DataContext, path: string, editor: Editor) {
  const surface = context.surface;
  const component = surface?.componentsModel.get(editor.id);
  if (!surface || !component) return true;
  const props = component.properties;
  const binding = props.value?.['@path'];
  if (typeof binding !== 'string') return true;
  const data = new DataContext(surface, editor.base, editor.index);
  if (pointer(data.resolvePath(binding)) !== path) return true;
  const value = data.dataModel.get<unknown>(path);
  switch (component.type) {
    case 'Slider':
      return (
        typeof value === 'number' &&
        value >= (props.min ?? 0) &&
        value <= props.max
      );
    case 'ChoicePicker': {
      const options = choiceValues(props.options);
      return (
        Array.isArray(value) &&
        (props.variant === 'multipleSelection' || value.length <= 1) &&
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
      if (props.enableTime) return limitClock(value, min, max) === value;
      const first = calendarDate(min) ?? parseClock(min)?.date;
      const last = calendarDate(max) ?? parseClock(max)?.date;
      return (!first || value >= first) && (!last || value <= last);
    }
    default:
      return true;
  }
}

// A sibling entered after an ID edit belongs to the displayed record.
// Retain earlier drafts if the server restores its original ID.
function editedIds(
  base: DataModel,
  path: string,
  owners: Owners,
  live: DataModel,
) {
  const ids = new Set<string>();
  for (let record of [path, ...owners.map((owner) => owner.row)]) {
    for (;;) {
      const id = record + '/id';
      if (
        id !== path &&
        !dictionary(record, owners) &&
        recordId(base.get(id)) !== recordId(live.get(id))
      )
        ids.add(id);
      if (!record) break;
      record = parentPath(record);
    }
  }
  return ids;
}
type Field = Ownership & {
  path: string;
  revision: Signal<number>;
  incomplete: boolean;
};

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

function remember(
  edits: Map<string, Draft>,
  base: DataModel,
  path: string,
  value: unknown,
  { owners, localIds, editors }: Ownership & { editors: Editor[] },
) {
  const original = inherited(edits, base, path);
  if (equal(original, value)) {
    edits.delete(path);
    return;
  }
  let bytes = jsonStringBytes(path) + measureJson(value, 'literal').byteSize;
  for (const editor of editors)
    bytes += jsonStringBytes(editor.id) + jsonStringBytes(editor.base);
  for (const { template, binding, row } of owners)
    bytes +=
      jsonStringBytes(template) +
      jsonStringBytes(binding) +
      jsonStringBytes(row);
  for (const id of localIds) bytes += jsonStringBytes(id);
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
  edits.set(path, { value: stored, bytes, owners, localIds, editors });
}

// When a leaf update makes two anonymous rows identical either position
// could represent the old record. Invalidate both, regardless of patch order.
function invalidatedBranches(
  before: DataModel,
  path: string,
  after: unknown,
  live: DataModel,
  writing: boolean,
) {
  const rows = new Set<string>();
  let prefix = '';
  for (const key of path.split('/').filter(Boolean)) {
    const siblings = before.get<unknown>(prefix);
    // A draft can create an implicit container before the first server
    // child arrives. Keep only edits whose keys still have the same meaning.
    const local = live.get<unknown>(prefix);
    if (
      writing &&
      local != null &&
      (typeof local !== 'object' ||
        Array.isArray(local) !== Array.isArray(lookup(after, prefix)))
    ) {
      rows.add(prefix);
      break;
    }
    const parent = prefix;
    prefix += '/' + key;
    if (!Array.isArray(siblings) || !siblings.length) continue;
    const next = lookup(after, prefix);
    if (
      !next ||
      typeof next !== 'object' ||
      Array.isArray(next) ||
      ('id' in next && recordId(next.id) !== undefined) ||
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
  private installingRoot?: { target: string; remount: boolean };
  private version = 0;
  private source: Owners = [];
  private constraints = new Map<string, Set<Editor>>();

  // Bind just the mounted editor. Other writes to the public model have
  // no implicit template owner, even when the same path is on screen.
  bindEditor(context: DataContext, owners: Owners, id?: string) {
    const set = context.set;
    const field = id ? context.surface?.componentsModel.get(id) : undefined;
    const binding = field?.properties.value?.['@path'];
    let cleanup: (() => void) | undefined;
    if (
      field &&
      typeof binding === 'string' &&
      ['ChoicePicker', 'DateTimeInput', 'Slider'].includes(field.type)
    ) {
      const path = pointer(context.resolvePath(binding));
      const editor = {
        id: field.id,
        base: context.path,
        index: context.explicitIndex,
      };
      const editors = this.constraints.get(path) ?? new Set<Editor>();
      // A later screen can introduce a constraint on an earlier edit.
      // Account for its source in the same draft budget as the write.
      const draft = this.edits.get(path);
      if (
        draft &&
        this.base &&
        !draft.editors.some(
          (previous) =>
            previous.id === editor.id &&
            previous.base === editor.base &&
            previous.index === editor.index,
        )
      ) {
        remember(this.edits, this.base, path, draft.value, {
          ...draft,
          editors: [...draft.editors, editor],
        });
      }
      editors.add(editor);
      this.constraints.set(path, editors);
      cleanup = () => {
        editors.delete(editor);
        if (!editors.size) this.constraints.delete(path);
      };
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
      } finally {
        this.source = [];
      }
    };
    return () => {
      cleanup?.();
      context.set = set;
    };
  }

  // Recheck each owner against the candidate that already contains the
  // server write. Losing a collection edit can in turn remove another owner.
  private projectRemaining(
    base: unknown,
    edits: Map<string, Draft>,
    reset: Set<Field>,
  ) {
    const previous = this.edits;
    const live = this.model;
    for (;;) {
      const projection = overlay(base, edits);
      const before = edits.size;
      function expired({ owners, localIds }: Ownership) {
        for (const id of localIds)
          if (recordId(live.get(id)) !== recordId(lookup(projection, id)))
            return true;
        return owners.some(({ row }) => {
          const next = lookup(projection, row);
          // A child edit can materialize an entire row in a vacant slot.
          if (next === undefined || (next === null && live.get(row) != null))
            return true;
          for (let parent = row; ; parent = parentPath(parent)) {
            if (previous.has(parent) && !edits.has(parent))
              return !equal(live.get(row), next);
            if (!parent) return false;
          }
        });
      }
      for (const [key, draft] of edits) if (expired(draft)) edits.delete(key);
      if (edits.size !== before) continue;
      for (const field of this.fields) if (expired(field)) reset.add(field);
      return projection;
    }
  }

  planComponents(components: readonly { id: string; children?: unknown }[]) {
    if (!this.edits.size) return;
    const bindings = new Map<string, string>();
    for (const { id, children } of components)
      if (
        children &&
        typeof children === 'object' &&
        'path' in children &&
        typeof children.path === 'string'
      )
        bindings.set(id, children.path);
    if (!bindings.size) return;
    const edits = new Map(this.edits);
    for (const [key, edit] of edits)
      if (
        edit.owners.some(({ template, binding }, index) => {
          const next = bindings.get(template);
          if (next === undefined) return false;
          const base = new DataContext(
            this.model,
            edit.owners[index - 1]?.row ?? '/',
          );
          return (
            pointer(base.resolvePath(next)) !==
            pointer(base.resolvePath(binding))
          );
        })
      )
        edits.delete(key);
    if (edits.size === this.edits.size) return;
    const reset = new Set<Field>();
    const projection = this.projectRemaining(this.confirmed, edits, reset);
    if (measureJson(projection, 'literal').byteSize > modelLimit)
      throw new SessionFault('CapacityExceeded');
    return { root: materializeJson(projection, 'literal'), edits, reset };
  }

  changed(plan?: {
    root: unknown;
    edits: Map<string, Draft>;
    reset: Set<Field>;
  }) {
    if (!plan) {
      this.version++;
      return;
    }
    this.publish(this.base, plan.edits, () => {
      this.installingRoot = { target: '', remount: false };
      this.model.set('/', plan.root);
      this.resetFields(plan.reset);
      this.liveBytes = undefined;
    });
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
      return true;
    };
    const admitted =
      ready() &&
      !foreignInput(context, paths, this.edits) &&
      [...this.edits].every(
        ([path, { editors }]) =>
          !uses(path) ||
          editors.every((editor) => validInput(context, path, editor)),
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

  field(path: string, owners: Owners = []) {
    const field: Field = {
      path: pointer(path),
      localIds: new Set(),
      owners,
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
      get isIncomplete() {
        return field.incomplete;
      },
      incomplete: (value: boolean, edited = true) => {
        // Blur can reveal a partial value for the first time, but merely
        // revisiting an unfinished field must not change its owner.
        if (value && field.incomplete && !edited) return;
        field.localIds =
          value && this.base
            ? editedIds(this.base, field.path, owners, this.model)
            : new Set();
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
    const replaced = ({ row }: DraftOwner) =>
      covers(target, row) &&
      !equal(this.model.get(row), lookup(value, row.slice(target.length)));
    for (const [key, draft] of edits) {
      if (draft.owners.some(replaced)) {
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
      owners: this.source,
      // Retain all the constraints on this binding, including controls
      // that share it with the field used for the edit.
      editors: [
        ...(this.constraints.get(target) ??
          this.edits.get(target)?.editors ??
          []),
      ],
      localIds: editedIds(base, target, this.source, this.model),
    });
    const restore =
      discarded ||
      nested ||
      (!present && !edits.has(target) && edits.size < this.edits.size) ||
      (target.endsWith('/id') && recordId(previous) !== recordId(value));
    const fields = new Set(
      [...this.fields].filter((field) => field.owners.some(replaced)),
    );
    const projection = restore
      ? this.projectRemaining(base.get('/'), edits, fields)
      : undefined;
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
    this.publish(base, edits, () => {
      // Web Core leaves holes when extending arrays. Templates skip holes,
      // so publish the same explicit null rows as wire patches do.
      apply(
        restore
          ? materializeJson(projection, 'literal')
          : patch?.createsGaps
            ? patch.materialize()
            : undefined,
        discarded ||
          !target ||
          Array.isArray(previous) ||
          Array.isArray(value) ||
          Array.isArray(this.model.get(parentPath(target))),
      );
      this.liveBytes = restore ? undefined : bytes;
      this.resetFields(fields);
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
    const affected = affectedPath(update, old, this.model, value, [
      ...this.edits.values(),
      ...this.fields,
    ]);
    const after = overlay(this.confirmed, [
      [update, { value: value ?? undefined }],
    ]);
    const invalidated =
      update && (this.base || this.fields.size)
        ? invalidatedBranches(old, update, after, this.model, value !== null)
        : new Set<string>();
    const remount = invalidated.size > 0 || affected !== update;
    invalidated.add(affected);
    function invalidates(path: string) {
      for (;;) {
        if (invalidated.has(path)) return true;
        if (!path) return false;
        path = parentPath(path);
      }
    }
    const expired = (path: string, { owners, localIds }: Ownership) =>
      invalidates(path) ||
      owners.some(({ row }) => invalidates(row)) ||
      localIds.has(update);
    const fields = new Set(
      [...this.fields].filter((field) => expired(field.path, field)),
    );
    const edits = new Map(this.edits);
    let recompose = false;
    for (const [key, draft] of edits) {
      if (expired(key, draft)) {
        edits.delete(key);
        recompose = true;
      } else {
        // Apply authoritative descendants to the parent itself, without
        // folding later edits or their ownership into that parent.
        const replacements = [...invalidated].filter((row) => covers(key, row));
        if (!replacements.length) continue;
        const patched = overlay(after, [[key, draft]], replacements);
        edits.set(key, { ...draft, value: lookup(patched, key) });
        recompose = true;
      }
    }
    const projected = recompose
      ? planDataPatch(
          {},
          '/',
          true,
          this.projectRemaining(after, edits, fields),
          true,
          keys,
        )
      : !this.base
        ? confirmed
        : planDataPatch(
            this.model.get('/'),
            path,
            value !== null,
            value,
            true,
            keys,
          );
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
          if (typeof edit.value !== 'object' && !covers(key, update)) continue;
          if (equal(lookup(root, key), inherited(edits, base, key))) {
            dropBranch(edits, key);
          } else remember(edits, base, key, edit.value, edit);
        }
      }
      this.publish(base, edits, () => {
        // Core publishes the projected root. Preserve the original path
        // so expansion can still recognize a replaced map or row.
        this.installingRoot = {
          target: affected,
          remount:
            !update ||
            remount ||
            Array.isArray(old.get(parentPath(update))) ||
            Array.isArray(value),
        };
        apply(root);
        this.liveBytes = projected.byteSize;
        this.resetFields(fields);
      });
    } finally {
      release?.();
    }
  }

  private resetFields(fields: Iterable<Field>) {
    for (const field of fields) {
      field.incomplete = false;
      field.localIds = new Set();
      setValue(field.revision, peekValue(field.revision) + 1);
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
      this.installingRoot = undefined;
      this.writing = false;
    }
  }
}
