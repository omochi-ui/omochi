import {
  ambiguousRows,
  canonicalRow,
  replacedRowValue,
  isArrayIndex,
  isAmbiguousRowGroup,
  planDataPatch,
  updateOwnedV1Model,
  validateReplayDepth,
  validateTemplateDataUpdates,
  orderTemplateComponents,
  templateUpdatesCommute,
  basicChildren,
  mergePath,
} from '@omochi-ui/core/browser';
import { MERGE_OBJECTS_CAPABILITY } from './expression.js';
import {
  assertDeclarationSurfaceId,
  CapabilityError,
  DeclarationError,
} from './errors.js';
import {
  AMBIGUOUS_ROWS,
  arrayItem,
  orderRows,
  possibleCollisionRows,
  rowId,
} from './row-order.js';
import { BASIC_V1, type IndexScope } from './v1.js';
import { BASIC_CATALOG, type WireSites } from './catalog.js';
import { flatten, SurfaceWire } from './wire.js';
import type {
  A2UIMessage,
  WireVersion,
  Declaration,
  JsonObject,
  JsonValue,
} from './types.js';

const HISTORY_LIMIT = 100_000;

// Keep possible writes, never the user's values. A sparse write to index n
// mounts rows [length, n) with the same relative template fields.
type Owner = {
  template: string;
  base: string;
  row: string;
  relative: boolean;
  relativeField?: boolean;
};
type Template = {
  target: string;
  owners: Owner[];
  template: string;
  base: string;
  relative: boolean;
};

type MapBinding = [template: string, base: string, collection: string];

// Map depths stay valid when an endpoint is projected to another sparse row.
type MapDepths = { target: number[]; owners: number[][] };
type Occurrence = { chain: Owner[]; maps: MapDepths };

function mapDepths(path: string, collections: Set<string>) {
  return prefixes(path).flatMap((key, depth) =>
    collections.has(key) ? [depth] : [],
  );
}

function sites(
  binding: string,
  { chain, maps }: Occurrence,
): [string, number[]][] {
  return [
    [binding, maps.target],
    ...chain.map<[string, number[]]>((o, i) => [o.row, maps.owners[i]!]),
  ];
}

function addOccurrence(occurrences: Map<string, Occurrence>, site: Occurrence) {
  occurrences.set(JSON.stringify(site), site);
}

interface InputHistory {
  // A map sibling can affect an edited row even if it has no editor of its own.
  mapBindings: MapBinding[][];
  overflow?: boolean;
  paths: Set<string>;
  rows: Set<string>;
  // Distinct screens can mount different owners at different endpoints.
  ranges: Map<string, Map<string, Set<number>>>;
  // Absolute bindings can outlive the template rows that supplied them.
  owners: Map<string, Map<string, Occurrence>>;
  // Direct keys, including "id", name independent inputs or template rows.
  collections: Set<string>;
}

function emptyInputs(): InputHistory {
  return {
    paths: new Set(),
    rows: new Set(),
    ranges: new Map(),
    owners: new Map(),
    mapBindings: [],
    collections: new Set(['/inputs', '/$local']),
  };
}

interface SurfaceSnapshot {
  catalogId: string;
  components: Map<string, JsonObject>;
  scopes: Map<string, IndexScope>;
  inputs: InputHistory;
  data: JsonObject;
  locals: Declaration['locals'];
  deliveredComponents: Map<string, JsonObject>;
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
    if (!Array.isArray(right) || left.length !== right.length) return false;
    for (let i = 0; i < left.length; i++)
      if (!equal(arrayItem(left, i), arrayItem(right, i))) return false;
    return true;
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

function decodeKey(segment: string) {
  return segment.replaceAll('~1', '/').replaceAll('~0', '~');
}

function lookup(data: JsonValue, path: string): JsonValue | undefined {
  let value: JsonValue | undefined = data;
  for (const segment of path.split('/').slice(1)) {
    const key = decodeKey(segment);
    if (Array.isArray(value) && /^(0|[1-9][0-9]*)$/.test(key))
      value =
        Number(key) < value.length ? arrayItem(value, Number(key)) : undefined;
    else if (object(value) && Object.hasOwn(value, key)) value = value[key];
    else return undefined;
  }
  return value;
}

function namedRowFill(
  before: JsonObject,
  after: JsonObject,
  row: string,
  named: boolean,
) {
  if (!named || !row || lookup(before, row) !== null) return false;
  const parent = row.slice(0, row.lastIndexOf('/'));
  return (
    object(lookup(before, parent)) &&
    object(lookup(after, parent)) &&
    object(lookup(after, row))
  );
}

function filledArrayRow(before: JsonObject, after: JsonObject, row: string) {
  return (
    lookup(before, row) === null &&
    lookup(after, row) != null &&
    Array.isArray(lookup(before, row.slice(0, row.lastIndexOf('/'))))
  );
}

function insideRow(binding: string, row: string) {
  return binding === row || binding.startsWith(row + '/');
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

function sameIdentity(
  inputs: InputHistory,
  path: string,
  before: JsonValue | undefined,
  after: JsonValue | undefined,
) {
  const mapped = inputs.collections.has(path);
  return equal(rowId(before, mapped), rowId(after, mapped));
}

// A pre-existing gap can own a local edit. A newly vacant slot cannot.
function vacated(prior: JsonValue | undefined, next: JsonValue | undefined) {
  return (
    prior !== undefined &&
    (next === undefined || (next === null && prior !== null))
  );
}

function removedRow(
  inputs: InputHistory,
  path: string,
  before: JsonObject,
  after: JsonObject,
) {
  return ancestorsOf(path).some((key) => {
    const prior = lookup(before, key);
    const next = lookup(after, key);
    if (
      prior != null &&
      next != null &&
      Array.isArray(prior) !== Array.isArray(next)
    )
      return true;
    if (!vacated(prior, next)) return false;
    const parent = key.slice(0, key.lastIndexOf('/'));
    return (
      inputs.collections.has(parent) || Array.isArray(lookup(before, parent))
    );
  });
}

function prefixes(path: string) {
  return ['', ...ancestorsOf(path), path];
}

function sameRecord(
  inputs: InputHistory,
  path: string,
  before: JsonObject,
  after: JsonObject,
  mapDepths?: number[],
) {
  if (
    vacated(lookup(before, path), lookup(after, path)) ||
    removedRow(inputs, path, before, after)
  )
    return false;
  return prefixes(path).every(
    (key, depth) =>
      (mapDepths?.includes(depth) ?? inputs.collections.has(key)) ||
      equal(rowId(lookup(before, key)), rowId(lookup(after, key))) ||
      namedRowFill(
        before,
        after,
        key,
        mapDepths?.includes(depth - 1) ??
          inputs.collections.has(key.slice(0, key.lastIndexOf('/'))),
      ),
  );
}

function registerBinding(
  history: InputHistory,
  data: JsonObject,
  bound: string,
  chain: Owner[],
  maps: MapDepths = { target: [], owners: [] },
) {
  const chains = history.owners.get(bound) ?? new Map<string, Occurrence>();
  addOccurrence(chains, { chain, maps });
  history.owners.set(bound, chains);
  if (!chain.at(-1)?.relativeField) return;
  // A relative nested binding also exists at every enclosing gap.
  // An absolute collection starts a new path, but retains its chain.
  for (let i = chain.length - 1; i >= 0; i--) {
    const owner = chain[i]!;
    const row = arrayRow(owner.row);
    if (row) {
      const rows = lookup(data, row.collection);
      const start = Array.isArray(rows)
        ? rows.length
        : rows == null
          ? 0
          : row.index;
      if (row.index > start) {
        const suffix = bound.slice(owner.row.length);
        const fields =
          history.ranges.get(row.collection) ?? new Map<string, Set<number>>();
        const ends = fields.get(suffix) ?? new Set<number>();
        fields.set(suffix, ends.add(row.index));
        history.ranges.set(row.collection, fields);
      }
    }
    if (!owner.relative) break;
  }
}

function localValue(locals: Declaration['locals'], path: string) {
  const [, , part, ...tail] = path.split('/');
  if (!part) return;
  const key = decodeKey(part);
  if (Object.hasOwn(locals, key))
    return lookup(locals[key]!.initial, ['', ...tail].join('/'));
}

function inputPaths(
  components: Map<string, JsonObject>,
  scopes: Map<string, IndexScope>,
  data: JsonObject,
  inherited: ReadonlySet<string>,
  locals: Declaration['locals'],
  register: (
    template: string,
    base: string,
    collection: string,
    owners: Owner[],
  ) => void,
  history?: InputHistory,
) {
  const paths = new Set<string>();
  const submitted = new Set<string>();
  // A picker or a write below a collection can populate it. Visit
  // its templates whether we found the template or the input first.
  const created = new Set<string>();
  const templates = new Map<string, Template[]>();
  const newRows = new Map<string, Set<string>>();
  // The encoder records ordinary and template edges, including custom slots.
  const visited = new Map<string, Set<string>>();
  const pending: [string, string, Owner[]][] = [['root', '', []]];
  let occurrences = 0;

  function mount(
    { target, owners, template, base, relative }: Template,
    row: string,
  ) {
    pending.push([target, row, [...owners, { template, base, row, relative }]]);
  }
  function visitRow(edge: Template, row: string) {
    paths.add(row);
    created.add(row);
    mount(edge, row);
  }
  function rowsFor(collection: string) {
    let rows = newRows.get(collection);
    if (!rows) {
      rows = new Set<string>();
      newRows.set(collection, rows);
    }
    return rows;
  }
  function markRow(collection: string, row: string) {
    created.add(row);
    const rows = rowsFor(collection);
    if (rows.has(row)) return;
    rows.add(row);
    for (const edge of templates.get(collection) ?? []) visitRow(edge, row);
  }
  // A confirmation list may outlive the editor that introduced the row.
  for (const row of inherited)
    if (lookup(data, row) === undefined)
      rowsFor(row.slice(0, row.lastIndexOf('/'))).add(row);
  while (pending.length) {
    const [id, base, owners] = pending.pop()!;
    const node = components.get(id);
    if (!node) continue;
    const seen = visited.get(id) ?? new Set<string>();
    const occurrence = JSON.stringify([base, ...owners]);
    if (seen.has(occurrence)) continue;
    seen.add(occurrence);
    visited.set(id, seen);
    const scope = scopes.get(id);
    if (!scope) continue;
    // Nested absolute collections can otherwise expand into a Cartesian product.
    if (
      (scope.binding !== undefined || scope.templates.length) &&
      ++occurrences > HISTORY_LIMIT
    )
      throw new DeclarationError('draft history limit exceeded');
    if (scope.binding !== undefined) {
      const bound = resolve(base, scope.binding);
      paths.add(bound);
      if (history) {
        const last = owners.at(-1);
        const chain =
          last && !scope.binding.startsWith('/')
            ? [...owners.slice(0, -1), { ...last, relativeField: true }]
            : owners;
        registerBinding(history, data, bound, chain);
      }
      // A picker can populate an empty collection. Visit one representative.
      if (node.component === 'ChoicePicker') markRow(bound, bound + '/0');
      for (const parent of ancestorsOf(bound)) {
        const rows = lookup(data, parent);
        if (
          rows == null ||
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
    for (const child of scope.children) pending.push([child, base, owners]);
    for (const [target, path] of scope.templates) {
      const prefix = resolve(base, path);
      register(id, base, prefix, owners);
      const edge = {
        target,
        owners,
        template: id,
        base,
        relative: !path.startsWith('/'),
      };
      if (!prefix && !Object.hasOwn(data, '$local')) mount(edge, '/$local');
      const local = prefix === '/$local' || prefix.startsWith('/$local/');
      const rows =
        prefix === '/$local'
          ? locals
          : local
            ? localValue(locals, prefix)
            : lookup(data, prefix);
      // Local and server collections can both gain rows from another
      // editor, including one visited before this template.
      const targets = templates.get(prefix) ?? [];
      targets.push(edge);
      templates.set(prefix, targets);
      for (const row of newRows.get(prefix) ?? []) visitRow(edge, row);
      if (Array.isArray(rows)) {
        for (let i = 0; i < rows.length; i++) {
          const row = prefix + '/' + i;
          mount(edge, row);
        }
      } else if (rows && typeof rows === 'object') {
        for (const key of Object.keys(rows)) {
          if (!key) continue;
          const segment = key.replaceAll('~', '~0').replaceAll('/', '~1');
          const row = prefix + '/' + segment;
          mount(edge, row);
        }
      } else if (local) {
        // The client may be the only source of a local collection.
        mount(edge, prefix + '/0');
      }
    }
  }
  return { paths, submitted, created };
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

// Match each sparse index against its original endpoint, but descend
// only through selected prefixes, never a product of sparse indices.
function* nestedGaps(
  source: string,
  suffix: string,
  start: number,
  ranges: InputHistory['ranges'],
  requested: (
    collection: string,
    start: number,
    end: number,
    rest: string,
  ) => Set<number>,
): Generator<[string, string]> {
  const outer = arrayRow(source)!;
  const field = source + suffix;
  let anchor = source;
  let rows: string[] | undefined;
  for (const row of [...ancestorsOf(field), field]) {
    if (row.length <= source.length) continue;
    const inner = arrayRow(row);
    const rest = field.slice(row.length);
    if (!inner || !ranges.get(inner.collection)?.get(rest)?.has(inner.index))
      continue;
    rows ??= [
      ...requested(outer.collection, start, outer.index + 1, suffix),
    ].map((i) => outer.collection + '/' + i);
    // An outer gap has no server children. Inner gaps start at zero.
    const literal = inner.collection.slice(anchor.length);
    const nested: string[] = [];
    for (const base of rows) {
      const parent = base + literal;
      for (const i of requested(parent, 0, inner.index + 1, rest)) {
        const actual = parent + '/' + i;
        nested.push(actual);
        if (i < inner.index) yield [actual, actual + rest];
      }
    }
    if (!nested.length) return;
    rows = nested;
    anchor = row;
  }
}

function ownerMatcher(
  inputs: InputHistory,
  before: JsonObject,
  after: JsonObject,
  synchronized = false,
) {
  // A projection shares the sorted prefix of surviving positions across
  // endpoints of the same collection and map layout.
  const cache = new Map<string, { cursor: number; rows: number[] }>();
  const collisions = new Map<string, Set<string>>();
  function unambiguous(row: string) {
    return prefixes(row).every((path) => {
      const position = arrayRow(path);
      if (!position) return true;
      const { collection } = position;
      let ambiguous = collisions.get(collection);
      if (!ambiguous) {
        ambiguous = new Set(
          ambiguousRows(
            collection,
            lookup(before, collection),
            lookup(after, collection),
            inputs.collections,
          ),
        );
        collisions.set(collection, ambiguous);
      }
      return !ambiguous.has(path);
    });
  }
  function sparsePositions(row: string) {
    const position = arrayRow(row);
    if (position) {
      const { collection, index: end } = position;
      const prior = lookup(before, collection);
      const current = lookup(after, collection);
      if (
        Array.isArray(current) &&
        (prior == null || Array.isArray(prior)) &&
        end >= (prior?.length ?? 0)
      ) {
        return {
          collection,
          end,
          start: prior?.length ?? 0,
          length: current.length,
        };
      }
    }
  }

  // An owner identifies a row. A field value may change within that row,
  // and a pre-existing gap can still contain a local edit.
  function sameOwner(row: string, maps: number[], inside: boolean) {
    const prior = lookup(before, row);
    return (
      (prior == null || !replacedRowValue(prior, lookup(after, row))) &&
      sameRecord(inputs, row, before, after, maps) &&
      (inside || !filledArrayRow(before, after, row)) &&
      (!synchronized || unambiguous(row))
    );
  }

  function* surviving(row: string, maps: number[], inside: boolean) {
    const positions = sparsePositions(row);
    if (positions) {
      const { collection, end, start, length } = positions;
      const stop = Math.max(start, Math.min(end, length));
      const key = JSON.stringify([collection, maps, inside]);
      const prefix = cache.get(key) ?? {
        cursor: start,
        rows: [] as number[],
      };
      cache.set(key, prefix);
      // One missing row represents the unobserved remainder.
      for (; prefix.cursor <= stop; prefix.cursor++) {
        if (sameOwner(collection + '/' + prefix.cursor, maps, inside))
          prefix.rows.push(prefix.cursor);
      }
      for (const i of prefix.rows) {
        if (i > stop) break;
        yield i === length ? row : collection + '/' + i;
      }
      return;
    }
    if (sameOwner(row, maps, inside)) yield row;
  }

  let projected = 0;
  function sameOwners(
    chain: Owner[],
    depths: MapDepths,
    binding: string,
    confirmed?: Map<string, Owner[]>,
  ) {
    if (
      !confirmed &&
      chain.every(({ row }, i) =>
        sameOwner(row, depths.owners[i]!, insideRow(binding, row)),
      )
    )
      return true;
    let prefixes: Owner[][] = [[]];
    for (const [i, owner] of chain.entries()) {
      const rows: Owner[][] = [];
      const maps = depths.owners[i]!;
      const suffix = owner.relative
        ? owner.row.slice(owner.base.length)
        : owner.row;
      for (const prefix of prefixes) {
        const base = prefix.at(-1)?.row ?? '';
        for (const row of surviving(
          owner.relative ? base + suffix : suffix,
          maps,
          insideRow(binding, owner.row),
        )) {
          if (!confirmed && i + 1 === chain.length) return true;
          if (confirmed && ++projected > HISTORY_LIMIT) {
            inputs.overflow = true;
            return false;
          }
          rows.push([...prefix, { ...owner, base, row }]);
        }
        if (!confirmed && !owner.relative) break;
      }
      if (!rows.length) return false;
      prefixes = rows;
    }
    if (confirmed)
      for (const prefix of prefixes)
        confirmed.set(JSON.stringify(prefix), prefix);
    return true;
  }

  return { sameOwners, sparsePositions, unambiguous };
}

function retainedRows(
  inputs: InputHistory,
  before: JsonObject,
  after: JsonObject,
) {
  const { unambiguous } = ownerMatcher(inputs, before, after, true);
  return new Set(
    [...inputs.rows].filter(
      (path) =>
        equal(lookup(before, path), lookup(after, path)) &&
        sameRecord(inputs, path, before, after) &&
        unambiguous(path),
    ),
  );
}

function indexMaps(inputs: InputHistory) {
  inputs.collections = new Set(['/inputs', '/$local']);
  for (const [binding, occurrences] of inputs.owners) {
    for (const occurrence of occurrences.values()) {
      for (const [path, depths] of sites(binding, occurrence)) {
        const keys = prefixes(path);
        for (const depth of depths) inputs.collections.add(keys[depth]!);
      }
    }
  }
}

// An id key can identify a record for another occurrence.
function recordReplacement(
  inputs: InputHistory,
  before: JsonObject,
  after: JsonObject,
  collections: ReadonlySet<string>,
) {
  const changed = new Set(
    [...inputs.collections].filter(
      (key) => !equal(rowId(lookup(before, key)), rowId(lookup(after, key))),
    ),
  );
  return (binding: string, site: Occurrence) =>
    sites(binding, site).some(([path, depths], i) =>
      prefixes(path).some((key, depth) => {
        if ((!i && key === path) || depths.includes(depth)) return false;
        const named = namedRowFill(
          before,
          after,
          key,
          collections.has(key.slice(0, key.lastIndexOf('/'))),
        );
        if (named && rowId(lookup(after, key)) !== undefined)
          return !depths.includes(depth - 1);
        return changed.has(key);
      }),
    );
}

// Expand only rows addressed by the new screen, or rows the server now
// declares. One absent row covers the rest of a submitted sparse range.
function protectInputs(
  previous: SurfaceSnapshot,
  components: Map<string, JsonObject>,
  scopes: Map<string, IndexScope>,
  data: JsonObject,
  resets: Set<string>,
  locals: Declaration['locals'],
) {
  if (previous.inputs.overflow)
    throw new DeclarationError('draft history limit exceeded');
  const inputs = emptyInputs();
  inputs.ranges = structuredClone(previous.inputs.ranges);
  // Rebuild this index from surviving occurrences and the two screens.
  // An editor can still own a draft after its template is hidden.
  function rebinds(
    [template, base, collection]: MapBinding,
    registration = false,
  ) {
    const edges = scopes.get(template)?.templates;
    // A static replacement ends the registration, but not earlier edits.
    if (!edges?.length) return registration && components.has(template);
    return !edges.some(([, path]) => resolve(base, path) === collection);
  }
  const source = ({ template, base, row }: Owner): MapBinding => [
    template,
    base,
    row.slice(0, row.lastIndexOf('/')),
  ];
  const maps = new Map<string, MapBinding[]>();
  const collectionOf = (chain: MapBinding[]) => chain.at(-1)![2];
  const visible = new Set(inputs.collections);
  function register(chain: MapBinding[]) {
    visible.add(collectionOf(chain));
    if (chain.some((binding) => rebinds(binding, true))) return;
    maps.set(JSON.stringify(chain), chain);
  }
  for (const chain of previous.inputs.mapBindings) register(chain);
  const old = inputPaths(
    previous.components,
    previous.scopes,
    previous.data,
    previous.inputs.rows,
    previous.locals,
    (template, base, path, owners) =>
      register([...owners.map(source), [template, base, path]]),
    inputs,
  );
  // Capture only this screen's roles, after visiting all sibling templates.
  for (const [path, occurrences] of inputs.owners) {
    const captured = new Map<string, Occurrence>();
    for (const { chain } of occurrences.values()) {
      const maps = {
        target: mapDepths(path, visible),
        owners: chain.map((o) => mapDepths(o.row, visible)),
      };
      addOccurrence(captured, { chain, maps });
    }
    inputs.owners.set(path, captured);
  }
  for (const [path, rows] of previous.inputs.owners) {
    const combined = inputs.owners.get(path) ?? new Map<string, Occurrence>();
    for (const [key, chain] of rows) combined.set(key, chain);
    inputs.owners.set(path, combined);
  }
  inputs.paths = new Set([...previous.inputs.paths, ...old.paths]);
  inputs.rows = new Set([...previous.inputs.rows, ...old.created]);
  if (resets.size) retireWrites(inputs, resets);
  indexMaps(inputs);
  const inherited = retainedRows(inputs, previous.data, data);
  // Only edit-time maps belong in the history. The row scheduler also
  // needs live templates, including siblings that have never been edited.
  const liveMaps = new Set<string>();
  const current = inputPaths(
    components,
    scopes,
    data,
    inherited,
    locals,
    (_, __, collection) => liveMaps.add(collection),
  );
  // Absolute bindings can have different maps at their target and at their owners.
  // A standalone edit can outlive its registration, even on the first update.
  const collections = new Set(liveMaps);
  const registered = [...maps.values()];
  inputs.mapBindings = registered;
  const removed = retainTemplates(inputs, previous.data, data);
  const retiring = new Set([...maps.values()].map(collectionOf));
  for (const chain of inputs.mapBindings) collections.add(collectionOf(chain));
  // Local writes follow server data, so they only affect the next screen.
  if (resets.size) {
    const initialData = (locals: Declaration['locals']): JsonObject => ({
      $local: Object.fromEntries(
        Object.entries(locals).map(([key, local]) => [key, local.initial]),
      ),
    });
    inputs.mapBindings = inputs.mapBindings.filter((chain) =>
      chain.every(
        ([, base]) =>
          !submitsPath(resets, base) || localValue(locals, base) !== undefined,
      ),
    );
    retainTemplates(inputs, initialData(previous.locals), initialData(locals));
  }
  for (const key of inputs.collections) collections.add(key);
  for (const key of collections) retiring.delete(key);
  const reads = new Set([...current.paths, ...current.submitted]);
  const readParents = new Set<string>();
  const indices = new Map<string, Set<number>>();
  for (const field of reads) {
    for (const path of [...ancestorsOf(field), field]) {
      if (path !== field) readParents.add(path);
      const row = arrayRow(path);
      if (row) {
        const referenced = indices.get(row.collection) ?? new Set<number>();
        referenced.add(row.index);
        indices.set(row.collection, referenced);
      }
    }
  }
  const replaced = recordReplacement(
    inputs,
    previous.data,
    data,
    new Set([...collections, ...retiring]),
  );
  const isRead = (path: string) =>
    readParents.has(path) || submitsPath(reads, path);
  const rebound = (owner: Owner) => rebinds(source(owner));
  const parents = new Set<string>();
  const { sameOwners } = ownerMatcher(inputs, previous.data, data);
  pruneOwners(inputs, ({ chain }, path) =>
    chain.some(
      ({ row }) =>
        !insideRow(path, row) && filledArrayRow(previous.data, data, row),
    ),
  );

  function protectOwners(
    path: string,
    source?: string,
    mode: 'visible' | 'hidden' = 'visible',
  ) {
    const hidden = mode === 'hidden';
    let retained = false;
    for (const occurrence of inputs.owners.get(path)?.values() ?? []) {
      if (
        !hidden &&
        (source !== undefined || candidates.has(path)) &&
        replaced(path, occurrence)
      )
        throw new DeclarationError('edited row identity changed');
      const { chain } = occurrence;
      const endpoint =
        source === undefined
          ? chain.length
          : chain.findIndex((owner) => owner.row === source);
      if (endpoint < 0) continue;
      if (chain.some(rebound)) {
        if (hidden) continue;
        throw new DeclarationError('replacement would rebind an input');
      }
      // The addressed gap replaces the endpoint row. Keep outer owners.
      const outer = chain.slice(0, endpoint);
      if (hidden && !sameOwners(outer, occurrence.maps, path)) continue;
      retained = true;
      for (const { row } of outer) {
        parents.add(row);
        for (const parent of ancestorsOf(row)) parents.add(parent);
      }
    }
    return retained;
  }
  const candidates = new Set([...inputs.paths].filter(isRead));
  function include(row: string, field: string) {
    if (isRead(field) && lookup(data, field) === undefined) {
      candidates.add(field);
      parents.add(row);
      return true;
    }
    return false;
  }
  function requested(collection: string, start: number, end: number) {
    const result = new Set<number>();
    for (const i of indices.get(collection) ?? [])
      if (i >= start && i < end) result.add(i);
    if (submitsPath(reads, collection)) {
      const next = lookup(data, collection);
      const stop = Array.isArray(next) ? next.length : 0;
      for (let i = start; i < Math.min(stop, end); i++) result.add(i);
      // One missing row represents the remaining range at each level.
      if (Math.max(start, stop) < end) result.add(Math.max(start, stop));
    }
    return result;
  }
  for (const [collection, fields] of inputs.ranges) {
    const rows = lookup(previous.data, collection);
    const start = Array.isArray(rows) ? rows.length : 0;
    for (const [suffix, ends] of fields) {
      const end = Math.max(...ends);
      let first = end;
      for (const index of requested(collection, start, end)) {
        const row = collection + '/' + index;
        if (include(row, row + suffix)) first = Math.min(first, index);
      }
      // The first protected gap intersects every relevant range.
      // Check each endpoint's owners once, not once per gap.
      for (const endpoint of ends) {
        const source = collection + '/' + endpoint;
        let needed = first < endpoint;
        for (const [row, field] of nestedGaps(
          source,
          suffix,
          start,
          inputs.ranges,
          requested,
        ))
          if (include(row, field)) needed = true;
        if (needed) protectOwners(source + suffix, source);
      }
    }
  }
  function protect(path: string) {
    if (
      !equal(lookup(previous.data, path), lookup(data, path)) ||
      removedRow(inputs, path, previous.data, data)
    )
      return;
    parents.add('');
    protectOwners(path);
    for (const parent of ancestorsOf(path)) {
      if (
        indexedBelow(path, parent) &&
        lookup(previous.data, parent) == null &&
        object(lookup(data, parent))
      )
        throw new DeclarationError('draft parent may already be an array');
      parents.add(parent);
    }
  }
  // Builder inputs can also be consumed directly by action contexts.
  if (object(previous.data.inputs))
    for (const key of Object.keys(previous.data.inputs))
      candidates.add(
        '/inputs/' + key.replaceAll('~', '~0').replaceAll('/', '~1'),
      );
  for (const path of candidates) protect(path);

  // Only provisional outer rows are represented by an enclosing range.
  // A confirmed row can contain an independent sparse collection.
  function coveredByRange(path: string) {
    return [...ancestorsOf(path), path].some((row) => {
      if (!inputs.rows.has(row)) return false;
      const position = arrayRow(row);
      if (!position) return false;
      const fields = inputs.ranges.get(position.collection);
      const chains = inputs.owners.get(path);
      if (!chains) return fields !== undefined;
      return (
        fields?.get(path.slice(row.length))?.has(position.index) &&
        [...chains.values()].every(({ chain }) =>
          chain.some((owner) => owner.row === row),
        )
      );
    });
  }
  // A local edit can fill a sparse slot. Reading a sibling never
  // confirms that edit, even when the server supplies a null slot.
  for (const [collection, fields] of inputs.ranges) {
    if (
      submitsPath(reads, collection) ||
      coveredByRange(collection) ||
      !sameRecord(inputs, collection, previous.data, data)
    )
      continue;
    const prior = lookup(previous.data, collection);
    const start = Array.isArray(prior) ? prior.length : 0;
    const after = lookup(data, collection);
    function unconfirmed(parent: string, lo: number, hi: number, rest: string) {
      const rows = lookup(data, parent);
      const result = new Set<number>();
      if (!Array.isArray(rows)) return result;
      for (let i = lo; i < Math.min(hi, rows.length); i++)
        if (
          arrayItem(rows, i) !== null ||
          !submitsPath(reads, parent + '/' + i + rest)
        )
          result.add(i);
      return result;
    }
    for (const [suffix, ends] of fields) {
      // A relative map occupies the same depth at every sparse position.
      const firstByMaps = new Map<string, number>();
      for (const end of ends) {
        const source = collection + '/' + end;
        const field = source + suffix;
        const maps = mapDepths(field, inputs.collections);
        const signature = maps.join(',');
        let first = firstByMaps.get(signature) ?? start;
        if (Array.isArray(after)) {
          while (first < Math.min(after.length, end + 1)) {
            const row = arrayItem(after, first);
            if (
              lookup(row, suffix) === undefined &&
              !submitsPath(reads, collection + '/' + first + suffix) &&
              sameRecord(
                inputs,
                collection + '/' + first + suffix,
                previous.data,
                data,
                maps,
              )
            )
              break;
            first++;
          }
        }
        firstByMaps.set(signature, first);
        // Each new row, including the endpoint, has its own identity.
        let needed = first <= end;
        if (!needed) {
          for (const [, field] of nestedGaps(
            source,
            suffix,
            start,
            inputs.ranges,
            unconfirmed,
          )) {
            if (
              lookup(data, field) === undefined &&
              sameRecord(inputs, field, previous.data, data, maps)
            ) {
              needed = true;
              break;
            }
          }
        }
        if (!needed || !protectOwners(field, source, 'hidden')) continue;
        parents.add(collection);
        for (const parent of ancestorsOf(collection)) parents.add(parent);
      }
    }
  }
  // An endpoint represents every gap up to it. Check the target separately
  // and let sameOwners find a surviving position even if the endpoint changed.
  pruneOwners(
    inputs,
    (site, path) =>
      !sameRecord(inputs, path, previous.data, data, site.maps.target) ||
      site.chain.some(rebound) ||
      !sameOwners(site.chain, site.maps, path),
  );
  // The range calculation covers provisional sparse positions. Reuse the
  // visible field's owner and ancestor checks for every other live input.
  for (const path of inputs.paths) {
    if (candidates.has(path) || !sameRecord(inputs, path, previous.data, data))
      continue;
    if (coveredByRange(path)) continue;
    protect(path);
  }
  return {
    parents,
    inputs,
    collections,
    retiring,
    removed,
    registered,
    liveMaps,
  };
}

// Each occurrence has its own chain. Losing any enclosing row retires
// that occurrence, but another row or a standalone editor may still write.
function pruneOwners(
  inputs: InputHistory,
  expired?: (site: Occurrence, path: string) => boolean,
) {
  for (const [path, chains] of inputs.owners) {
    if (expired)
      for (const [key, site] of chains)
        if (expired(site, path)) chains.delete(key);
    if (!chains.size) inputs.paths.delete(path);
    if (!inputs.paths.has(path)) inputs.owners.delete(path);
  }
  // A standalone binding to the same endpoint cannot mount the gap rows.
  for (const [collection, fields] of inputs.ranges) {
    for (const [suffix, ends] of fields) {
      for (const index of ends) {
        const row = collection + '/' + index;
        const chains = inputs.owners.get(row + suffix);
        if (
          !chains ||
          ![...chains.values()].some(({ chain }) =>
            chain.some((owner) => owner.row === row),
          )
        )
          ends.delete(index);
      }
      if (!ends.size) fields.delete(suffix);
    }
    if (!fields.size) inputs.ranges.delete(collection);
  }
}

// Each nested template is bound in the row of its enclosing template.
// Replacing a parent array can leave some of those rows in place.
// A row absent on both sides may exist only in the client's projection.
function retainTemplates(
  inputs: InputHistory,
  before: JsonObject,
  after: JsonObject,
  beforePatch = false,
) {
  const removed = new Set<string>();
  const mappedPaths = () =>
    new Set([
      '/inputs',
      '/$local',
      ...inputs.mapBindings.map((chain) => chain.at(-1)![2]),
    ]);
  const beforeMaps = mappedPaths();
  inputs.mapBindings = inputs.mapBindings.filter((chain) =>
    chain.every(([, base]) => {
      if (!base) return true;
      const next = lookup(after, base);
      const prior = lookup(before, base);
      if (
        prior !== undefined &&
        replacedRowValue(prior, next) &&
        !namedRowFill(
          before,
          after,
          base,
          beforeMaps.has(base.slice(0, base.lastIndexOf('/'))),
        )
      ) {
        for (const key of prefixes(base)) removed.add(key);
        return false;
      }
      for (const key of prefixes(base)) {
        const old = lookup(before, key);
        const current = lookup(after, key);
        if (
          old !== undefined &&
          Array.isArray(old) !== Array.isArray(current)
        ) {
          for (const path of prefixes(key)) removed.add(path);
          return false;
        }
        if (
          !beforeMaps.has(key) &&
          !equal(rowId(old), rowId(current)) &&
          !namedRowFill(
            before,
            after,
            key,
            beforeMaps.has(key.slice(0, key.lastIndexOf('/'))),
          )
        ) {
          for (const path of prefixes(key + '/id')) removed.add(path);
          return false;
        }
      }
      return true;
    }),
  );
  // Pruned registrations no longer make identified rows anonymous.
  const collections = beforePatch ? beforeMaps : mappedPaths();
  const parents = new Set(collections);
  for (const chain of inputs.mapBindings)
    for (const [, base] of chain)
      for (const path of ancestorsOf(base)) parents.add(path);
  const ambiguous = new Set<string>();
  for (const parent of parents)
    for (const row of ambiguousRows(
      parent,
      lookup(before, parent),
      lookup(after, parent),
      collections,
    ))
      ambiguous.add(row);
  inputs.mapBindings = inputs.mapBindings.filter((chain) =>
    chain.every(([, base]) => {
      const collision = prefixes(base).find((path) => ambiguous.has(path));
      if (collision === undefined) return true;
      for (const path of prefixes(collision)) removed.add(path);
      return false;
    }),
  );
  return removed;
}

function retireWrites(inputs: InputHistory, writes: Set<string>) {
  for (const paths of [inputs.paths, inputs.rows, inputs.ranges])
    for (const path of paths.keys()) {
      if (submitsPath(writes, path)) paths.delete(path);
    }
  pruneOwners(inputs, ({ chain }) =>
    chain.some(({ row }) => submitsPath(writes, row)),
  );
}

// A screen change alone retires nothing. Prune only paths overwritten by
// the actual delivery, and validate the candidate budget before publication.
// Only replay patches that can change an owner or make positional rows
// indistinguishable. Updating ordinary fields on identified rows is common.
function ownerReplayIndices(
  registered: MapBinding[][],
  changes: DataChange[],
  before: JsonObject,
  after: JsonObject,
) {
  if (!changes.length) return [];
  const owners = new Set<string>();
  const maps = new Set<string>();
  for (const chain of registered) {
    maps.add(chain.at(-1)![2]);
    for (const [, base] of chain)
      if (base) for (const path of prefixes(base)) owners.add(path);
  }
  const collisions = new Set<string>();
  const arrays = new Set<string>();
  for (const path of owners) {
    for (const model of [before, after]) {
      const rows = lookup(model, path);
      if (!Array.isArray(rows)) continue;
      arrays.add(path);
      const groups = new Map<ReturnType<typeof rowId>, string[]>();
      rows.forEach((row, index) => {
        if (row === null || typeof row !== 'object' || Array.isArray(row))
          return;
        const id = rowId(row);
        let siblings = groups.get(id);
        if (!siblings) groups.set(id, (siblings = []));
        siblings.push(path + '/' + index);
      });
      for (const [id, siblings] of groups)
        if (
          siblings.length > 1 &&
          (id === undefined || siblings.some((row) => maps.has(row)))
        )
          for (const row of siblings) collisions.add(row);
    }
  }
  const touched = new Map<string, { index: number; keys: string[] }[]>();
  for (const { path } of changes) {
    for (const parent of ancestorsOf(path)) {
      if (!arrays.has(parent) || parent === path) continue;
      const [index, ...keys] = path.slice(parent.length + 1).split('/');
      if (!isArrayIndex(index!)) continue;
      const ops = touched.get(parent) ?? [];
      ops.push({ index: Number(index), keys: keys.map(decodeKey) });
      touched.set(parent, ops);
    }
  }
  for (const [parent, ops] of touched) {
    const left = lookup(before, parent);
    const right = lookup(after, parent);
    if (
      !Array.isArray(left) ||
      !Array.isArray(right) ||
      left.length !== right.length
    )
      continue;
    const candidates = new Set<number>();
    for (const i of left.keys())
      if (collisions.has(parent + '/' + i)) candidates.add(i);
    if (candidates.size < 2) continue;
    const possible = possibleCollisionRows(left, right, ops, candidates);
    for (const i of candidates)
      if (!possible.has(i)) collisions.delete(parent + '/' + i);
  }
  return changes.flatMap(({ path }, index) =>
    owners.has(path) ||
    collisions.has(path) ||
    (path.endsWith('/id') &&
      (owners.has(path.slice(0, -3)) ||
        arrays.has(path.slice(0, path.lastIndexOf('/', path.length - 4))))) ||
    ancestorsOf(path).some(
      (parent) =>
        collisions.has(parent) ||
        (owners.has(parent) &&
          replacedRowValue(lookup(before, parent), lookup(after, parent))),
    )
      ? [index]
      : [],
  );
}

function replayTemplateOwners(
  history: InputHistory,
  initial: JsonObject,
  changes: DataChange[],
  checkpoints: Set<number>,
  last: number,
) {
  type Chain = MapBinding[];
  const active = new Set<Chain>();
  const owners = new Map<string, Set<Chain>>();
  const maps = new Map<string, number>();
  const identities = new Map<string, Map<string, Set<number>>>();
  function indexBindings() {
    active.clear();
    owners.clear();
    maps.clear();
    identities.clear();
    for (const chain of history.mapBindings) {
      active.add(chain);
      const collection = chain.at(-1)![2];
      maps.set(collection, (maps.get(collection) ?? 0) + 1);
      for (const [, base] of chain)
        for (const row of prefixes(base)) {
          const bindings = owners.get(row) ?? new Set<Chain>();
          bindings.add(chain);
          owners.set(row, bindings);
        }
    }
  }
  function group(
    buckets: Map<string, Set<number>>,
    signature: string,
    index: number,
  ) {
    const siblings = buckets.get(signature) ?? new Set<number>();
    siblings.add(index);
    buckets.set(signature, siblings);
    return siblings;
  }
  function retire(row: string) {
    for (const chain of owners.get(row) ?? []) {
      if (!active.delete(chain)) continue;
      const collection = chain.at(-1)![2];
      const count = maps.get(collection)! - 1;
      if (count) maps.set(collection, count);
      else maps.delete(collection);
    }
    owners.delete(row);
  }

  indexBindings();
  let applied = clone(initial);
  for (let index = 0; index <= last && active.size; index++) {
    const { path, value } = changes[index]!;
    const checked = checkpoints.has(index);
    const parents = ancestorsOf(path).map(
      (parent) => [parent, lookup(applied, parent)] as const,
    );
    const old = lookup(applied, path);
    if (
      path !== '/' &&
      value !== undefined &&
      (value === null || typeof value !== 'object') &&
      (old == null || typeof old !== 'object') &&
      !path.endsWith('/id') &&
      !owners.has(path) &&
      parents.every(([, node]) => node != null && typeof node === 'object')
    ) {
      // Scalar writes within existing containers only affect the equality
      // signature of the enclosing array rows.
      const touched = parents.flatMap(([parent, rows]) => {
        if (!Array.isArray(rows)) return [];
        const key = path.slice(parent.length + 1).split('/', 1)[0]!;
        if (!isArrayIndex(key)) return [];
        const position = Number(key);
        const row = rows[position];
        if (!object(row)) return [];
        let buckets = identities.get(parent);
        if (!buckets) {
          buckets = new Map();
          identities.set(parent, buckets);
          rows.forEach((item, i) => {
            if (object(item)) group(buckets!, canonicalRow(item), i);
          });
        }
        return [{ parent, rows, position, before: canonicalRow(row), buckets }];
      });
      applied = updateOwnedV1Model(applied, path, value) as JsonObject;
      const collisions = new Set<string>();
      for (const { parent, rows, position, before, buckets } of touched) {
        const row = rows[position]!;
        const after = canonicalRow(row);
        if (before === after) continue;
        const prior = buckets.get(before)!;
        prior.delete(position);
        if (!prior.size) buckets.delete(before);
        const siblings = group(buckets, after, position);
        if (checked && siblings.size > 1) {
          const paths = [...siblings].map((i) => parent + '/' + i);
          if (
            isAmbiguousRowGroup(rowId(row) !== undefined, paths, (key) =>
              maps.has(key),
            )
          )
            for (const key of paths) collisions.add(key);
        }
      }
      // All collisions in a write see the same captured map registrations.
      for (const row of collisions) retire(row);
    } else if (checked) {
      history.mapBindings = [...active];
      const next = planDataPatch(
        applied,
        path,
        value !== undefined,
        value,
        true,
        'literal',
      ).materialize() as JsonObject;
      retainTemplates(history, applied, next, true);
      indexBindings();
      applied = next;
    } else {
      applied = updateOwnedV1Model(applied, path, value) as JsonObject;
      identities.clear();
    }
  }
  history.mapBindings = [...active];
}

function finishInputs(
  inputs: InputHistory,
  changes: DataChange[],
  before: JsonObject,
  after: JsonObject,
) {
  const writes = new Set(changes.map((change) => change.path));
  // A changed record ID retires hidden inputs on the whole record.
  for (const { path, value } of changes) {
    if (!path.endsWith('/id')) continue;
    const parent = path.slice(0, -3);
    if (
      !sameIdentity(inputs, parent, lookup(before, parent), {
        id: value ?? null,
      }) &&
      !namedRowFill(
        before,
        after,
        parent,
        inputs.collections.has(parent.slice(0, parent.lastIndexOf('/'))),
      )
    )
      writes.add(parent);
  }
  let count = 0,
    size = 0;
  const encoder = new TextEncoder();
  function charge(path: string) {
    size += encoder.encode(path).length;
    if (++count > HISTORY_LIMIT || size > 4 * 1024 * 1024)
      throw new DeclarationError('draft history limit exceeded');
  }
  retireWrites(inputs, writes);
  indexMaps(inputs);
  for (const paths of [
    inputs.paths,
    inputs.rows,
    inputs.ranges,
    inputs.collections,
  ])
    for (const path of paths.keys()) charge(path);
  for (const chain of inputs.mapBindings)
    for (const binding of chain) for (const part of binding) charge(part);
  for (const chains of inputs.owners.values())
    for (const { chain, maps } of chains.values()) {
      count += maps.target.length;
      for (const depths of maps.owners) count += depths.length;
      for (const { row, template, base } of chain) {
        charge(row);
        charge(template);
        charge(base);
      }
    }
  if (count > HISTORY_LIMIT)
    throw new DeclarationError('draft history limit exceeded');
  for (const fields of inputs.ranges.values())
    for (const [suffix, ends] of fields)
      for (let i = 0; i < ends.size; i++) charge(suffix);
}

// A null patch deletes a field. Empty keys cannot be addressed by a pointer.
function requiresReplacement(left: JsonObject, right: JsonObject) {
  return (
    !equal(left[''], right['']) ||
    Object.keys(right).some((key) => right[key] === null && left[key] !== null)
  );
}

// A disappearing template matters until its parent row has actually gone.
// On collision, first deliver only the branches removing such rows. Keep
// other leaves unchanged, including siblings in the same protected array.
function releaseStage(
  before: JsonValue,
  after: JsonValue,
  removed: Set<string>,
  path = '',
): JsonValue {
  if (!removed.has(path)) return before;
  if (
    Array.isArray(before) &&
    Array.isArray(after) &&
    before.length === after.length
  )
    return before.map((row, i) =>
      releaseStage(row, after[i]!, removed, path + '/' + i),
    );
  if (!object(before) || !object(after) || requiresReplacement(before, after))
    return after;
  const stage = { ...before };
  let selected = false;
  // A newly supplied ID can release a registration just like a deletion.
  for (const key of new Set([...Object.keys(before), ...Object.keys(after)])) {
    const child = path + '/' + key.replaceAll('~', '~0').replaceAll('/', '~1');
    if (!removed.has(child)) continue;
    selected = true;
    if (!Object.hasOwn(after, key)) delete stage[key];
    else if (!Object.hasOwn(before, key)) stage[key] = after[key]!;
    else stage[key] = releaseStage(before[key]!, after[key]!, removed, child);
  }
  // A collision can retire the entire row without a particular ID leaf.
  return selected ? stage : after;
}

function planChanges(
  before: JsonObject,
  after: JsonObject,
  protection: ReturnType<typeof protectInputs>,
  modern: boolean,
) {
  const { collections, retiring, removed } = protection;
  if (!retiring.size) return dataDiff(before, after, protection, modern);
  const active = {
    ...protection,
    collections: new Set([...collections, ...retiring]),
  };
  // Publish releases before changes that are interpreted under new map roles.
  const released = releaseStage(before, after, removed);
  try {
    return [
      ...dataDiff(before, released, active, modern),
      ...dataDiff(released, after, protection, modern),
    ];
  } catch (error) {
    if (!(error instanceof DeclarationError)) throw error;
  }
  try {
    return dataDiff(before, after, active, modern);
  } catch (error) {
    if (
      !(error instanceof DeclarationError) ||
      error.message !== AMBIGUOUS_ROWS
    )
      throw error;
    // Find a safe prefix ending at the last release. Verify both
    // halves under the collection roles in effect for each.
    const prerequisites = new Set(removed);
    dataDiff(before, after, { ...active, prerequisites }, modern);
    const stage = releaseStage(before, after, prerequisites);
    const prefix = dataDiff(before, stage, active, modern);
    return [...prefix, ...dataDiff(stage, after, protection, modern)];
  }
}

function dataDiff(
  before: JsonValue | undefined,
  after: JsonValue,
  protection: ReturnType<typeof protectInputs> & {
    prerequisites?: Set<string>;
  },
  modern: boolean,
  path = '',
  namedRow = false,
): DataChange[] {
  if (equal(before, after)) return [];
  // A record ID change invalidates all its drafts, including map rows.
  const { parents: protectedParents, inputs } = protection;
  if (
    protectedParents.has(path) &&
    !sameIdentity(inputs, path, before, after) &&
    !(namedRow && before === null && object(after))
  )
    throw new DeclarationError('edited row identity changed');
  // Keep array positions stable when patching siblings of a live input.
  if (
    protectedParents.has(path) &&
    Array.isArray(before) &&
    Array.isArray(after) &&
    before.length === after.length
  ) {
    // The row scheduler and the diff must both visit previously empty slots.
    const left = Array.from(before, (_, i) => arrayItem(before, i));
    const right = Array.from(after, (_, i) => arrayItem(after, i));
    return orderRows(
      left,
      right,
      path,
      protection,
      left.flatMap((item, index) => {
        const next = right[index]!;
        if (index > 10000) {
          if (!equal(item, next))
            throw new DeclarationError('array index limit exceeded');
          return [];
        }
        const rowPath = `${path}/${index}`;
        return dataDiff(item, next, protection, modern, rowPath);
      }),
    );
  }
  const fillsNamedId =
    namedRow && before === null && object(after) && rowId(after) !== undefined;
  const creating =
    before == null && (protectedParents.has(path) || fillsNamedId);
  if (object(after) && (creating || object(before))) {
    const left = before ?? {};
    const right = after;
    if (
      modern &&
      path &&
      requiresReplacement(left, right) &&
      !protectedParents.has(path)
    )
      return [{ path, value: clone(right) }];
    const keys = [
      ...new Set([...Object.keys(left), ...Object.keys(right)]),
    ].sort(modern ? compareKeys : undefined);
    if (creating) {
      // Give a named vacancy its ID in the first patch so later settings
      // cannot turn the fill into an ordinary record ID change.
      const first = fillsNamedId
        ? keys.indexOf('id')
        : keys.findIndex((key) => !isArrayIndex(key));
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
        protection,
        modern,
        childPath,
        modern && protection.collections.has(path),
      );
    });
  }
  return [{ path: path || '/', value: clone(after) }];
}

function hasUnsafeRowId(
  data: JsonObject,
  locals: Declaration['locals'],
  components: Map<string, JsonObject>,
  scopes: Map<string, IndexScope>,
  liveMaps: () => ReadonlySet<string>,
  inherited: ReadonlySet<string> = new Set(),
): boolean {
  const child = (path: string, key: string) =>
    path + '/' + key.replaceAll('~', '~0').replaceAll('/', '~1');
  const pending: [string, JsonValue][] = [['', data]];
  for (const [key, local] of Object.entries(locals))
    pending.push([child('/$local', key), local.initial]);
  const unsafe = new Set<string>();
  while (pending.length) {
    const [path, value] = pending.pop()!;
    if (!value || typeof value !== 'object') continue;
    if (!Array.isArray(value) && path !== '/inputs' && path !== '/$local') {
      const id = rowId(value);
      if (
        typeof id === 'number' &&
        Number.isInteger(id) &&
        !Number.isSafeInteger(id)
      )
        unsafe.add(path);
    }
    for (const [key, item] of Object.entries(value))
      pending.push([child(path, key), item]);
  }
  if (unsafe.size) for (const map of liveMaps()) unsafe.delete(map);
  if (unsafe.size)
    inputPaths(
      components,
      scopes,
      data,
      inherited,
      locals,
      (_id, _base, path) => unsafe.delete(path),
    );
  return unsafe.size > 0;
}

function pathOverlap(paths: Iterable<string>) {
  const targets = new Set<string>(),
    parents = new Set<string>();
  for (const raw of paths) {
    let path = mergePath(raw, true);
    targets.add(path);
    while (path) {
      path = path.slice(0, path.lastIndexOf('/'));
      parents.add(path);
    }
  }
  return (raw: string) => {
    let path = mergePath(raw, true);
    if (parents.has(path)) return true;
    while (path) {
      if (targets.has(path)) return true;
      path = path.slice(0, path.lastIndexOf('/'));
    }
    return targets.has('');
  };
}

function orderTemplateUpdates(
  messages: A2UIMessage[],
  delivered: Map<string, JsonObject>,
  previous: SurfaceSnapshot | undefined,
  inputs: InputHistory,
) {
  const previousNodes = previous?.deliveredComponents ?? new Map();
  let data: unknown = previous && {
    ...previous.data,
    $local: Object.fromEntries(
      Object.entries(previous.locals).map(([key, local]) => [
        key,
        local.initial,
      ]),
    ),
  };
  const componentIndex = messages.findIndex(
    (message) => 'updateComponents' in message,
  );
  const component = messages[componentIndex];
  let update =
    component && 'updateComponents' in component ? component : undefined;
  const start = messages.findIndex((message) => 'updateDataModel' in message);
  const updates = start < 0 ? [] : messages.slice(start);
  function patch(message: A2UIMessage) {
    return message.updateDataModel as { path: string; value: unknown };
  }
  const hasTemplates = [delivered, previousNodes].some((nodes) =>
    [...nodes.values()].some(
      (node) =>
        node.children !== null &&
        typeof node.children === 'object' &&
        !Array.isArray(node.children),
    ),
  );
  function componentMessage(
    message: NonNullable<typeof update>,
    candidate: unknown,
  ) {
    const body = message.updateComponents as JsonObject;
    const definitions = body.components as JsonObject[];
    return {
      ...message,
      updateComponents: {
        ...body,
        components: orderTemplateComponents(
          previousNodes,
          candidate,
          definitions,
        ),
      },
    } as A2UIMessage;
  }
  try {
    const ordered = update && componentMessage(update, data);
    if (hasTemplates)
      validateTemplateDataUpdates(delivered, data, updates.map(patch));
    if (ordered) messages[componentIndex] = ordered;
  } catch (cause) {
    // Keep writes to input and row roots in their replayed order.
    const protectedRoots = new Set<string>();
    for (const history of [previous?.inputs, inputs]) {
      if (!history) continue;
      if (history.overflow) protectedRoots.add('');
      for (const [binding, occurrences] of history.owners) {
        protectedRoots.add(binding);
        for (const occurrence of occurrences.values())
          for (const owner of occurrence.chain) protectedRoots.add(owner.row);
      }
    }
    const overlaps = pathOverlap(protectedRoots);
    const independent = (path: string) => path !== '/' && !overlaps(path);
    // An invalid write waits for a commuting data patch or a graph change.
    // Replay prefixes instead of storing a model per branch. Bound retries
    // to avoid factorial work on an unsatisfiable batch.
    const paths: string[] = [];
    // Row-relative reads are covered by the enclosing collection.
    for (const graph of [previousNodes, delivered]) {
      const ordinary = new Set(['root']);
      for (const id of ordinary) {
        const node = graph.get(id);
        if (node)
          basicChildren(node, (child, path) => {
            if (path === undefined) ordinary.add(child);
          });
      }
      for (const [id, node] of graph) {
        const path = (node.children as JsonObject | undefined)?.path;
        if (
          typeof path === 'string' &&
          (ordinary.has(id) || path.startsWith('/'))
        )
          paths.push(path);
      }
    }
    const affectsTemplate = pathOverlap(paths);
    const initialData = data,
      initialUpdate = update;
    const choices: number[] = [];
    for (let attempt = 0; attempt < 32; attempt++) {
      data = initialData;
      update = initialUpdate;
      let retry = 0;
      const pending = [...updates];
      const ordered: A2UIMessage[] = [];
      let nodes = previousNodes;
      while (pending.length || update) {
        const index = pending.findIndex((message, i) => {
          if (i < (choices[ordered.length] ?? 0)) return false;
          const next = patch(message);
          if (
            i &&
            (!independent(next.path) ||
              !pending
                .slice(0, i)
                .every((earlier) =>
                  templateUpdatesCommute(data, patch(earlier).path, next.path),
                ))
          )
            return false;
          try {
            const candidate = validateTemplateDataUpdates(nodes, data, [next]);
            // Scalar replacements preserve the model and cannot unblock a branch.
            if (
              candidate !== data &&
              (i + 1 < pending.length || update) &&
              affectsTemplate(next.path)
            )
              retry = ordered.length + 1;
            data = candidate;
            return true;
          } catch {
            return false;
          }
        });
        if (index >= 0) {
          choices[ordered.length] = index;
          ordered.push(pending.splice(index, 1)[0]!);
        } else if (update) {
          try {
            choices[ordered.length] = pending.length;
            ordered.push(componentMessage(update, data));
          } catch {
            break;
          }
          update = undefined;
          nodes = delivered;
        } else {
          break;
        }
      }
      if (!pending.length && !update) {
        const begin = componentIndex < 0 ? start : componentIndex;
        messages.splice(begin, messages.length - begin, ...ordered);
        return;
      }
      if (!retry) break;
      choices.length = retry;
      choices[choices.length - 1]!++;
    }
    throw new DeclarationError(String(cause));
  }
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
    const surfaceId = declaration.surfaceId;
    assertDeclarationSurfaceId(surfaceId);
    const wire = new SurfaceWire(surfaceId, this.version);
    // Check before cloning or comparing. An object such as a Date can compare
    // equal to an empty record and otherwise advance the delivery history.
    if (this.version === '1.0') {
      try {
        validateReplayDepth(declaration.data);
        for (const local of Object.values(declaration.locals))
          validateReplayDepth(local.initial, 5);
      } catch (cause) {
        throw new DeclarationError(String(cause));
      }
    }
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
    const required = new Set(declaration.requiredCapabilities);
    for (const scope of scopes.values())
      if (scope.needsMerge) required.add(MERGE_OBJECTS_CAPABILITY);
    const missing = [...required].filter(
      (value) => !this.capabilities.has(value),
    );
    if (missing.length)
      throw new CapabilityError(
        `renderer lacks required capabilities: ${missing.sort().join(', ')}`,
      );

    const locals = clone(declaration.locals);
    let previous = this.surfaces.get(surfaceId);
    const messages: A2UIMessage[] = [];
    let inputs = emptyInputs();
    let liveMaps = new Set<string>();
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
      const localUpdates: typeof messages = [];
      const localKeys = [
        ...new Set([
          ...Object.keys(previous.locals),
          ...Object.keys(declaration.locals),
        ]),
      ].sort(this.version === '1.0' ? compareKeys : undefined);
      const resets = new Set<string>();
      for (const key of localKeys) {
        const before = Object.hasOwn(previous.locals, key)
          ? previous.locals[key]
          : undefined;
        const after = Object.hasOwn(declaration.locals, key)
          ? declaration.locals[key]
          : undefined;
        const path = `/$local/${key.replaceAll('~', '~0').replaceAll('/', '~1')}`;
        if (after && before && equal(before.resetKey, after.resetKey)) {
          // Only an initializer actually delivered to the client supplies rows.
          locals[key] = before;
          continue;
        }
        localUpdates.push(
          after ? wire.data(path, clone(after.initial)) : wire.data(path),
        );
        resets.add(path);
      }
      const protection =
        this.version === '1.0'
          ? protectInputs(
              previous,
              components,
              scopes,
              declaration.data,
              resets,
              locals,
            )
          : {
              parents: new Set<string>(),
              inputs,
              collections: inputs.collections,
              removed: new Set<string>(),
              retiring: new Set<string>(),
              registered: [] as MapBinding[][],
              liveMaps: new Set<string>(),
            };
      inputs = protection.inputs;
      liveMaps = protection.liveMaps;
      const protectedParents = protection.parents;
      const changes = planChanges(
        previous.data,
        declaration.data,
        protection,
        this.version === '1.0',
      );
      for (const change of changes) {
        if (protectedParents.has(change.path))
          throw new DeclarationError('replacement would reset an input');
        messages.push(wire.data(change.path, change.value));
      }
      if (this.version === '1.0') {
        const checkpoints = inputs.mapBindings.length
          ? ownerReplayIndices(
              protection.registered,
              changes,
              previous.data,
              declaration.data,
            )
          : [];
        if (checkpoints.length) {
          const selected = new Set(checkpoints);
          // A collision in a patch still uses the maps active before it.
          // A later release cannot restore a template lost earlier in the batch.
          const replay = {
            ...emptyInputs(),
            mapBindings: protection.registered,
          };
          replayTemplateOwners(
            replay,
            previous.data,
            changes,
            selected,
            checkpoints.at(-1)!,
          );
          const retained = new Set(
            replay.mapBindings.map((chain) => JSON.stringify(chain)),
          );
          inputs.mapBindings = inputs.mapBindings.filter((chain) =>
            retained.has(JSON.stringify(chain)),
          );
        }
        finishInputs(inputs, changes, previous.data, declaration.data);
      }
      messages.push(...localUpdates);
    }

    const delivered = new Map(previous?.deliveredComponents);
    for (const [id, component] of components) delivered.set(id, component);
    if (
      this.version === '1.0' &&
      hasUnsafeRowId(
        declaration.data,
        locals,
        components,
        scopes,
        () =>
          new Set([
            ...liveMaps,
            ...inputs.mapBindings.map((chain) => chain.at(-1)![2]),
          ]),
      )
    )
      throw new DeclarationError(
        'use a string for an integer row ID outside the safe range',
      );

    if (
      this.version === '1.0' &&
      (declaration.catalogId === BASIC_V1 ||
        declaration.catalogId === BASIC_CATALOG.id)
    ) {
      orderTemplateUpdates(messages, delivered, previous, inputs);
    }
    this.surfaces.set(surfaceId, {
      catalogId: declaration.catalogId,
      components,
      scopes,
      inputs,
      data: clone(declaration.data),
      locals,
      deliveredComponents: delivered,
    });
    return messages;
  }

  hasComponent(surfaceId: string, source: string): boolean | undefined {
    return this.surfaces.get(surfaceId)?.components.has(source);
  }

  matchesAction(
    surfaceId: string,
    source: string,
    eventName: string,
  ): boolean | undefined {
    const surface = this.surfaces.get(surfaceId);
    if (!surface) return undefined;
    const node = surface.components.get(source);
    if (!node) return false;
    if (![BASIC_CATALOG.id, BASIC_V1].includes(surface.catalogId)) return true;
    if (node.component !== 'Button') return false;
    const action = node.action as { event?: { name: string } } | undefined;
    return action?.event?.name === eventName;
  }

  syncData(surfaceId: string, data: JsonObject): void {
    const surface = this.surfaces.get(surfaceId);
    if (surface) {
      if (this.version === '1.0') {
        try {
          const retained = {
            ...emptyInputs(),
            rows: surface.inputs.rows,
            collections: surface.inputs.collections,
            mapBindings: surface.inputs.mapBindings,
          };
          retainTemplates(retained, surface.data, data);
          if (
            hasUnsafeRowId(
              data,
              surface.locals,
              surface.components,
              surface.scopes,
              () =>
                new Set(retained.mapBindings.map((chain) => chain.at(-1)![2])),
              retainedRows(retained, surface.data, data),
            )
          )
            return;
        } catch (cause) {
          if (!(cause instanceof DeclarationError)) throw cause;
          return;
        }
      }
      if (!equal(surface.data, data)) {
        // A sync confirms only changed values. Other hidden inputs
        // may still be needed by a later confirmation screen.
        const inputs = surface.inputs;
        retainTemplates(inputs, surface.data, data);
        const { sameOwners, sparsePositions, unambiguous } = ownerMatcher(
          inputs,
          surface.data,
          data,
          true,
        );
        const unchanged = (path: string, maps?: number[]) =>
          unambiguous(path) &&
          sameRecord(inputs, path, surface.data, data, maps) &&
          equal(lookup(surface.data, path), lookup(data, path));
        inputs.rows = retainedRows(inputs, surface.data, data);
        for (const path of inputs.paths)
          if (inputs.owners.has(path) || !unchanged(path))
            inputs.paths.delete(path);
        // An endpoint stands for the entire prefix of new positions.
        // Project each shared binding only once, at its furthest endpoint.
        const selected = new Map<
          string,
          Occurrence & { binding: string; end: number }
        >();
        for (const [path, chains] of inputs.owners) {
          for (const { chain, maps } of chains.values()) {
            const last = chain.at(-1);
            const binding = last?.relativeField
              ? path.slice(last.row.length)
              : path;
            let pattern = chain,
              end = -1;
            const pos = last && sparsePositions(last.row);
            if (last && pos) {
              pattern = [
                ...chain.slice(0, -1),
                { ...last, row: pos.collection },
              ];
              end = pos.end;
            }
            const key = JSON.stringify([binding, pattern, end >= 0, maps]);
            if ((selected.get(key)?.end ?? -2) < end)
              selected.set(key, { binding, end, chain, maps });
          }
        }
        // Rebuild relative ranges at every surviving parent. Keep the
        // original collection layout immutable until projection finishes.
        inputs.owners.clear();
        inputs.ranges.clear();
        for (const { binding, chain, maps } of selected.values()) {
          if (inputs.overflow) break;
          const projected = new Map<string, Owner[]>();
          const last = chain.at(-1);
          sameOwners(
            chain,
            maps,
            last?.relativeField ? last.row + binding : binding,
            projected,
          );
          for (const current of projected.values()) {
            const owner = current.at(-1);
            const target = owner?.relativeField ? owner.row + binding : binding;
            if (!unchanged(target, maps.target)) continue;
            inputs.paths.add(target);
            registerBinding(inputs, data, target, current, maps);
          }
        }
        indexMaps(inputs);
        // syncData is infallible. Never publish a partial projection.
        if (inputs.overflow)
          surface.inputs = { ...emptyInputs(), overflow: true };
      }
      surface.data = clone(data);
    }
  }

  close(surfaceId: string): A2UIMessage[] {
    if (!this.surfaces.delete(surfaceId)) return [];
    return [new SurfaceWire(surfaceId, this.version).delete()];
  }
}
