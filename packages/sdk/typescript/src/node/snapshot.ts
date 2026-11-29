import {
  assertMessageSurfaceId,
  withComponentType,
} from '@omochi-ui/core/browser';
import { updateAtPointer } from '@omochi-ui/core/data-model';
import { A2uiMessageSchema } from '@a2ui/web_core/v0_9';

import type { A2UIMessage } from '../types.js';

interface SurfaceSnapshot {
  create: A2UIMessage;
  components: Map<string, Record<string, unknown>>;
  data: unknown;
  hasData: boolean;
}

function clone<T>(value: T): T {
  return structuredClone(value);
}

export class A2uiSnapshot {
  private readonly surfaces = new Map<string, SurfaceSnapshot>();

  apply(value: A2UIMessage): void {
    const parsed = A2uiMessageSchema.safeParse(value);
    if (!parsed.success || parsed.data.version !== 'v0.9') {
      const detail = parsed.success
        ? `unsupported version: ${parsed.data.version}`
        : parsed.error.issues[0]?.message;
      throw new Error(detail ?? 'invalid A2UI v0.9 message');
    }
    const message = value as A2UIMessage;
    assertMessageSurfaceId(message);

    if ('createSurface' in message) {
      const create = message.createSurface as Record<string, unknown>;
      const surfaceId = create.surfaceId as string;
      if (this.surfaces.has(surfaceId))
        throw new Error(`surface already exists: ${JSON.stringify(surfaceId)}`);
      this.surfaces.set(surfaceId, {
        create: clone(message),
        components: new Map(),
        data: undefined,
        hasData: false,
      });
    } else if ('updateComponents' in message) {
      const update = message.updateComponents as Record<string, unknown>;
      const surface = this.surface(update.surfaceId as string);
      // Prepare the whole batch before changing the replay retained for new clients.
      const components = (update.components as Record<string, unknown>[]).map(
        (component) => {
          if (typeof component.id !== 'string')
            throw new Error('component must contain a string id');
          return [component.id, clone(component)] as const;
        },
      );
      for (const [id, component] of components)
        surface.components.set(
          id,
          withComponentType(component, surface.components.get(id)),
        );
    } else if ('updateDataModel' in message) {
      const update = message.updateDataModel as Record<string, unknown>;
      const surface = this.surface(update.surfaceId as string);
      surface.data = updateAtPointer(
        surface.data,
        typeof update.path === 'string' ? update.path : '/',
        'value' in update,
        update.value,
      );
      surface.hasData = true;
    } else {
      const deletion = message.deleteSurface as Record<string, unknown>;
      this.surfaces.delete(deletion.surfaceId as string);
    }
  }

  messages(): A2UIMessage[] {
    const messages: A2UIMessage[] = [];
    for (const [surfaceId, surface] of this.surfaces) {
      messages.push(clone(surface.create));
      if (surface.components.size) {
        messages.push({
          version: 'v0.9',
          updateComponents: {
            surfaceId,
            components: [...surface.components.values()].map(clone),
          },
        } as A2UIMessage);
      }
      if (surface.hasData) {
        const update: Record<string, unknown> = { surfaceId, path: '/' };
        if (surface.data !== undefined) update.value = clone(surface.data);
        messages.push({
          version: 'v0.9',
          updateDataModel: update,
        } as A2UIMessage);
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
