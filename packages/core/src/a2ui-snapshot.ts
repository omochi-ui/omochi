import {
  assertMessageSurfaceId,
  withComponentType,
} from './surface-message.js';
import { updateAtPointer } from './data-model.js';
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

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

export function validateReplayDepth(value: unknown, depth = 2): void {
  if (value && typeof value === 'object') {
    if (depth >= 127) throw new Error('replay depth exceeded');
    for (const child of Object.values(value))
      validateReplayDepth(child, depth + 1);
  }
}
const identifier = /^[_\p{XID_Start}]\p{XID_Continue}*$/u;
export function validMetadata(value: unknown) {
  return (
    record(value) &&
    Object.keys(value).every((k) => k === 'extensions') &&
    (!('extensions' in value) ||
      (record(value.extensions) &&
        Object.keys(value.extensions).every((k) => identifier.test(k))))
  );
}
export function validateCatalog(
  node: Record<string, unknown>,
  catalog: string,
) {
  if ('@catalogId' in node && node['@catalogId'] !== catalog)
    throw new Error('component catalog mismatch');
  function calls(v: unknown): void {
    if (Array.isArray(v)) v.forEach(calls);
    else if (record(v)) {
      if ('@call' in v && 'catalogId' in v && v.catalogId !== catalog)
        throw new Error('function catalog mismatch');
      Object.values(v).forEach(calls);
    }
  }
  for (const [k, v] of Object.entries(node)) if (k !== '@metadata') calls(v);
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

export function parseSurfaceMessage(value: unknown): Message {
  if (!record(value) || value.version !== '1.0') {
    const parsed = A2uiMessageSchema.safeParse(value);
    if (!parsed.success || parsed.data.version !== 'v0.9')
      throw new Error(
        parsed.success
          ? 'unsupported version'
          : (parsed.error.issues[0]?.message ?? 'invalid A2UI v0.9 message'),
      );
    return value as A2uiMessage;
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
  if (kind === 'updateComponents' || 'components' in payload) {
    if (!Array.isArray(payload.components) || !payload.components.length)
      throw new Error('expected components');
    const ids = new Set<string>();
    for (const node of payload.components) {
      if (
        !record(node) ||
        typeof node.id !== 'string' ||
        !/^[_\p{XID_Start}]\p{XID_Continue}*$/u.test(node.id) ||
        ids.has(node.id) ||
        typeof node.component !== 'string' ||
        !identifier.test(node.component) ||
        node.component === 'Surface' ||
        ('@accessibility' in node &&
          (!record(node['@accessibility']) ||
            ('live' in node['@accessibility'] &&
              !['assertive', 'polite', 'off'].includes(
                node['@accessibility'].live as string,
              ))))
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
  return value as V1Message;
}

interface SurfaceSnapshot {
  create: CreateSurfaceMessage | { version: '1.0'; createSurface: Create };
  components: Map<string, Record<string, unknown>>;
  data: unknown;
  hasData: boolean;
}

function clone<T>(value: T): T {
  return structuredClone(value);
}

/** Materializes one shared A2UI stream so a new renderer can join without replaying its history. */
export class A2uiSnapshot {
  private readonly surfaces = new Map<string, SurfaceSnapshot>();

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
      const create = clone(message);
      const initial =
        create.version === '1.0' ? create.createSurface : undefined;
      const components = new Map(
        initial?.components?.map((node) => [node.id, node]),
      );
      const data = initial?.dataModel;
      if (initial) validateReplayDepth(data);
      if (initial) {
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
        update.value,
        modern,
      );
      if (modern) validateReplayDepth(candidate);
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
