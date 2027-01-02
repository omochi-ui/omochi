import { DeclarationError } from './errors.js';
import { setOwn } from './json.js';
import type {
  A2UIMessage,
  JsonObject,
  JsonValue,
  NodeIR,
  SlotIR,
} from './types.js';

export function validateSlot(slot: SlotIR): void {
  if (slot.kind === 'list') return;
  if (slot.kind !== 'single' && slot.kind !== 'template')
    throw new DeclarationError('unknown slot kind');
  if (slot.nodes.length !== 1)
    throw new DeclarationError(
      `${slot.kind} slot ${slot.path} requires exactly one child`,
    );
  if (
    slot.kind === 'template' &&
    (typeof slot.dataPath !== 'string' || !slot.dataPath)
  )
    throw new DeclarationError('template slot requires dataPath');
}

export class SurfaceWire {
  constructor(readonly surfaceId: string) {}

  create(catalogId: string): A2UIMessage {
    return {
      version: 'v0.9',
      createSurface: {
        surfaceId: this.surfaceId,
        catalogId,
        sendDataModel: true,
      },
    };
  }

  components(components: JsonObject[]): A2UIMessage {
    return {
      version: 'v0.9',
      updateComponents: { surfaceId: this.surfaceId, components },
    };
  }

  data(path: string, value?: JsonValue): A2UIMessage {
    const update: JsonObject = { surfaceId: this.surfaceId, path };
    if (value !== undefined) update.value = value;
    return { version: 'v0.9', updateDataModel: update };
  }

  delete(): A2UIMessage {
    return { version: 'v0.9', deleteSurface: { surfaceId: this.surfaceId } };
  }
}

// Component ids are surface-scoped and A2UI requires the root id to be "root".
const componentId = (_surfaceId: string, key: string): string => key;

export function flatten(
  surfaceId: string,
  root: NodeIR,
): Map<string, JsonObject> {
  const result = new Map<string, JsonObject>();
  const setPointer = (
    object: JsonObject,
    pointer: string,
    value: JsonValue,
  ): void => {
    const parts = pointer
      .split('/')
      .slice(1)
      .map((part) => part.replaceAll('~1', '/').replaceAll('~0', '~'));
    if (!pointer.startsWith('/') || !parts.length)
      throw new DeclarationError('slot path must be a non-root JSON Pointer');
    const isIndex = (s: string) => /^(0|[1-9][0-9]*)$/.test(s);
    function indexOf(s: string) {
      if (!isIndex(s) || Number(s) >= 100_000)
        throw new DeclarationError('invalid array slot index');
      return Number(s);
    }
    let target: JsonObject | JsonValue[] = object;
    for (const [index, part] of parts.slice(0, -1).entries()) {
      const nextPart = parts[index + 1]!;
      if (Array.isArray(target)) indexOf(part);
      const existing: JsonValue | undefined = Object.hasOwn(target, part)
        ? Array.isArray(target)
          ? target[Number(part)]
          : target[part]
        : undefined;
      if (existing != null && typeof existing !== 'object')
        throw new DeclarationError('invalid slot parent');
      const next: JsonObject | JsonValue[] =
        existing !== null && typeof existing === 'object'
          ? existing
          : isIndex(nextPart)
            ? []
            : {};
      if (Array.isArray(target)) target[Number(part)] = next;
      else setOwn(target, part, next);
      target = next;
    }
    const last = parts.at(-1)!;
    if (Array.isArray(target)) target[indexOf(last)] = value;
    else setOwn(target, last, value);
  };
  const visit = (node: NodeIR): string => {
    const id = componentId(surfaceId, node.key);
    const value: JsonObject = {
      id,
      component: node.component,
      ...structuredClone(node.props),
    };
    for (const slot of node.slots ?? []) {
      validateSlot(slot);
      const ids = slot.nodes.map(visit);
      if (slot.kind === 'single') {
        setPointer(value, slot.path, ids[0]!);
      } else if (slot.kind === 'template') {
        setPointer(value, slot.path, {
          componentId: ids[0]!,
          path: slot.dataPath!,
        });
      } else {
        setPointer(value, slot.path, ids);
      }
    }
    result.set(id, value);
    return id;
  };
  visit(root);
  return result;
}
