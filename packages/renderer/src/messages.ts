import {
  ButtonApi,
  type A2uiClientAction,
  type A2uiMessage,
} from '@a2ui/web_core/v0_9';
import type { Processor } from './a2ui.js';
import { mergeObjectsFunction, nullInputFunction } from './expressions.js';

import { parseSurfaceMessage, type V1Message } from '@omochi-ui/core/browser';
export type ServerMessage = A2uiMessage | V1Message;
export function isA2uiMessage(value: unknown): value is ServerMessage {
  if (!value || typeof value !== 'object') return false;
  const object = value as Record<string, unknown>;
  if (object.version === '1.0') {
    try {
      parseSurfaceMessage(value);
      return true;
    } catch {
      return false;
    }
  }
  return (
    object.version === 'v0.9' &&
    [
      'createSurface',
      'updateComponents',
      'updateDataModel',
      'deleteSurface',
    ].filter((key) => key in object).length === 1
  );
}
export function messageSurfaceId(message: ServerMessage): string {
  if ('createSurface' in message) return message.createSurface.surfaceId;
  if ('updateComponents' in message) return message.updateComponents.surfaceId;
  if ('updateDataModel' in message) return message.updateDataModel.surfaceId;
  return message.deleteSurface.surfaceId;
}
export function createActionMessage(
  action: A2uiClientAction,
  clientDataModel: unknown,
) {
  return {
    version: 'v0.9' as const,
    action,
    metadata: {
      a2uiClientDataModel: clientDataModel ?? { version: 'v0.9', surfaces: {} },
    },
  };
}

/** Express Omochi's object-valued action context using the catalog extension. */
export function prepareRendererMessage(message: A2uiMessage): A2uiMessage {
  return prepareSurfaceMessage(message);
}

/** Web Core assigns dynamic object fields into plain objects during evaluation. */
function preserveActionKeys(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(preserveActionKeys);
  if (!value || typeof value !== 'object') return value;
  const entries = Object.entries(value).map(([key, item]) => [
    key,
    preserveActionKeys(item),
  ]);
  if (Object.hasOwn(value, '__proto__')) {
    return {
      call: mergeObjectsFunction.name,
      args: { entries },
      returnType: 'object',
    };
  }
  return Object.fromEntries(entries);
}

function prepareContextValue(
  value: unknown,
  supportsObjects: boolean,
  supportsNull: boolean,
) {
  if (value === null && supportsNull)
    return { call: nullInputFunction.name, args: {}, returnType: 'any' };
  if (
    supportsObjects &&
    value &&
    typeof value === 'object' &&
    !Array.isArray(value) &&
    !Object.hasOwn(value, 'path') &&
    !Object.hasOwn(value, 'call')
  )
    return {
      call: mergeObjectsFunction.name,
      args: { objects: [value] },
      returnType: 'object',
    };
  return value;
}

export function prepareSurfaceMessage(
  message: A2uiMessage,
  model?: Processor['model'],
): A2uiMessage {
  if (!('updateComponents' in message)) return message;
  const surface = model?.getSurface(message.updateComponents.surfaceId);
  // Web Core v0.9 resolves calls against the surface's default catalog.
  const functions = surface?.defaultCatalog?.functions;
  const supportsObjects =
    !surface ||
    functions?.get(mergeObjectsFunction.name) === mergeObjectsFunction;
  const supportsNull =
    !surface || functions?.get(nullInputFunction.name) === nullInputFunction;
  if (!supportsObjects && !supportsNull) return message;
  return {
    ...message,
    updateComponents: {
      ...message.updateComponents,
      components: message.updateComponents.components.map((component) => {
        const action = component.action as
          { event?: { context?: Record<string, unknown> } } | undefined;
        if (!action?.event?.context) return component;
        if (surface) {
          const existing = surface.componentsModel.get(component.id);
          if ((component.component ?? existing?.type) !== 'Button')
            return component;
          const componentCatalog =
            typeof component.catalogId === 'string' && component.catalogId
              ? surface.availableCatalogs.get(component.catalogId)
              : existing?.type === 'Button'
                ? existing.catalog
                : surface.defaultCatalog;
          if (
            componentCatalog?.components.get('Button')?.schema !==
            ButtonApi.schema
          )
            return component;
        }
        const context = Object.fromEntries(
          Object.entries(action.event.context).map(([name, value]) => [
            name,
            prepareContextValue(
              name === 'input' && supportsObjects
                ? preserveActionKeys(value)
                : value,
              supportsObjects,
              supportsNull,
            ),
          ]),
        );
        return {
          ...component,
          action: { ...action, event: { ...action.event, context } },
        };
      }),
    },
  };
}

// Web Core 0.18 applies inline data one property at a time, dropping nulls.
// Install the entire object before constructing any bound component.
export function rendererBatch(message: ServerMessage): ServerMessage[] {
  if (
    message.version !== '1.0' ||
    !('createSurface' in message) ||
    !message.createSurface.dataModel
  )
    return [
      message.version === '1.0' ? message : prepareRendererMessage(message),
    ];
  const { components, dataModel, ...createSurface } = message.createSurface;
  const { surfaceId } = createSurface;
  const batch: V1Message[] = [
    { version: '1.0', createSurface },
    {
      version: '1.0',
      updateDataModel: { surfaceId, path: '/', value: dataModel },
    },
  ];
  if (components)
    batch.push({ version: '1.0', updateComponents: { surfaceId, components } });
  return batch;
}
