import {
  assertMessageSurfaceId,
  withComponentType,
} from './surface-message.js';
import { validCheckPattern } from './validation-pattern.js';
import { identifier } from './xid.js';
import { isCalendarDate, isClockTime, isDateTime } from './clock-format.js';
import {
  fitsV1PathSegment,
  isArrayIndex,
  MAX_V1_PATH_SEGMENTS,
  updateAtPointer,
  v1PointerParts,
} from './data-model.js';
import {
  MAX_REPLAY_DEPTH,
  REPLAY_BODY_DEPTH,
  PROHIBITED_KEYS,
} from './data-path.js';
import {
  A2uiMessageSchema,
  type A2uiMessage,
  type CreateSurfaceMessage,
} from '@a2ui/web_core/v0_9';

type Component = Record<string, unknown> & { id: string };
type Body = { surfaceId: string };
type Create = Body & {
  catalogId: string;
  sendDataModel?: boolean;
  components?: Component[];
  dataModel?: Record<string, unknown>;
  metadata?: Record<string, unknown>;
};
export type V1Message = { version: '1.0' } & (
  | { createSurface: Create }
  | { updateComponents: Body & { components: Component[] } }
  | { updateDataModel: Body & { path?: string; value: unknown } }
  | { deleteSurface: Body }
);
type Message = A2uiMessage | V1Message;

declare const parsedSurfaceMessage: unique symbol;
export type ParsedSurfaceMessage = Message & {
  readonly [parsedSurfaceMessage]: true;
};

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

// Validate both outgoing declarations and incoming replay data before copying.
// A structured clone alone would erase prototypes or retain non-JSON objects.
function replayContainer(value: unknown, depth: number): value is object {
  if (typeof value === 'number' && !Number.isFinite(value))
    throw new Error('non-finite replay number');
  if (
    value === null ||
    typeof value === 'string' ||
    typeof value === 'boolean' ||
    typeof value === 'number'
  )
    return false;
  if (
    typeof value !== 'object' ||
    typeof (value as { toJSON?: unknown }).toJSON === 'function'
  )
    throw new Error('non-JSON model value');
  if (depth >= MAX_REPLAY_DEPTH) throw new Error('replay depth exceeded');
  const proto = Object.getPrototypeOf(value);
  if (!Array.isArray(value) && proto !== null && proto !== Object.prototype)
    throw new Error('non-JSON model object');
  return true;
}

// Include the service frame and the two update envelope levels.
export function validateReplayDepth(
  value: unknown,
  depth = REPLAY_BODY_DEPTH,
): void {
  if (replayContainer(value, depth))
    for (const child of Object.values(value))
      validateReplayDepth(child, depth + 1);
}
export function validMetadata(value: unknown) {
  return (
    record(value) &&
    Object.keys(value).every((k) => k === 'extensions') &&
    (!('extensions' in value) ||
      (record(value.extensions) &&
        Object.keys(value.extensions).every((k) => identifier.test(k))))
  );
}
export function validIndex(value: Record<string, unknown>): boolean {
  if ('catalogId' in value) return false;
  if (!('args' in value)) return true;
  const args = value.args;
  return (
    record(args) &&
    Object.entries(args).every(
      ([key, v]) =>
        key === 'offset' &&
        ((typeof v === 'number' && Number.isFinite(v)) ||
          (record(v) && v['@call'] !== 'omochiMergeObjects' && expression(v))),
    )
  );
}
function expression(value: unknown): boolean {
  if (!record(value)) return false;
  if ('@path' in value)
    return (
      typeof value['@path'] === 'string' && Object.keys(value).length === 1
    );
  const name = value['@call'];
  return (
    typeof name === 'string' &&
    (identifier.test(name) || (name === '@index' && validIndex(value))) &&
    (!('args' in value) ||
      (record(value.args) &&
        Object.keys(value.args).every((k) => identifier.test(k)))) &&
    (!('catalogId' in value) || typeof value.catalogId === 'string') &&
    Object.keys(value).every((k) => ['@call', 'catalogId', 'args'].includes(k))
  );
}
function validAction(action: unknown): boolean {
  if (!record(action) || Object.keys(action).length !== 1) return false;
  if ('functionCall' in action) {
    const call = action.functionCall;
    return record(call) && '@call' in call && expression(call);
  }
  const event = action.event;
  return (
    record(event) &&
    typeof event.name === 'string' &&
    Object.keys(event).every((key) =>
      ['name', 'context', 'userMessage'].includes(key),
    ) &&
    (!('context' in event) ||
      (record(event.context) &&
        Object.values(event.context).every(
          (entry) =>
            entry !== null &&
            (!record(entry) ||
              expression(entry) ||
              Object.keys(entry).every(
                (key) => !key.startsWith('@') || key.startsWith('@@'),
              )),
        ))) &&
    (!('userMessage' in event) || stringValue(event.userMessage))
  );
}

// Basic formatters and @index may supply arguments, but the outermost
// call must return a boolean or validation result.
const stringCalls = new Set([
  'formatString',
  'formatNumber',
  'formatCurrency',
  'formatDate',
  'pluralize',
]);
const nonConditionCalls = new Set([
  ...stringCalls,
  '@index',
  'openUrl',
  'omochiNull',
]);

const validationCalls = new Set([
  'required',
  'regex',
  'length',
  'numeric',
  'email',
]);
const booleanCalls = new Set(['and', 'or', 'not']);

export function basicCallKind(name: string) {
  if (validationCalls.has(name)) return 'validationResult';
  if (booleanCalls.has(name)) return 'boolean';
  if (nonConditionCalls.has(name) || name === 'omochiMergeObjects')
    return 'other';
  return undefined;
}

function canBeBoolean(value: unknown, basic: boolean): boolean {
  if (typeof value === 'boolean') return true;
  if (!record(value)) return false;
  const call = value['@call'];
  return (
    '@path' in value ||
    (typeof call === 'string' &&
      call !== '@index' &&
      (!basic ||
        (!nonConditionCalls.has(call) && !validationCalls.has(call))) &&
      call !== 'omochiMergeObjects')
  );
}

// Keep relative paths distinct until a template provides their row scope.
// Split before decoding so an escaped slash remains part of a key.
export function mergePath(path: string, atRoot: boolean): string {
  // Bare tildes and ~0 name the same key. Preserve valid ~0 and ~1 escapes.
  const parts = path
    .replace(/~(?![01])/g, '~0')
    .split('/')
    .filter(Boolean);
  if (atRoot && path === '.') return '';
  if (atRoot || path.startsWith('/'))
    return parts.length ? '/' + parts.join('/') : '';
  return parts.length && path !== '.' ? './' + parts.join('/') : '.';
}

type CheckScope = {
  basic?: boolean;
  atRoot?: boolean;
  collections?: ReadonlySet<string>;
  someMount?: (
    relevant: ReadonlySet<string>,
    matches: (paths: ReadonlySet<string>) => boolean,
  ) => boolean;
};

function mountsTogether(
  someMount: CheckScope['someMount'],
  groups: Set<string>[],
) {
  return (
    someMount?.(new Set(groups.flatMap((group) => [...group])), (paths) =>
      groups.every((group) => [...group].some((path) => paths.has(path))),
    ) ?? false
  );
}

export function numberArgument(name: unknown, key: string) {
  return (
    (name === '@index' && key === 'offset') ||
    ((name === 'formatNumber' || name === 'formatCurrency') &&
      (key === 'decimals' || key === 'value')) ||
    ((name === 'numeric' || name === 'pluralize') && key === 'value')
  );
}

export function booleanArgument(name: unknown) {
  if (name === 'not') return 'value';
  if (name === 'and' || name === 'or') return 'values';
  if (name === 'formatNumber' || name === 'formatCurrency') return 'grouping';
}
export function basicArgumentRole(name: unknown, key: string) {
  if (name === 'openUrl' && key === 'url') return 'url';
  if (key === booleanArgument(name)) return 'boolean';
  if (name === 'length' && key === 'value') return 'length';
  if (numberArgument(name, key))
    return key === 'decimals' ? 'number' : 'numberOrString';
  return 'value';
}

function booleanOperands(name: unknown, args: unknown): unknown[] {
  const key = booleanArgument(name);
  if (!key || !record(args)) return [];
  const value = args[key];
  return key === 'values' && Array.isArray(value) ? value : [value];
}

// Only strict consumers narrow a binding. DynamicString and DynamicBoolean
// also accept coercible values, unlike a validation result's valid field.
const OBJECT = 1,
  ARRAY = 2,
  STRING = 4,
  NUMBER = 8,
  BOOLEAN = 16;

function requireType(
  types: Map<string, number>,
  path: string,
  allowed: number,
) {
  const common =
    (types.get(path) ?? (path === '' ? OBJECT : allowed)) & allowed;
  types.set(path, common);
  return common !== 0;
}

// Each shallow merge owns its keys. All merges in one condition share
// reads and restrictions on which paths can supply valid.
type MergeBindings = {
  reads: Set<string>;
  types: Map<string, number>;
  forbidden: Set<string>;
  excludedBy: Map<string, Set<string>>;
  required: Set<string>[];
  exclusive: Set<string>[];
};

// Only certain Basic arguments coerce resolved strings. Literal numbers
// are checked separately against the wire schema.
const argumentTypes = {
  number: NUMBER,
  numberOrString: NUMBER | STRING,
  length: STRING | ARRAY,
  url: STRING,
  value: 0,
  boolean: 0,
};

function canMerge(
  args: unknown,
  validation: boolean,
  scope: CheckScope = {},
  shared?: MergeBindings,
): boolean {
  const { basic = true, atRoot = false, collections, someMount } = scope;
  if (!record(args) || !Array.isArray(args.objects)) return false;
  const pending: unknown[] = [...args.objects];
  const keys = new Set<string>();
  // A repeated binding must be empty to avoid duplicate keys. A binding
  // used for valid must be boolean and cannot also be an object operand.
  const paths = new Map<string, number>();
  let validPath: string | undefined;
  let extension = false;
  while (pending.length) {
    const item = pending.pop();
    if (!record(item)) return false;
    const call = item['@call'];
    if (call === 'omochiMergeObjects') {
      if (!record(item.args) || !Array.isArray(item.args.objects)) return false;
      for (const child of item.args.objects) pending.push(child);
    } else if (basic && typeof call === 'string' && validationCalls.has(call)) {
      if (keys.has('valid')) return false;
      keys.add('valid');
    } else if (typeof call === 'string') {
      if (
        call === '@index' ||
        (basic && (nonConditionCalls.has(call) || booleanCalls.has(call)))
      )
        return false;
      extension = true;
    } else if (typeof item['@path'] === 'string') {
      const path = mergePath(item['@path'], atRoot);
      paths.set(path, (paths.get(path) ?? 0) + 1);
    } else {
      for (const [wire, value] of Object.entries(item)) {
        const key = wire.startsWith('@@') ? wire.slice(1) : wire;
        if (
          keys.has(key) ||
          (validation && key === 'valid' && !canBeBoolean(value, basic))
        )
          return false;
        if (
          validation &&
          key === 'valid' &&
          record(value) &&
          typeof value['@path'] === 'string'
        )
          validPath = mergePath(value['@path'], atRoot);
        keys.add(key);
      }
    }
  }
  // Every operand is resolved recursively, including call arguments.
  const bindings: MergeBindings = shared ?? {
    reads: new Set(),
    types: new Map(),
    forbidden: new Set(),
    excludedBy: new Map(),
    required: [],
    exclusive: [],
  };
  const { reads, types, forbidden, excludedBy, required } = bindings;
  for (const path of paths.keys())
    if (!requireType(types, path, OBJECT)) return false;
  if (validPath !== undefined && !requireType(types, validPath, BOOLEAN))
    return false;
  const nested: [unknown, boolean][] = [];
  const checks = new Set<unknown>();
  if (!shared) pending.push(args.objects);
  while (pending.length) {
    const value = pending.pop();
    if (record(value)) {
      const name = value['@call'];
      if ((basic || name === '@index') && record(value.args))
        for (const [key, arg] of Object.entries(value.args)) {
          if (!record(arg) || typeof arg['@path'] !== 'string') continue;
          const role = basicArgumentRole(name, key);
          const allowed = argumentTypes[role];
          if (
            allowed &&
            !requireType(types, mergePath(arg['@path'], atRoot), allowed)
          )
            return false;
        }
      if (basic) {
        for (const operand of booleanOperands(value['@call'], value.args))
          checks.add(operand);
      }
      if (name === 'omochiMergeObjects')
        nested.push([value.args, checks.has(value)]);
    }
    if (record(value) && typeof value['@path'] === 'string')
      reads.add(mergePath(value['@path'], atRoot));
    else if (value && typeof value === 'object')
      for (const item of Object.values(value)) pending.push(item);
  }
  for (const [child, check] of nested)
    if (!canMerge(child, check, scope, bindings)) return false;
  // Every descendant read forces an ancestor operand to contribute its
  // next key. Reusing the same ancestor in several reads contributes it once.
  const forced = new Map<string, string>();
  const conditional = new Map<string, Map<string, string>>();
  const lengths = new Set(Array.from(paths.keys(), (path) => path.length));
  for (const source of [...reads, ...(collections ?? [])]) {
    // Mounting a template requires a nonempty collection.
    const collection = collections?.has(source);
    if (
      collection &&
      ((paths.get(source) ?? 0) > 1 ||
        !requireType(types, source, OBJECT | ARRAY))
    )
      return false;
    for (
      let i = source.indexOf('/');
      i !== -1;
      i = source.indexOf('/', i + 1)
    ) {
      const end = source.indexOf('/', i + 1);
      const parent = source.slice(0, i);
      if (!shared && types.has(parent)) {
        const part = source.slice(i + 1, end < 0 ? undefined : end);
        if (
          !requireType(
            types,
            parent,
            isArrayIndex(part) ? OBJECT | ARRAY : OBJECT,
          )
        )
          return false;
      }
      if (!lengths.has(i)) continue;
      const count = paths.get(parent);
      if (!count) continue;
      const key = source
        .slice(i + 1, end < 0 ? undefined : end)
        .replaceAll('~1', '/')
        .replaceAll('~0', '~');
      if (
        count > 1 ||
        (validation &&
          key === 'valid' &&
          (end !== -1 || !requireType(types, source, BOOLEAN))) ||
        keys.has(key) ||
        (forced.has(key) && forced.get(key) !== parent)
      )
        return false;
      if (reads.has(source)) forced.set(key, parent);
      else {
        // Independent mounts of a shared child need not have both keys.
        const providers = conditional.get(key) ?? new Map<string, string>();
        for (const [prior, other] of providers)
          if (
            parent !== other &&
            mountsTogether(someMount, [new Set([source]), new Set([prior])])
          )
            return false;
        providers.set(source, parent);
        conditional.set(key, providers);
      }
    }
  }
  const provider = forced.get('valid');
  for (const [path, count] of paths) {
    if (
      count > 1 ||
      keys.has('valid') ||
      (provider !== undefined && provider !== path)
    )
      forbidden.add(path);
    for (const [mount, owner] of conditional.get('valid') ?? []) {
      if (owner === path) continue;
      const exclusions = excludedBy.get(path) ?? new Set<string>();
      exclusions.add(mount);
      excludedBy.set(path, exclusions);
    }
  }
  const candidates = new Set(paths.keys());
  if (
    provider !== undefined ||
    (validation && !extension && !keys.has('valid'))
  )
    required.push(candidates);
  else if (candidates.size > 1) bindings.exclusive.push(candidates);
  return !!shared || compatibleProviders(bindings, someMount);
}

// Every merge can have at most one provider. When a check has only one
// choice left, exclude its peers everywhere before testing mount chains.
function compatibleProviders(
  { required, exclusive, forbidden, excludedBy }: MergeBindings,
  someMount: CheckScope['someMount'],
) {
  if (someMount && excludedBy.size) {
    // Independent merges have independent satisfiability. Avoid
    // enumerating combinations of their paths through shared components.
    const groups = [...required, ...exclusive];
    const uses = new Map<string, number[]>();
    for (const [index, group] of groups.entries()) {
      for (const path of group) {
        const siblings = uses.get(path) ?? [];
        siblings.push(index);
        uses.set(path, siblings);
      }
    }
    const seen = new Set<number>();
    for (const first of required.keys()) {
      const partition = {
        required: [] as Set<string>[],
        exclusive: [] as Set<string>[],
      };
      const paths = new Set<string>();
      const pending = [first];
      while (pending.length) {
        const index = pending.pop()!;
        if (seen.has(index)) continue;
        seen.add(index);
        const group = groups[index]!;
        (index < required.length
          ? partition.required
          : partition.exclusive
        ).push(group);
        for (const path of group) {
          if (paths.has(path)) continue;
          paths.add(path);
          for (const neighbor of uses.get(path)!) pending.push(neighbor);
        }
      }
      const exclusions = new Map<string, Set<string>>();
      for (const provider of paths) {
        for (const mount of excludedBy.get(provider) ?? []) {
          const providers = exclusions.get(mount) ?? new Set();
          providers.add(provider);
          exclusions.set(mount, providers);
        }
      }
      if (
        exclusions.size &&
        someMount(new Set(exclusions.keys()), (mounts) => {
          const blocked = new Set(forbidden);
          for (const mount of mounts)
            for (const provider of exclusions.get(mount)!)
              blocked.add(provider);
          return !compatibleProviders(
            {
              reads: new Set(),
              types: new Map(),
              forbidden: blocked,
              excludedBy: new Map(),
              required: partition.required.map((group) => new Set(group)),
              exclusive: partition.exclusive.map((group) => new Set(group)),
            },
            undefined,
          );
        })
      )
        return false;
    }
  }
  const uses = new Map<string, Set<string>[]>();
  const checks = new Set(required);
  const pending: string[] = [];
  for (const group of [...required, ...exclusive]) {
    for (const path of group) {
      if (forbidden.has(path)) {
        group.delete(path);
        continue;
      }
      const peers = uses.get(path) ?? [];
      peers.push(group);
      uses.set(path, peers);
    }
    if (checks.has(group) && group.size === 1) pending.push(...group);
  }
  while (pending.length) {
    const path = pending.pop()!;
    for (const group of uses.get(path) ?? []) {
      for (const peer of group) {
        if (peer === path) continue;
        for (const other of uses.get(peer) ?? []) {
          if (other.delete(peer) && checks.has(other) && other.size === 1)
            pending.push(...other);
        }
        uses.delete(peer);
      }
    }
    uses.delete(path);
  }
  if (!pruneIncompatibleProviders(required, exclusive, excludedBy))
    return false;
  return required.every((candidates) => {
    const groups: Set<string>[] = [];
    for (const path of candidates) {
      const exclusions = excludedBy.get(path);
      if (!exclusions) return true;
      groups.push(exclusions);
    }
    return groups.length > 0 && !mountsTogether(someMount, groups);
  });
}

// A required pair needs at least one provider. Every merge (including a
// plain object merge) needs at most one. Encode these binary constraints
// as implications. Each node and its negation occupy adjacent indices.
function pruneIncompatibleProviders(
  required: Set<string>[],
  exclusive: Set<string>[],
  excludedBy: MergeBindings['excludedBy'],
) {
  if (!required.some((group) => group.size >= 2)) return true;
  const edges: number[][] = [];
  const ids = new Map<string, number>();
  function variable() {
    return edges.push([], []) - 2;
  }
  function imply(a: number, b: number) {
    edges[a]!.push(b);
    edges[b ^ 1]!.push(a ^ 1);
  }
  const groups = [...required, ...exclusive];
  for (const [i, group] of groups.entries()) {
    if (group.size < 2) continue;
    const paths = Array.from(group, (path) => {
      if (!ids.has(path)) ids.set(path, variable());
      return ids.get(path)!;
    });
    if (i < required.length && paths.length === 2)
      imply(paths[0]! ^ 1, paths[1]!);
    // A prefix flag avoids generating every pair of a large group.
    let prior = paths[0]!;
    for (let j = 1; j < paths.length; j++) {
      const path = paths[j]!;
      imply(prior, path ^ 1);
      if (j + 1 < paths.length) {
        const prefix = variable();
        imply(prior, prefix);
        imply(path, prefix);
        prior = prefix;
      }
    }
  }
  // Iterative Kosaraju. The contrapositive of every edge is already
  // present, so complementing both ends gives the transpose.
  const order: number[] = [];
  const seen = new Set<number>();
  for (const start of edges.keys()) {
    const stack = [start];
    while (stack.length) {
      const node = stack.pop()!;
      if (node < 0) order.push(~node);
      else if (!seen.has(node)) {
        seen.add(node);
        stack.push(~node);
        for (const next of edges[node]!) stack.push(next);
      }
    }
  }
  const components = new Map<number, number>();
  for (const start of order.reverse()) {
    const stack = [start];
    while (stack.length) {
      const node = stack.pop()!;
      if (components.has(node)) continue;
      if (components.get(node ^ 1) === start) return false;
      components.set(node, start);
      for (const next of edges[node ^ 1]!) stack.push(next ^ 1);
    }
  }
  // Force one provider per larger group on top of the binary solution.
  // Split independent components so conflicts cannot replay unrelated choices.
  const owner = new Map<number, number[][]>();
  const partitions = new Set<number[][]>();
  for (const group of required) {
    if (group.size < 3) continue;
    const paths = Array.from(group, (path) => ids.get(path)!);
    const root = paths[0]!;
    const choices = owner.get(root) ?? [];
    const stack = [root];
    while (stack.length) {
      const node = stack.pop()!;
      if (owner.has(node)) continue;
      owner.set(node, choices);
      for (const next of edges[node]!) stack.push(next);
      stack.push(node ^ 1);
    }
    choices.push(paths);
    partitions.add(choices);
  }
  for (const choices of partitions)
    if (!canSupply(edges, choices)) return false;
  if (excludedBy.size) {
    const viable = new Map<number, boolean>();
    for (const group of required) {
      if (group.size < 2) continue;
      for (const path of group) {
        const start = ids.get(path)!;
        if (!viable.has(start))
          viable.set(start, canSupply(edges, owner.get(start) ?? [], start));
        if (!viable.get(start)) group.delete(path);
        else if (!excludedBy.has(path)) break;
      }
    }
  }
  return true;
}

function canSupply(edges: number[][], choices: number[][], start?: number) {
  // Every implication has a single cause. Track the decision that forced
  // each literal, so a failed group skips all unrelated choices.
  const selected = new Map<number, number>();
  const trail: number[] = [];
  function force(provider: number, level: number) {
    const stack = [provider];
    while (stack.length) {
      const node = stack.pop()!;
      if (selected.has(node ^ 1)) return selected.get(node ^ 1);
      if (selected.has(node)) continue;
      selected.set(node, level);
      trail.push(node);
      for (const next of edges[node]!) stack.push(next);
    }
    return undefined;
  }
  if (start !== undefined && force(start, 0) !== undefined) return false;
  type Decision = {
    index: number;
    checkpoint: number;
    paths: number[];
    next: number;
    conflicts: Set<number>;
  };
  const decisions: Decision[] = [];
  let index = 0;
  for (;;) {
    while (
      index < choices.length &&
      choices[index]!.some((id) => selected.has(id))
    )
      index++;
    if (index === choices.length) return true;
    decisions.push({
      index,
      checkpoint: trail.length,
      paths: choices[index]!,
      next: 0,
      conflicts: new Set(),
    });
    for (;;) {
      const frame = decisions.at(-1)!;
      if (frame.next === frame.paths.length) {
        if (!frame.conflicts.size) return false;
        let latest = 0;
        for (const level of frame.conflicts) latest = Math.max(latest, level);
        decisions.length = latest;
        for (const level of frame.conflicts)
          if (level !== latest) decisions.at(-1)!.conflicts.add(level);
        continue;
      }
      while (trail.length > frame.checkpoint) selected.delete(trail.pop()!);
      const id = frame.paths[frame.next++]!;
      const cause = force(id, decisions.length);
      if (cause === undefined) {
        index = frame.index + 1;
        break;
      }
      if (cause > 0 && cause < decisions.length) frame.conflicts.add(cause);
    }
  }
}

// A non-merge consumer can impose constraints across its arguments too.
function validOperand(name: string, args: unknown, scope: CheckScope) {
  return canMerge(
    name === 'omochiMergeObjects'
      ? args
      : { objects: [{ valid: true, expression: { '@call': name, args } }] },
    true,
    scope,
  );
}

export function isNonConditionCall(
  name: unknown,
  args?: unknown,
  scope: CheckScope & { hint?: unknown } = {},
): boolean {
  const { hint } = scope;
  return (
    typeof name === 'string' &&
    (name === '@index' ||
      (scope.basic !== false && nonConditionCalls.has(name)) ||
      (!basicCallKind(name) &&
        (hint === 'string' || hint === 'number' || hint === 'array')) ||
      ((name === 'omochiMergeObjects' || scope.basic === false) &&
        !validOperand(name, args, scope)))
  );
}

function validCommon(node: Record<string, unknown>, catalog?: string) {
  if (
    typeof node.id !== 'string' ||
    !identifier.test(node.id) ||
    !Object.hasOwn(node, 'component') ||
    typeof node.component !== 'string' ||
    node.component === 'Surface' ||
    !identifier.test(node.component)
  )
    return false;
  const access = node['@accessibility'];
  const checks = node['@checks'];
  return (
    (!('@metadata' in node) || validMetadata(node['@metadata'])) &&
    (!('@accessibility' in node) ||
      (record(access) &&
        Object.entries(access).every(([k, v]) => {
          if (k === 'live')
            return v === 'off' || v === 'polite' || v === 'assertive';
          if (k === 'hidden')
            return catalog === basicCatalog
              ? booleanValue(v)
              : typeof v === 'boolean' || expression(v);
          return (
            (k === 'label' || k === 'description') &&
            (catalog === basicCatalog
              ? stringValue(v)
              : typeof v === 'string' || expression(v))
          );
        }))) &&
    (!('@checks' in node) ||
      (Array.isArray(checks) &&
        everyItem(
          checks,
          (check) =>
            record(check) &&
            expression(check.condition) &&
            record(check.condition) &&
            !isNonConditionCall(
              check.condition['@call'],
              check.condition.args,
              { basic: catalog === basicCatalog, atRoot: node.id === 'root' },
            ) &&
            (!('message' in check) || typeof check.message === 'string') &&
            Object.keys(check).every(
              (k) => k === 'condition' || k === 'message',
            ),
        )))
  );
}
// Only the Basic catalog has a fixed set of component properties.
const basicCommon = new Set([
  'id',
  'component',
  '@catalogId',
  '@metadata',
  '@accessibility',
  'weight',
]);
const basicFields = new Map<string, { required: string[]; optional: string[] }>(
  Object.entries({
    Text: { required: ['text'], optional: ['variant'] },
    Image: { required: ['url'], optional: ['description', 'fit', 'variant'] },
    Icon: { required: ['name'], optional: [] },
    Video: { required: ['url'], optional: ['posterUrl'] },
    AudioPlayer: { required: ['url'], optional: ['description'] },
    Row: { required: ['children'], optional: ['align', 'justify'] },
    Column: { required: ['children'], optional: ['align', 'justify'] },
    List: { required: ['children'], optional: ['align', 'direction'] },
    Card: { required: ['child'], optional: [] },
    Tabs: { required: ['tabs'], optional: [] },
    Modal: { required: ['trigger', 'content'], optional: [] },
    Divider: { required: [], optional: ['axis'] },
    Button: { required: ['child', 'action'], optional: ['variant', '@checks'] },
    TextField: {
      required: ['label', 'value'],
      optional: ['placeholder', 'variant', '@checks'],
    },
    CheckBox: { required: ['label', 'value'], optional: ['@checks'] },
    ChoicePicker: {
      required: ['options', 'value'],
      optional: ['label', 'variant', 'displayStyle', 'filterable', '@checks'],
    },
    Slider: {
      required: ['value', 'max'],
      optional: ['label', 'min', 'steps', '@checks'],
    },
    DateTimeInput: {
      required: ['value'],
      optional: ['label', 'enableDate', 'enableTime', 'min', 'max', '@checks'],
    },
  }),
);
export const basicCatalog =
  'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
// A binding or call may supply the value at render time. Only literals
// can be checked against the consuming Dynamic* type before publication.
// Paths and extension calls have no statically known Basic return type.
function basicExpression(
  v: unknown,
  expected:
    'string' | 'number' | 'numberOrString' | 'boolean' | 'array' | 'length',
) {
  if (!expression(v) || !record(v)) return false;
  const name = v['@call'];
  if (typeof name !== 'string') return true;
  // DynamicString and DynamicBoolean allow coercion of non-void results.
  if (name === 'openUrl') return false;
  if (
    expected === 'string' ||
    (expected === 'boolean' && name !== 'omochiMergeObjects')
  )
    return true;
  if (name === '@index')
    return expected === 'number' || expected === 'numberOrString';
  if (
    (expected === 'length' || expected === 'numberOrString') &&
    stringCalls.has(name)
  )
    return true;
  if (name === 'omochiNull') return false;
  if (
    stringCalls.has(name) ||
    booleanCalls.has(name) ||
    validationCalls.has(name)
  )
    return false;
  if (name === 'omochiMergeObjects')
    return expected === 'boolean' && canMerge(v.args, true);
  return true;
}

const stringValue = (v: unknown) =>
  typeof v === 'string' || basicExpression(v, 'string');
const numberValue = (v: unknown, name?: string, key = 'value') =>
  (typeof v === 'number' && Number.isFinite(v)) ||
  basicExpression(
    v,
    basicArgumentRole(name, key) === 'numberOrString'
      ? 'numberOrString'
      : 'number',
  );
const booleanValue = (v: unknown) =>
  typeof v === 'boolean' || basicExpression(v, 'boolean');

// Match the Basic Catalog's full URI format (ajv-formats), using ASCII syntax.
const uriLiteral = new RegExp(
  [
    '^',
    String.raw`(?:[a-z][a-z0-9+\-.]*:)(?:/?/(?:(?:[a-z0-9\-._~!$&'()*+,;=:]|%[0-9a-f]{2})*@)?(?:\[(?:(?:(?:(?:[0-9a-f]{1,4}:){6}|`,
    String.raw`::(?:[0-9a-f]{1,4}:){5}|(?:[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){4}|`,
    String.raw`(?:(?:[0-9a-f]{1,4}:){0,1}[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){3}|`,
    String.raw`(?:(?:[0-9a-f]{1,4}:){0,2}[0-9a-f]{1,4})?::(?:[0-9a-f]{1,4}:){2}|`,
    String.raw`(?:(?:[0-9a-f]{1,4}:){0,3}[0-9a-f]{1,4})?::[0-9a-f]{1,4}:|`,
    String.raw`(?:(?:[0-9a-f]{1,4}:){0,4}[0-9a-f]{1,4})?::)(?:[0-9a-f]{1,4}:[0-9a-f]{1,4}|(?:(?:25[0-5]|2[0-4][0-9]|`,
    String.raw`[01]?[0-9][0-9]?)\.){3}(?:25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?))|`,
    String.raw`(?:(?:[0-9a-f]{1,4}:){0,5}[0-9a-f]{1,4})?::[0-9a-f]{1,4}|(?:(?:[0-9a-f]{1,4}:){0,6}[0-9a-f]{1,4})?::)|`,
    String.raw`[Vv][0-9a-f]+\.[a-z0-9\-._~!$&'()*+,;=:]+)\]|(?:(?:25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?)\.){3}(?:25[0-5]|`,
    String.raw`2[0-4][0-9]|[01]?[0-9][0-9]?)|(?:[a-z0-9\-._~!$&'()*+,;=]|`,
    String.raw`%[0-9a-f]{2})*)(?::[0-9]*)?(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*|/(?:(?:[a-z0-9\-._~!$&'()*+,;=:@]|`,
    String.raw`%[0-9a-f]{2})+(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)?|(?:[a-z0-9\-._~!$&'()*+,;=:@]|`,
    String.raw`%[0-9a-f]{2})+(?:/(?:[a-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-f]{2})*)*)(?:\?(?:[a-z0-9\-._~!$&'()*+,;=:@/?]|`,
    String.raw`%[0-9a-f]{2})*)?(?:#(?:[a-z0-9\-._~!$&'()*+,;=:@/?]|%[0-9a-f]{2})*)?`,
    String.raw`(?![\s\S])`,
  ].join(''),
  'i',
);

function validBasicArguments(name: string, args: Record<string, unknown>) {
  const v = args.value;
  const only = (...keys: string[]) =>
    Object.keys(args).every((key) => keys.includes(key));
  switch (name) {
    case '@index':
      return !('offset' in args) || numberValue(args.offset, name, 'offset');
    case 'required':
      return only('value') && Object.hasOwn(args, 'value');
    case 'regex':
      return (
        only('value', 'pattern') &&
        stringValue(v) &&
        validCheckPattern(args.pattern)
      );
    case 'length':
      return (
        only('value', 'min', 'max') &&
        ('min' in args || 'max' in args) &&
        (typeof v === 'string' ||
          Array.isArray(v) ||
          basicExpression(v, 'length')) &&
        ['min', 'max'].every(
          (k) =>
            !(k in args) ||
            (typeof args[k] === 'number' &&
              Number.isInteger(args[k]) &&
              args[k] >= 0),
        )
      );
    case 'numeric':
      return (
        only('value', 'min', 'max') &&
        ('min' in args || 'max' in args) &&
        numberValue(v, name) &&
        ['min', 'max'].every((k) => !(k in args) || Number.isFinite(args[k]))
      );
    case 'email':
    case 'formatString':
      return only('value') && stringValue(v);
    case 'formatNumber':
    case 'formatCurrency':
      return (
        only('value', 'currency', 'decimals', 'grouping') &&
        numberValue(v, name) &&
        (name === 'formatCurrency'
          ? stringValue(args.currency)
          : !('currency' in args)) &&
        (!('decimals' in args) ||
          numberValue(args.decimals, name, 'decimals')) &&
        (!('grouping' in args) || booleanValue(args.grouping))
      );
    case 'formatDate':
      return only('value', 'format') && v != null && stringValue(args.format);
    case 'pluralize':
      return (
        only('value', 'zero', 'one', 'two', 'few', 'many', 'other') &&
        numberValue(v, name) &&
        stringValue(args.other) &&
        ['zero', 'one', 'two', 'few', 'many'].every(
          (k) => !(k in args) || stringValue(args[k]),
        )
      );
    case 'openUrl':
      return (
        only('url') &&
        (typeof args.url === 'string'
          ? uriLiteral.test(args.url)
          : basicExpression(args.url, 'string') &&
            (!record(args.url) ||
              typeof args.url['@call'] !== 'string' ||
              stringCalls.has(args.url['@call']) ||
              !basicCallKind(args.url['@call'])))
      );
    case 'omochiMergeObjects':
      return only('objects') && canMerge(args, false);
    case 'and':
    case 'or':
      return (
        only('values') &&
        Array.isArray(args.values) &&
        args.values.length >= 2 &&
        everyItem(args.values, booleanValue)
      );
    case 'not':
      return only('value') && booleanValue(v);
    default:
      return true;
  }
}

const basicIcons = new Set(
  `
accountCircle add arrowBack arrowForward attachFile calendarToday call camera
check close delete download edit event error fastForward favorite favoriteOff
folder help home info locationOn lock lockOpen mail menu moreVert moreHoriz
notificationsOff notifications pause payment person phone photo play print
refresh rewind search send settings share shoppingCart skipNext skipPrevious
star starHalf starOff stop upload visibility visibilityOff volumeDown volumeMute
volumeOff volumeUp warning
`
    .trim()
    .split(/\s+/),
);

function childId(value: unknown) {
  return typeof value === 'string' && identifier.test(value);
}
// A hole in a typed array becomes an invalid null after JSON serialization.
function everyItem<T>(values: T[], valid: (v: T) => boolean) {
  for (let i = 0; i < values.length; i++)
    if (!Object.hasOwn(values, i) || !valid(values[i]!)) return false;
  return true;
}

function validChildren(value: unknown) {
  if (Array.isArray(value)) return everyItem(value, childId);
  return (
    record(value) &&
    Object.keys(value).length === 2 &&
    childId(value.componentId) &&
    typeof value.path === 'string'
  );
}

// Basic applies date, time or date-time formats to literal bounds only.
function validClockBound(value: unknown): boolean {
  if (typeof value !== 'string') return basicExpression(value, 'string');
  return isCalendarDate(value) || isClockTime(value) || isDateTime(value);
}

function validBasicProperties(kind: string, node: Record<string, unknown>) {
  if ('weight' in node && !Number.isFinite(node.weight)) return false;
  const optional = (key: string, ...choices: string[]) => {
    const value = node[key];
    return (
      !(key in node) || (typeof value === 'string' && choices.includes(value))
    );
  };
  for (const key of [
    'text',
    'label',
    'placeholder',
    'url',
    'posterUrl',
    'description',
  ]) {
    if (key in node && !stringValue(node[key])) return false;
  }
  const v = node.value;
  switch (kind) {
    case 'Text':
      return optional('variant', 'caption', 'body');
    case 'Image':
      return (
        optional('fit', 'contain', 'cover', 'fill', 'none', 'scaleDown') &&
        optional(
          'variant',
          'icon',
          'avatar',
          'smallFeature',
          'mediumFeature',
          'largeFeature',
          'header',
        )
      );
    case 'Row':
    case 'Column':
    case 'List':
      return (
        validChildren(node.children) &&
        optional('align', 'start', 'center', 'end', 'stretch') &&
        (kind === 'List'
          ? optional('direction', 'horizontal', 'vertical')
          : optional(
              'justify',
              'start',
              'center',
              'end',
              'stretch',
              'spaceAround',
              'spaceBetween',
              'spaceEvenly',
            ))
      );
    case 'Card':
      return childId(node.child);
    case 'Button':
      return (
        childId(node.child) &&
        optional('variant', 'default', 'primary', 'borderless')
      );
    case 'Modal':
      return childId(node.trigger) && childId(node.content);
    case 'Divider':
      return optional('axis', 'horizontal', 'vertical');
    case 'TextField':
      return (
        stringValue(v) &&
        optional('variant', 'longText', 'number', 'shortText', 'obscured')
      );
    case 'DateTimeInput':
      return (
        stringValue(v) &&
        ['enableDate', 'enableTime'].every(
          (k) => !(k in node) || typeof node[k] === 'boolean',
        ) &&
        ['min', 'max'].every((k) => !(k in node) || validClockBound(node[k]))
      );
    case 'CheckBox':
      return booleanValue(v);
    case 'Slider':
      return (
        numberValue(v) &&
        Number.isFinite(node.max) &&
        (!('steps' in node) ||
          (typeof node.steps === 'number' &&
            Number.isSafeInteger(node.steps) &&
            node.steps >= 1)) &&
        (!('min' in node) || Number.isFinite(node.min))
      );
    case 'Tabs':
      return (
        Array.isArray(node.tabs) &&
        node.tabs.length > 0 &&
        everyItem(
          node.tabs,
          (tab) =>
            record(tab) &&
            Object.keys(tab).length === 2 &&
            stringValue(tab.title) &&
            childId(tab.child),
        )
      );
    case 'ChoicePicker':
      return (
        (basicExpression(v, 'array') ||
          (Array.isArray(v) && everyItem(v, (x) => typeof x === 'string'))) &&
        optional('variant', 'multipleSelection', 'mutuallyExclusive') &&
        optional('displayStyle', 'checkbox', 'chips') &&
        (!('filterable' in node) || typeof node.filterable === 'boolean') &&
        Array.isArray(node.options) &&
        everyItem(
          node.options,
          (o) =>
            record(o) &&
            Object.keys(o).length === 2 &&
            stringValue(o.label) &&
            typeof o.value === 'string',
        )
      );
    case 'Icon':
      return (
        (typeof node.name === 'string' && basicIcons.has(node.name)) ||
        (record(node.name) &&
          ((Object.keys(node.name).length === 1 &&
            stringValue(node.name.svgPath)) ||
            ('@path' in node.name && expression(node.name))))
      );
    default:
      return true;
  }
}
function componentExpressions(
  node: Record<string, unknown>,
  basic: boolean,
  visit: (value: unknown, action?: boolean) => void,
) {
  visit(node['@accessibility']);
  visit(node['@checks']);
  if (!basic) return;
  if (record(node.action)) {
    visit(node.action.functionCall, true);
    const event = node.action.event;
    if (record(event)) {
      visit(event.userMessage);
      if (record(event.context))
        Object.values(event.context).forEach((item) => visit(item));
    }
  }
  for (const key of [
    'text',
    'url',
    'description',
    'name',
    'posterUrl',
    'tabs',
    'label',
    'value',
    'placeholder',
    'options',
    'min',
    'max',
  ])
    visit(node[key]);
}

function expressionChildren(value: Record<string, unknown>): unknown[] {
  // Argument names, like context keys, are literal.
  return Object.values(
    '@call' in value && record(value.args) ? value.args : value,
  );
}

export function validateCatalog(
  node: Record<string, unknown>,
  catalog: string,
) {
  if (!validCommon(node, catalog)) throw new Error('invalid component');
  if ('@catalogId' in node && node['@catalogId'] !== catalog)
    throw new Error('component catalog mismatch');
  function calls(v: unknown, action = false): void {
    if (Array.isArray(v)) v.forEach((item) => calls(item));
    else if (record(v)) {
      if (
        '@path' in v || '@call' in v
          ? !expression(v)
          : Object.keys(v).some((key) => /^@(?!@)/.test(key))
      )
        throw new Error('invalid expression');
      if (typeof v['@path'] === 'string') checkBindingPath(v['@path']);
      if ('@call' in v && 'catalogId' in v && v.catalogId !== catalog)
        throw new Error('function catalog mismatch');
      if (catalog === basicCatalog && typeof v['@call'] === 'string') {
        if (!action && v['@call'] === 'openUrl')
          throw new Error('void call outside Action.functionCall');
        if (!validBasicArguments(v['@call'], record(v.args) ? v.args : {}))
          throw new Error('invalid Basic function argument');
      }
      expressionChildren(v).forEach((item) => calls(item));
    }
  }
  // Custom catalog payloads are opaque here. Their producer validates typed sites.
  if (catalog !== basicCatalog) {
    componentExpressions(node, false, calls);
    return;
  }
  const kind = String(node.component);
  const allowed = basicFields.get(kind);
  if (
    !allowed ||
    allowed.required.some((key) => node[key] == null) ||
    Object.keys(node).some(
      (key) =>
        !basicCommon.has(key) &&
        !allowed.required.includes(key) &&
        !allowed.optional.includes(key),
    ) ||
    !validBasicProperties(kind, node) ||
    (kind === 'Button' && !validAction(node.action))
  )
    throw new Error('invalid Basic component');
  componentExpressions(node, true, calls);
}
export function basicChildren(
  node: Record<string, unknown>,
  visit: (id: string, templatePath?: string) => void,
) {
  for (const child of [node.child, node.trigger, node.content])
    if (typeof child === 'string') visit(child);
  if (Array.isArray(node.children)) {
    for (const child of node.children) visit(child);
  } else if (
    record(node.children) &&
    typeof node.children.componentId === 'string' &&
    typeof node.children.path === 'string'
  )
    visit(node.children.componentId, node.children.path);
  if (Array.isArray(node.tabs)) for (const tab of node.tabs) visit(tab.child);
}

function validBindingSegment(part: string): boolean {
  return !PROHIBITED_KEYS.has(part) && fitsV1PathSegment(part);
}
function checkBindingPath(path: string): string[] {
  const parts = v1PointerParts(path, 'binding');
  if (parts.some((part) => PROHIBITED_KEYS.has(part)))
    throw new Error('invalid data binding path');
  return parts;
}

function readTemplateModel(data: unknown, parts: readonly string[]): unknown {
  let value = data;
  for (const part of parts) {
    value = Array.isArray(value)
      ? isArrayIndex(part) && Object.hasOwn(value, part)
        ? value[Number(part)]
        : undefined
      : record(value) && Object.hasOwn(value, part)
        ? value[part]
        : undefined;
  }
  return value;
}

function relativeBindingDepth(node: Record<string, unknown>): number {
  let depth = 0;
  function visit(value: unknown) {
    if (Array.isArray(value)) value.forEach(visit);
    else if (record(value)) {
      const path = value['@path'];
      if (typeof path === 'string' && path !== '.' && !path.startsWith('/'))
        depth = Math.max(depth, checkBindingPath(path).length);
      expressionChildren(value).forEach(visit);
    }
  }
  componentExpressions(node, true, visit);
  return depth;
}

// Wire-length limits apply to declarations. Validate composed paths by the
// number and size of their decoded segments, including actual template keys.
export function validateTemplatePaths(
  nodes: ReadonlyMap<string, Record<string, unknown>>,
  data: unknown,
) {
  const limit = 10_000;
  const pending: [string, readonly string[]][] = [];
  let count = 0;
  const add = (id: string, base: readonly string[]) => {
    // Every expanded occurrence counts, including missing definitions.
    if (++count > limit)
      throw new Error('Basic template expansion limit exceeded');
    pending.push([id, base]);
  };
  add('root', []);
  const depths = new Map<string, number>();
  while (pending.length) {
    const [id, base] = pending.pop()!;
    const node = nodes.get(id);
    if (!node) continue;
    if (base.length) {
      const depth = depths.get(id) ?? relativeBindingDepth(node);
      depths.set(id, depth);
      if (base.length + depth > 127)
        throw new Error('invalid resolved binding path');
    }
    basicChildren(node, (child, path) => {
      if (path === undefined) {
        add(child, base);
        return;
      }
      const parts = path === '.' ? [] : checkBindingPath(path);
      const resolved = path.startsWith('/') ? parts : [...base, ...parts];
      if (resolved.length > MAX_V1_PATH_SEGMENTS)
        throw new Error('invalid resolved template path');
      const rows = readTemplateModel(data, resolved);
      const keys = Array.isArray(rows)
        ? rows.keys()
        : record(rows)
          ? Object.keys(rows)
          : [];
      for (const key of keys) {
        const segment = String(key);
        if (!segment) continue;
        if (
          resolved.length >= MAX_V1_PATH_SEGMENTS ||
          !validBindingSegment(segment)
        )
          throw new Error('invalid resolved template path');
        add(child, [...resolved, segment]);
      }
    });
  }
}

/** Replay candidate data prefixes without traversing templates for scalar-only edits. */
export function validateTemplateDataUpdates(
  nodes: ReadonlyMap<string, Record<string, unknown>>,
  data: unknown,
  updates: readonly { path: string; value: unknown }[],
): unknown {
  const scalar = (value: unknown) =>
    typeof value === 'string' ||
    typeof value === 'number' ||
    typeof value === 'boolean';
  const hasTemplate = [...nodes.values()].some((node) => record(node.children));
  for (const { path, value } of updates) {
    if (scalar(value) && scalar(readTemplateModel(data, v1PointerParts(path))))
      continue;
    data = updateAtPointer(data, path, value !== null, value, true);
    if (hasTemplate) validateTemplatePaths(nodes, data);
  }
  return data;
}

export function templateUpdatesCommute(
  data: unknown,
  left: string,
  right: string,
) {
  if (left === '/' || right === '/') return false;
  const a = v1PointerParts(left);
  const b = v1PointerParts(right);
  const at = a.findIndex((part, i) => i < b.length && part !== b[i]);
  return at >= 0 && record(readTemplateModel(data, a.slice(0, at)));
}

export function orderTemplateComponents<T extends Record<string, unknown>>(
  nodes: ReadonlyMap<string, T>,
  data: unknown,
  updates: T[],
): T[] {
  function edges(node: T) {
    const result: [string, string | undefined][] = [];
    basicChildren(node, (id, path) => result.push([id, path]));
    return result;
  }
  function sameTraversal(before: T, after: T) {
    const left = edges(before);
    const right = edges(after);
    return (
      left.length === right.length &&
      left.every(
        ([id, path], i) => id === right[i]![0] && path === right[i]![1],
      ) &&
      relativeBindingDepth(before) === relativeBindingDepth(after)
    );
  }
  const candidate = new Map(nodes);
  const put = (node: T) => candidate.set(node.id as string, node);
  try {
    // New definitions only grow the traversal. Check that staged prefix
    // before any change that could shrink it, then check the change itself.
    let pending = false;
    for (const node of updates) {
      const previous = candidate.get(node.id as string);
      if (previous && !sameTraversal(previous, node)) {
        if (pending) validateTemplatePaths(candidate, data);
        put(node);
        validateTemplatePaths(candidate, data);
        pending = false;
      } else {
        put(node);
        pending ||= previous === undefined;
      }
    }
    if (pending) validateTemplatePaths(candidate, data);
    return updates;
  } catch (cause) {
    candidate.clear();
    for (const [id, node] of nodes) candidate.set(id, node);
    // Prefer parent-first order when flattening order fails. A valid next
    // definition can still leave no safe continuation, so undo that choice
    // and try the next independent definition within a bounded search.
    const remaining: T[] = [];
    const deferred: T[] = [];
    for (const node of updates) {
      const previous = nodes.get(node.id as string);
      // Once edges are fixed, increasing depth can only tighten validation.
      // Apply these definitions last and validate their strictest prefix once.
      const defer = previous
        ? sameTraversal(previous, node) ||
          (edges(previous).length === 0 &&
            edges(node).length === 0 &&
            relativeBindingDepth(previous) <= relativeBindingDepth(node))
        : edges(node).length === 0;
      (defer ? deferred : remaining).push(node);
    }
    remaining.reverse();
    const accepted: { node: T; previous?: T; position: number }[] = [];
    const restore = (node: T, previous?: T) => {
      if (previous) put(previous);
      else candidate.delete(node.id as string);
    };
    let position = 0;
    // Remaining definitions keep their original order. Memoize exhausted
    // subsets, bounding each key independently of the incoming batch size.
    const indices = new Map(remaining.map((node, index) => [node, index]));
    const failed = new Set<string>();
    let probes = remaining.length + 10_000;
    while (remaining.length) {
      const key =
        remaining.length <= 64 &&
        (position === 0 || position === remaining.length)
          ? remaining.map((node) => indices.get(node)).join(',')
          : undefined;
      if (position === remaining.length || (key && failed.has(key))) {
        if (key) failed.add(key);
        const last = accepted.pop();
        if (!last) throw cause;
        restore(last.node, last.previous);
        remaining.splice(last.position, 0, last.node);
        position = last.position + 1;
        continue;
      }
      if (--probes < 0)
        throw new Error('component ordering search limit exceeded');
      const node = remaining[position]!;
      const previous = candidate.get(node.id as string);
      put(node);
      try {
        validateTemplatePaths(candidate, data);
      } catch {
        restore(node, previous);
        position++;
        continue;
      }
      accepted.push({ node, previous, position });
      remaining.splice(position, 1);
      position = 0;
    }
    for (const node of deferred) put(node);
    validateTemplatePaths(candidate, data);
    return [...accepted.map(({ node }) => node), ...deferred];
  }
}

// Revisit boolean consumers after the enclosing template paths are known.
function validateScopedCalls(
  node: Record<string, unknown>,
  scope: CheckScope,
  hintedChecks?: readonly unknown[],
) {
  if (
    [
      'TextField',
      'CheckBox',
      'ChoicePicker',
      'Slider',
      'DateTimeInput',
    ].includes(String(node.component)) &&
    record(node.value) &&
    typeof node.value['@path'] === 'string' &&
    mergePath(node.value['@path'], scope.atRoot ?? false) === ''
  )
    throw new Error('input cannot replace the model root');
  if (record(node.children) && typeof node.children.path === 'string')
    checkBindingPath(node.children.path);
  const event =
    record(node.action) && record(node.action.event)
      ? node.action.event
      : undefined;
  const context = event?.context;
  const functionCall = record(node.action)
    ? node.action.functionCall
    : undefined;
  if (
    record(functionCall) &&
    !canMerge({ objects: [{ functionCall }] }, false, scope)
  )
    throw new Error('invalid action function arguments');
  function operand(value: unknown) {
    if (!record(value) || typeof value['@call'] !== 'string') return;
    if (!validOperand(value['@call'], value.args, scope))
      throw new Error('invalid check condition');
  }
  function visit(value: unknown, withinCall: boolean) {
    if (!value || typeof value !== 'object') return;
    if (record(value) && value !== context) {
      const path = value['@path'];
      if (typeof path === 'string') checkBindingPath(path);
      const name = value['@call'];
      if (scope.atRoot && name === '@index')
        throw new Error('@index outside a template');
      if (typeof name === 'string' && !withinCall) {
        if (!canMerge({ objects: [{ expression: value }] }, false, scope))
          throw new Error('invalid function arguments');
        withinCall = true;
      }
      if (booleanArgument(name)) operand(value);
      if (name === 'omochiMergeObjects' && !canMerge(value.args, false, scope))
        throw new Error('invalid merge input');
    }
    for (const item of Object.values(value)) visit(item, withinCall);
  }
  // Context keys are literal data. A missing message binding is optional,
  // but a message call must succeed on the same click as the context.
  if (event) {
    const values = record(context) ? Object.values(context) : [];
    const message = event.userMessage;
    if (record(message) && typeof message['@call'] === 'string')
      values.push(message);
    if (!canMerge({ objects: [{ values }] }, false, scope))
      throw new Error('invalid merge input');
  }
  hintedChecks?.forEach(operand);
  if (node.component === 'CheckBox') operand(node.value);
  if (record(node['@accessibility'])) operand(node['@accessibility'].hidden);
  if (Array.isArray(node['@checks']))
    for (const check of node['@checks']) operand(check.condition);
  for (const [k, v] of Object.entries(node))
    if (k !== '@metadata') visit(v, k === 'action');
}

// Inspect only child sites in validated Basic nodes. An unreferenced
// definition may later become reachable, so visit every connected component.
export function validateBasicTree(
  nodes: ReadonlyMap<string, Record<string, unknown>>,
  hintedChecks?: (id: string) => readonly unknown[] | undefined,
) {
  const done = new Set<string>();
  const active = new Set<string>();
  const pending: [string, boolean][] = [];
  for (const root of nodes.keys()) {
    pending.push([root, false]);
    while (pending.length) {
      const [id, leaving] = pending.pop()!;
      if (leaving) {
        active.delete(id);
        done.add(id);
        continue;
      }
      const node = nodes.get(id);
      if (!node || done.has(id)) continue;
      if (active.has(id)) throw new Error('cyclic Basic child reference');
      active.add(id);
      pending.push([id, true]);
      basicChildren(node, (child) => pending.push([child, false]));
    }
  }

  // Process parents before shared children, retaining every enclosing
  // collection that has a statically determined absolute path.
  const ordinary = new Set(['root']);
  const owners = new Map([['root', new Set<string>()]]);
  const parents = new Map<string, [string, string | undefined][]>();
  for (const id of [...done].reverse()) {
    const collections = owners.get(id);
    const node = nodes.get(id)!;
    if (!collections) {
      // Unmounted definitions still have constraints independent of row scope.
      validateScopedCalls(node, {}, hintedChecks?.(id));
      continue;
    }
    owners.delete(id);
    const atRoot = ordinary.has(id);
    // Follow real mount chains and cache equivalent relevant paths.
    const someMount: NonNullable<CheckScope['someMount']> = (
      relevant,
      matches,
    ) => {
      const pending: [string, string[]][] = [[id, []]];
      const seen = new Map<string, Set<string>>();
      const evaluated = new Set<string>();
      while (pending.length) {
        const [child, paths] = pending.pop()!;
        const key = JSON.stringify(paths);
        const states = seen.get(child) ?? new Set<string>();
        if (states.has(key)) continue;
        states.add(key);
        seen.set(child, states);
        if (paths.length && !evaluated.has(key)) {
          if (matches(new Set(paths))) return true;
          evaluated.add(key);
        }
        for (const [parent, path] of parents.get(child) ?? []) {
          const next =
            path !== undefined && relevant.has(path) && !paths.includes(path)
              ? [...paths, path].sort()
              : paths;
          pending.push([parent, next]);
        }
      }
      return false;
    };
    const hints = hintedChecks?.(id);
    if (atRoot) validateScopedCalls(node, { atRoot: true }, hints);
    if (!atRoot || collections.size)
      validateScopedCalls(node, { collections, someMount }, hints);
    basicChildren(node, (child, path) => {
      const paths = owners.get(child) ?? new Set<string>();
      for (const parent of collections) paths.add(parent);
      if (path === undefined && atRoot) ordinary.add(child);
      const collection =
        path !== undefined && (atRoot || path.startsWith('/'))
          ? mergePath(path, true)
          : undefined;
      if (collection !== undefined) paths.add(collection);
      const edges = parents.get(child) ?? [];
      // A relative collection is absolute only on an ordinary root mount.
      if (
        collection !== undefined &&
        path !== undefined &&
        !path.startsWith('/')
      ) {
        edges.push(['root', collection]);
        if (collections.size) edges.push([id, undefined]);
      } else edges.push([id, collection]);
      parents.set(child, edges);
      owners.set(child, paths);
    });
  }
}

const fields = new Map([
  [
    'createSurface',
    [
      'surfaceId',
      'catalogId',
      'sendDataModel',
      'metadata',
      'components',
      'dataModel',
    ],
  ],
  ['updateComponents', ['surfaceId', 'components']],
  ['updateDataModel', ['surfaceId', 'path', 'value']],
  ['deleteSurface', ['surfaceId']],
]);

export function parseSurfaceMessage(value: unknown): ParsedSurfaceMessage {
  if (!record(value) || value.version !== '1.0') {
    const parsed = A2uiMessageSchema.safeParse(value);
    if (!parsed.success || parsed.data.version !== 'v0.9')
      throw new Error(
        parsed.success
          ? 'unsupported version'
          : (parsed.error.issues[0]?.message ?? 'invalid A2UI v0.9 message'),
      );
    return value as ParsedSurfaceMessage;
  }
  const keys = Object.keys(value).filter((key) => key !== 'version');
  const kind = keys[0]!;
  const allowed = fields.get(kind);
  const payload = value[kind];
  if (
    keys.length !== 1 ||
    !allowed ||
    !record(payload) ||
    typeof payload.surfaceId !== 'string' ||
    Object.keys(payload).some((key) => !allowed.includes(key))
  )
    throw new Error('invalid 1.0 surface message');
  if (
    kind === 'createSurface' &&
    (typeof payload.catalogId !== 'string' ||
      ('metadata' in payload && !validMetadata(payload.metadata)) ||
      ('sendDataModel' in payload &&
        typeof payload.sendDataModel !== 'boolean') ||
      ('dataModel' in payload && !record(payload.dataModel)))
  )
    throw new Error('invalid createSurface');
  if (kind === 'createSurface') {
    if ('metadata' in payload) validateReplayDepth(payload.metadata);
    if ('dataModel' in payload) validateReplayDepth(payload.dataModel);
  }
  if (kind === 'updateComponents' || 'components' in payload) {
    if (!Array.isArray(payload.components) || !payload.components.length)
      throw new Error('expected components');
    const ids = new Set<string>();
    for (const node of payload.components) {
      // Account for the service frame, message, body and components array.
      validateReplayDepth(node, REPLAY_BODY_DEPTH + 1);
      if (
        !record(node) ||
        typeof node.id !== 'string' ||
        ids.has(node.id) ||
        !validCommon(node)
      )
        throw new Error('invalid component');
      ids.add(node.id);
      if (kind === 'createSurface')
        validateCatalog(node, payload.catalogId as string);
    }
  }
  if (
    kind === 'updateDataModel' &&
    (!Object.hasOwn(payload, 'value') ||
      payload.value === undefined ||
      ('path' in payload && typeof payload.path !== 'string'))
  )
    throw new Error('invalid updateDataModel');
  return value as ParsedSurfaceMessage;
}

interface SurfaceSnapshot {
  create: CreateSurfaceMessage | { version: '1.0'; createSurface: Create };
  components: Map<string, Record<string, unknown>>;
  data: unknown;
  hasData: boolean;
}

// Duplicate shared references just as encoding and decoding the wire JSON does.
function modelCopy(value: unknown, depth = REPLAY_BODY_DEPTH): unknown {
  if (!replayContainer(value, depth)) return value;
  if (Array.isArray(value)) {
    // Array.map also visits inherited indices. Keep holes out of the model.
    const copy: unknown[] = [];
    copy.length = value.length;
    for (let i = 0; i < value.length; i++) {
      if (Object.hasOwn(value, i)) copy[i] = modelCopy(value[i], depth + 1);
    }
    return copy;
  }
  return Object.fromEntries(
    Object.entries(value).map(([k, v]) => [k, modelCopy(v, depth + 1)]),
  );
}

function clone<T>(value: T): T {
  return structuredClone(value);
}

/** Materializes one shared A2UI stream so a new renderer can join without replaying its history. */
export class A2uiSnapshot {
  private readonly surfaces = new Map<string, SurfaceSnapshot>();

  hasComponent(surfaceId: string, id: string) {
    return this.surfaces.get(surfaceId)?.components.has(id) ?? false;
  }

  catalog(surfaceId: string) {
    return this.surfaces.get(surfaceId)?.create.createSurface.catalogId;
  }

  version(surfaceId: string) {
    return this.surfaces.get(surfaceId)?.create.version;
  }

  apply(value: unknown): Message {
    const message = parseSurfaceMessage(value);
    assertMessageSurfaceId(message);
    const modern = message.version === '1.0';
    const body =
      'createSurface' in message
        ? message.createSurface
        : 'updateComponents' in message
          ? message.updateComponents
          : 'updateDataModel' in message
            ? message.updateDataModel
            : message.deleteSurface;
    const version = this.version(body.surfaceId);
    if (version && version !== message.version)
      throw new Error('A2UI version mismatch');
    if ('createSurface' in message) {
      const surfaceId = message.createSurface.surfaceId;
      if (this.surfaces.has(surfaceId))
        throw new Error(`surface already exists: ${JSON.stringify(surfaceId)}`);
      const data =
        message.version === '1.0' && 'dataModel' in message.createSurface
          ? modelCopy(message.createSurface.dataModel)
          : undefined;
      const create = clone(message);
      const initial =
        create.version === '1.0' ? create.createSurface : undefined;
      const components = new Map(
        initial?.components?.map((node) => [node.id, node]),
      );
      if (initial) {
        if (initial.catalogId === basicCatalog) {
          validateBasicTree(components);
          validateTemplatePaths(components, data);
        }
        delete initial.components;
        delete initial.dataModel;
      }
      this.surfaces.set(surfaceId, {
        create,
        components,
        data,
        hasData: data !== undefined,
      });
    } else if ('updateComponents' in message) {
      const { surfaceId, components } = message.updateComponents;
      const surface = this.surface(surfaceId);
      // Prepare the whole batch before changing the replay retained for new clients.
      const updates = components.map((component) => {
        if (typeof component.id !== 'string')
          throw new Error('component must contain a string id');
        if (modern)
          validateCatalog(component, surface.create.createSurface.catalogId);
        return [component.id, clone(component)] as const;
      });
      if (modern && surface.create.createSurface.catalogId === basicCatalog) {
        const candidate = new Map(surface.components);
        for (const [id, component] of updates) candidate.set(id, component);
        validateBasicTree(candidate);
        validateTemplatePaths(candidate, surface.data);
        surface.components = candidate;
        return message;
      }
      for (const [id, component] of updates)
        surface.components.set(
          id,
          withComponentType(component, surface.components.get(id)),
        );
    } else if ('updateDataModel' in message) {
      const update = message.updateDataModel;
      const surface = this.surface(update.surfaceId);
      const candidate = updateAtPointer(
        surface.data,
        update.path ?? '/',
        modern ? update.value !== null : 'value' in update,
        modern ? modelCopy(update.value) : update.value,
        modern,
      );
      if (modern) {
        validateReplayDepth(candidate);
        if (surface.create.createSurface.catalogId === basicCatalog)
          validateTemplatePaths(surface.components, candidate);
      }
      surface.data = candidate;
      surface.hasData = true;
    } else {
      this.surfaces.delete(message.deleteSurface.surfaceId);
    }

    return message;
  }

  messages(): Message[] {
    const messages: Message[] = [];
    for (const [surfaceId, surface] of this.surfaces) {
      messages.push(clone(surface.create));
      if (surface.components.size) {
        messages.push({
          version: surface.create.version,
          updateComponents: {
            surfaceId,
            components: [...surface.components.values()].map(clone),
          },
        } as Message);
      }
      if (surface.hasData) {
        const update: { surfaceId: string; path: string; value?: unknown } = {
          surfaceId,
          path: '/',
        };
        if (surface.data !== undefined) update.value = clone(surface.data);
        messages.push({
          version: surface.create.version,
          updateDataModel: update,
        } as Message);
      }
    }
    return messages;
  }

  private surface(surfaceId: string): SurfaceSnapshot {
    const surface = this.surfaces.get(surfaceId);
    if (!surface)
      throw new Error(`unknown surface: ${JSON.stringify(surfaceId)}`);
    return surface;
  }
}
