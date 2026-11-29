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

interface SurfaceSnapshot {
  create: CreateSurfaceMessage;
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

  apply(value: unknown): A2uiMessage {
    const parsed = A2uiMessageSchema.safeParse(value);
    if (!parsed.success || parsed.data.version !== 'v0.9') {
      const detail = parsed.success
        ? `unsupported version: ${parsed.data.version}`
        : parsed.error.issues[0]?.message;
      throw new Error(detail ?? 'invalid A2UI v0.9 message');
    }
    const message = parsed.data;
    assertMessageSurfaceId(message);

    if ('createSurface' in message) {
      const surfaceId = message.createSurface.surfaceId;
      if (this.surfaces.has(surfaceId))
        throw new Error(`surface already exists: ${JSON.stringify(surfaceId)}`);
      this.surfaces.set(surfaceId, {
        create: clone(message),
        components: new Map(),
        data: undefined,
        hasData: false,
      });
    } else if ('updateComponents' in message) {
      const { surfaceId, components } = message.updateComponents;
      const surface = this.surface(surfaceId);
      // Prepare the whole batch before changing the replay retained for new clients.
      const updates = components.map((component) => {
        if (typeof component.id !== 'string')
          throw new Error('component must contain a string id');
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
      surface.data = updateAtPointer(
        surface.data,
        update.path ?? '/',
        'value' in update,
        update.value,
      );
      surface.hasData = true;
    } else {
      this.surfaces.delete(message.deleteSurface.surfaceId);
    }

    return message;
  }

  messages(): A2uiMessage[] {
    const messages: A2uiMessage[] = [];
    for (const [surfaceId, surface] of this.surfaces) {
      messages.push(clone(surface.create));
      if (surface.components.size) {
        messages.push({
          version: 'v0.9',
          updateComponents: {
            surfaceId,
            components: [...surface.components.values()].map(clone),
          },
        });
      }
      if (surface.hasData) {
        const update: { surfaceId: string; path: string; value?: unknown } = {
          surfaceId,
          path: '/',
        };
        if (surface.data !== undefined) update.value = clone(surface.data);
        messages.push({ version: 'v0.9', updateDataModel: update });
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
