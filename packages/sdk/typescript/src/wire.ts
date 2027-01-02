import {
  validateReplayDepth,
  validateCatalog,
  validateBasicTree,
} from '@omochi-ui/core/browser';
import * as v1 from './v1.js';
import { BASIC_CATALOG, type WireSites } from './catalog.js';
import { DeclarationError } from './errors.js';
import type { WireVersion } from './types.js';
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
  constructor(
    readonly surfaceId: string,
    readonly version: WireVersion,
  ) {}

  create(catalogId: string): A2UIMessage {
    return {
      version: this.version,
      createSurface: {
        surfaceId: this.surfaceId,
        catalogId:
          this.version === '1.0' && catalogId === BASIC_CATALOG.id
            ? v1.BASIC_V1
            : catalogId,
        ...(this.version === 'v0.9' ? { sendDataModel: true } : {}),
      },
    };
  }

  components(components: JsonObject[]): A2UIMessage {
    return {
      version: this.version,
      updateComponents: { surfaceId: this.surfaceId, components },
    };
  }

  data(path: string, value?: JsonValue): A2UIMessage {
    const update: JsonObject = { surfaceId: this.surfaceId, path };
    if (this.version === '1.0') {
      const parts = path.slice(1).split('/');
      const bytes = (s: string) => new TextEncoder().encode(s).length;
      if (
        value === null ||
        (path === '/' &&
          (!value || typeof value !== 'object' || Array.isArray(value))) ||
        bytes(path) > 8192 ||
        parts.length > 124 ||
        (path !== '/' &&
          parts.some(
            (part) =>
              !part ||
              bytes(part.replaceAll('~1', '/').replaceAll('~0', '~')) > 1024 ||
              ['__proto__', 'constructor', 'prototype'].includes(part),
          ))
      )
        throw new DeclarationError('unrepresentable data patch');
      try {
        validateReplayDepth(
          value ?? null,
          3 + (path === '/' ? 0 : parts.length),
        );
      } catch (cause) {
        throw new DeclarationError(
          'unrepresentable data patch: ' + String(cause),
        );
      }
    }
    if (value !== undefined || this.version === '1.0')
      update.value = value ?? null;
    return { version: this.version, updateDataModel: update };
  }

  delete(): A2UIMessage {
    return {
      version: this.version,
      deleteSurface: { surfaceId: this.surfaceId },
    };
  }
}

export function flatten(
  version: WireVersion,
  root: NodeIR,
  catalogId: string,
  sites?: WireSites,
) {
  const modern = version === '1.0';
  if (modern && root.key !== 'root')
    throw new DeclarationError('expected root component');
  const result = new Map<string, JsonObject>();
  // Detach each destination container once, even for thousands of sibling slots.
  const detached = new WeakSet<object>();
  const setPointer = (
    object: JsonObject,
    pointer: string,
    value: JsonValue,
  ): void => {
    const parts = pointer
      .split('/')
      .slice(1)
      .map((part) => part.replaceAll('~1', '/').replaceAll('~0', '~'));
    if (modern && ['id', 'component', '@catalogId'].includes(parts[0] ?? ''))
      throw new DeclarationError('reserved slot');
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
          ? detached.has(existing)
            ? existing
            : Array.isArray(existing)
              ? [...existing]
              : { ...existing }
          : isIndex(nextPart)
            ? []
            : {};
      detached.add(next);
      if (Array.isArray(target)) target[Number(part)] = next;
      else setOwn(target, part, next);
      target = next;
    }
    const last = parts.at(-1)!;
    if (Array.isArray(target)) target[indexOf(last)] = value;
    else setOwn(target, last, value);
  };
  const scopes = new Map<string, v1.IndexScope>();
  const visit = (node: NodeIR): string => {
    const scope: v1.IndexScope = {
      usesIndex: false,
      submitted: [],
      children: [],
      templates: [],
    };
    const id = modern ? v1.componentId(node.key) : node.key;
    const props = structuredClone(node.props);
    if (modern)
      for (const slot of node.slots ?? []) setPointer(props, slot.path, null);
    const value: JsonObject = {
      id,
      component: node.component,
      ...(modern
        ? v1.properties(
            props,
            node,
            catalogId === BASIC_CATALOG.id ? v1.BASIC_V1 : catalogId,
            scope,
            sites,
          )
        : props),
    };
    if (modern && [BASIC_CATALOG.id, v1.BASIC_V1].includes(catalogId))
      v1.basic(node.component, value);
    if (modern) v1.validateChecks(value);
    for (const slot of node.slots ?? []) {
      validateSlot(slot);
      const ids = slot.nodes.map(visit);
      if (modern) {
        const template =
          slot.kind === 'template' ||
          (slot.path === '/children/componentId' &&
            ['List', 'Column', 'Row'].includes(node.component) &&
            [BASIC_CATALOG.id, v1.BASIC_V1].includes(catalogId));
        if (template) {
          const path =
            slot.kind === 'template'
              ? slot.dataPath
              : (value.children as JsonObject).path;
          if (typeof path !== 'string')
            throw new DeclarationError('missing template path');
          for (const id of ids) scope.templates.push([id, path]);
        } else for (const id of ids) scope.children.push(id);
      }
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
    if (modern && result.has(id))
      throw new DeclarationError('duplicate component key ' + node.key);
    if (modern) {
      try {
        validateReplayDepth(value, 4);
        validateCatalog(
          value,
          catalogId === BASIC_CATALOG.id ? v1.BASIC_V1 : catalogId,
        );
      } catch (cause) {
        throw new DeclarationError(String(cause));
      }
      scopes.set(id, scope);
    }
    result.set(id, value);
    return id;
  };
  visit(root);
  if (modern) v1.validateIndexScopes(scopes);
  if (modern && [BASIC_CATALOG.id, v1.BASIC_V1].includes(catalogId)) {
    try {
      validateBasicTree(result, (id) => scopes.get(id)?.hintedChecks);
      for (const scope of scopes.values()) delete scope.hintedChecks;
    } catch (cause) {
      throw new DeclarationError(String(cause));
    }
  }
  return { components: result, scopes };
}
