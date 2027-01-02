import {
  SessionFault,
  MAX_JSON_DEPTH,
  jsonBytes,
  jsonStringBytes,
  measureJson,
  materializeJson,
  planDataPatch,
  splitRouteId,
  ownComponentType,
  type A2uiMessage as LegacyMessage,
  type V1Message,
  validateCatalog,
  basicCatalog,
  validateBasicTree,
  validateTemplatePaths,
  type ClientMessage,
  type ParsedSurfaceMessage,
  type CreateSurfaceMessage,
} from '@omochi-ui/core/browser';
import {
  LIMITS,
  type DeliveryPool,
  type Reservation,
  type SnapshotPool,
} from './budget.js';

export type { DeliveryPool, Reservation, SnapshotPool } from './budget.js';

type A2uiMessage = LegacyMessage | V1Message;
type Create =
  CreateSurfaceMessage | Extract<V1Message, { createSurface: unknown }>;
interface Surface {
  readonly create: Create;
  readonly components: ReadonlyMap<string, Record<string, unknown>>;
  readonly data: unknown;
  readonly hasData: boolean;
  readonly byteSize: number;
}

function freezeTree<T>(value: T): T {
  if (value !== null && typeof value === 'object' && !Object.isFrozen(value)) {
    for (const child of Object.values(value)) freezeTree(child);
    Object.freeze(value);
  }
  return value;
}
function owned<T>(value: T): T {
  return freezeTree(materializeJson(value) as T);
}
const rootMessage = (
  surfaceId: string,
  data?: unknown,
  version: Create['version'] = 'v0.9',
): A2uiMessage =>
  version === '1.0'
    ? { version, updateDataModel: { surfaceId, path: '/', value: data } }
    : {
        version: 'v0.9',
        updateDataModel: {
          surfaceId,
          path: '/',
          ...(data === undefined ? {} : { value: data }),
        },
      };
function componentBytes(
  version: Create['version'],
  id: string,
  values: Iterable<Record<string, unknown>>,
): number {
  let count = 0;
  let bytes = 0;
  for (const component of values) {
    const measured = measureJson(component);
    if (measured.maxDepth + 3 > MAX_JSON_DEPTH)
      throw new SessionFault('ProtocolError');
    bytes += measured.byteSize + (count++ ? 1 : 0);
  }
  return count
    ? jsonBytes({
        version,
        updateComponents: { surfaceId: id, components: [] },
      }) + bytes
    : 0;
}
function dataBytes(
  version: Create['version'],
  id: string,
  present: boolean,
  bytes: number,
  depth: number,
): number {
  if (depth + 2 > MAX_JSON_DEPTH) throw new SessionFault('ProtocolError');
  return (
    jsonBytes({ version, updateDataModel: { surfaceId: id, path: '/' } }) +
    (present ? 9 + bytes : 0)
  );
}
function surfaceBytes(id: string, surface: Omit<Surface, 'byteSize'>): number {
  const data = measureJson(surface.data);
  return (
    jsonBytes(surface.create) +
    componentBytes(surface.create.version, id, surface.components.values()) +
    (surface.hasData
      ? dataBytes(
          surface.create.version,
          id,
          surface.data !== undefined,
          data.byteSize,
          data.maxDepth,
        )
      : 0)
  );
}

/** Browser-only retained-state admission. All candidate copies follow reservation. */
export class BoundedSnapshot {
  private surfaces = new Map<string, Surface>();
  private reservation: Reservation | null = null;
  private bytes = 0;
  private disposed = false;
  constructor(
    private readonly pools: { snapshots: SnapshotPool; delivery: DeliveryPool },
  ) {}
  get byteSize(): number {
    return this.bytes;
  }

  acceptsClient(id: string, message: ClientMessage): boolean {
    const surface = this.surfaces.get(id);
    if (!surface || surface.create.version !== message.version) return false;
    if (message.version !== '1.0' || !('action' in message)) return true;
    const { catalogId, sourceComponentId } = message.action;
    return (
      (catalogId === undefined ||
        catalogId === surface.create.createSurface.catalogId) &&
      surface.components.has(sourceComponentId)
    );
  }

  version(id: string) {
    return this.surfaces.get(id)?.create.version;
  }
  apply(message: ParsedSurfaceMessage): void {
    this.assertLive();
    // Inputs were schema-validated at the stream boundary. Inspect without copying.
    measureJson(message);
    let id: string;
    let candidateBytes: number;
    let build: () => Surface | null;
    if ('createSurface' in message) {
      id = message.createSurface.surfaceId;
      if (this.surfaces.has(id)) throw new SessionFault('ProtocolError');
      if (message.version === '1.0') {
        const {
          components = [],
          dataModel,
          ...createSurface
        } = message.createSurface;
        const create = { version: message.version, createSurface };
        const measured = measureJson(dataModel);
        candidateBytes =
          jsonBytes(create) +
          componentBytes(message.version, id, components) +
          (dataModel === undefined
            ? 0
            : dataBytes(
                message.version,
                id,
                true,
                measured.byteSize,
                measured.maxDepth,
              ));
        build = () => ({
          create: owned(create),
          components: new Map(components.map((c) => [c.id, owned(c)])),
          data: owned(dataModel),
          hasData: dataModel !== undefined,
          byteSize: candidateBytes,
        });
      } else {
        candidateBytes = jsonBytes(message);
        build = () => ({
          create: owned(message),
          components: new Map(),
          data: undefined,
          hasData: false,
          byteSize: candidateBytes,
        });
      }
    } else if ('deleteSurface' in message) {
      id = message.deleteSurface.surfaceId;
      if (!this.surfaces.has(id)) return;
      if (this.version(id) !== message.version)
        throw new SessionFault('ProtocolError');
      candidateBytes = 0;
      build = () => null;
    } else {
      id =
        'updateComponents' in message
          ? message.updateComponents.surfaceId
          : message.updateDataModel.surfaceId;
      const old = this.surfaces.get(id);
      if (!old || old.create.version !== message.version)
        throw new SessionFault('ProtocolError');
      if ('updateComponents' in message) {
        // The stream validates the message shape. These nodes can only be
        // checked against their catalog once the target surface is known.
        if (message.version === '1.0') {
          try {
            for (const node of message.updateComponents.components)
              validateCatalog(node, old.create.createSurface.catalogId);
          } catch {
            throw new SessionFault('ProtocolError');
          }
        }
        // Only this bounded input overlay is allocated before admission, not the merged map/list.
        const overlay = new Map<string, Record<string, unknown>>();
        const inherited = new Map<string, string>();
        for (const component of message.updateComponents.components) {
          const key = component.id;
          if (Object.hasOwn(component, 'component')) {
            inherited.delete(key);
          } else if (!inherited.has(key)) {
            const type = ownComponentType(
              overlay.get(key) ?? old.components.get(key),
            );
            if (type !== undefined) inherited.set(key, type);
          }
          overlay.set(key, component);
        }
        function* components() {
          for (const [key, value] of old!.components)
            yield overlay.get(key) ?? value;
          for (const [key, value] of overlay)
            if (!old!.components.has(key)) yield value;
        }
        candidateBytes =
          old.byteSize -
          componentBytes(message.version, id, old.components.values()) +
          componentBytes(message.version, id, components());
        // Every definition already has an id, so an inherited field adds one comma.
        for (const type of inherited.values())
          candidateBytes += ',"component":'.length + jsonStringBytes(type);
        build = () => {
          const merged = new Map(old.components);
          for (const [key, value] of overlay) {
            const type = inherited.get(key);
            merged.set(
              key,
              owned(type === undefined ? value : { ...value, component: type }),
            );
          }
          return { ...old, components: merged, byteSize: candidateBytes };
        };
      } else {
        const update = message.updateDataModel;
        const plan = planDataPatch(
          old.data,
          update.path ?? '/',
          message.version === '1.0'
            ? update.value !== null
            : Object.hasOwn(update, 'value'),
          update.value,
          message.version === '1.0',
        );
        const previous = measureJson(old.data);
        const oldBytes = old.hasData
          ? dataBytes(
              message.version,
              id,
              old.data !== undefined,
              previous.byteSize,
              previous.maxDepth,
            )
          : 0;
        // Undefined root is the only zero-sized JSON value.
        candidateBytes =
          old.byteSize -
          oldBytes +
          dataBytes(
            message.version,
            id,
            plan.byteSize !== 0,
            plan.byteSize,
            plan.maxDepth,
          );
        build = () => ({
          ...old,
          data: freezeTree(plan.materialize()),
          hasData: true,
          byteSize: candidateBytes,
        });
      }
    }
    const total =
      this.bytes - (this.surfaces.get(id)?.byteSize ?? 0) + candidateBytes;
    if (total > LIMITS.snapshot || total > this.pools.snapshots.availableBytes)
      throw new SessionFault('CapacityExceeded');
    const reservation = this.pools.snapshots.reserve(total);
    try {
      const candidate = build();
      // Check the candidate before publishing its state and reservation.
      if (
        candidate &&
        message.version === '1.0' &&
        candidate.create.createSurface.catalogId === basicCatalog
      ) {
        try {
          if ('createSurface' in message || 'updateComponents' in message)
            validateBasicTree(candidate.components);
          validateTemplatePaths(candidate.components, candidate.data);
        } catch {
          throw new SessionFault('ProtocolError');
        }
      }
      if (candidate && surfaceBytes(id, candidate) !== candidateBytes)
        throw new SessionFault('ProtocolError');
      const surfaces = new Map(this.surfaces);
      if (candidate) surfaces.set(id, candidate);
      else surfaces.delete(id);
      const previous = this.reservation;
      this.surfaces = surfaces;
      this.bytes = total;
      this.reservation = reservation;
      previous?.release();
    } catch (error) {
      reservation.release();
      throw error;
    }
  }

  renderPayload(routePrefix: string): {
    messages: A2uiMessage[];
    release(): void;
  } {
    this.assertLive();
    if (!routePrefix.endsWith('/') || !splitRouteId(routePrefix.slice(0, -1)))
      throw new SessionFault('ProtocolError');
    let bytes = this.bytes;
    for (const [id, surface] of this.surfaces) {
      const routed = routePrefix + id;
      const difference = jsonStringBytes(routed) - jsonStringBytes(id);
      bytes +=
        difference *
        (1 + Number(surface.components.size > 0) + Number(surface.hasData));
      if (surface.create.version !== '1.0')
        bytes += jsonBytes(rootMessage(routed));
      if (bytes > LIMITS.delivery) throw new SessionFault('CapacityExceeded');
    }
    const reservation = this.pools.delivery.acquire(bytes);
    const messages: A2uiMessage[] = [];
    try {
      for (const [id, surface] of this.surfaces) {
        const surfaceId = routePrefix + id;
        const create = materializeJson(surface.create) as Create;
        create.createSurface.surfaceId = surfaceId;
        const { version } = create;
        messages.push(create);
        if (version !== '1.0') messages.push(rootMessage(surfaceId));
        if (surface.components.size)
          messages.push({
            version,
            updateComponents: {
              surfaceId,
              components: [...surface.components.values()].map(
                (value) =>
                  materializeJson(value) as Record<string, unknown> & {
                    id: string;
                  },
              ),
            },
          } as A2uiMessage);
        if (surface.hasData)
          messages.push(
            rootMessage(surfaceId, materializeJson(surface.data), version),
          );
      }
      if (
        messages.reduce((sum, message) => sum + jsonBytes(message), 0) !== bytes
      )
        throw new SessionFault('ProtocolError');
      return {
        messages,
        release: () => {
          messages.length = 0;
          reservation.release();
        },
      };
    } catch (error) {
      reservation.release();
      throw error;
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.surfaces.clear();
    this.reservation?.release();
    this.reservation = null;
    this.bytes = 0;
  }
  private assertLive(): void {
    if (this.disposed) throw new SessionFault('InvalidState');
  }
}
