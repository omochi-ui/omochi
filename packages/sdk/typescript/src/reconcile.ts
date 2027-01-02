import {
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
import { BASIC_CATALOG, type WireSites } from './catalog.js';
import { BASIC_V1 } from './v1.js';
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
  deliveredComponents: Map<string, JsonObject>;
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

function dataDiff(
  before: JsonValue,
  after: JsonValue,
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
    const keys = [
      ...new Set([...Object.keys(left), ...Object.keys(right)]),
    ].sort();
    return keys.flatMap((key) => {
      const escaped = key.replaceAll('~', '~0').replaceAll('/', '~1');
      const childPath = `${path}/${escaped}`;
      if (!Object.hasOwn(right, key)) return [{ path: childPath }];
      if (!Object.hasOwn(left, key))
        return [{ path: childPath, value: clone(right[key]!) }];
      return dataDiff(left[key]!, right[key]!, childPath);
    });
  }
  return [{ path: path || '/', value: clone(after) }];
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
  reorderData = true,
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
            (!reorderData ||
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
      for (const change of dataDiff(previous.data, declaration.data)) {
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
        else locals[key] = before;
      }
    }

    const delivered = new Map(previous?.deliveredComponents);
    for (const [id, component] of components) delivered.set(id, component);
    if (
      this.version === '1.0' &&
      (declaration.catalogId === BASIC_V1 ||
        declaration.catalogId === BASIC_CATALOG.id)
    )
      orderTemplateUpdates(messages, delivered, previous);
    this.surfaces.set(surfaceId, {
      catalogId: declaration.catalogId,
      components,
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
    if (surface) surface.data = clone(data);
  }

  close(surfaceId: string): A2UIMessage[] {
    if (!this.surfaces.delete(surfaceId)) return [];
    return [new SurfaceWire(surfaceId, this.version).delete()];
  }
}
