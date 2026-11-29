import {
  ButtonApi,
  type A2uiClientAction,
  type A2uiMessage,
} from '@a2ui/web_core/v0_9';
import type { Processor } from './a2ui.js';
import {
  mergeObjectsFunction,
  nullInputFunction,
  objectFromEntriesFunction,
} from './expressions.js';

export function isA2uiMessage(value: unknown): value is A2uiMessage {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const object = value as Record<string, unknown>;
  if (object.version !== 'v0.9') return false;
  return (
    [
      'createSurface',
      'updateComponents',
      'updateDataModel',
      'deleteSurface',
    ].filter((key) => key in object).length === 1
  );
}
export function messageSurfaceId(message: A2uiMessage): string {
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
      call: objectFromEntriesFunction.name,
      args: { entries },
      returnType: 'object',
    };
  }
  return Object.fromEntries(entries);
}

function prepareContextValue(value: unknown) {
  if (value === null)
    return { call: 'omochiNull', args: {}, returnType: 'any' };
  if (
    value &&
    typeof value === 'object' &&
    !Array.isArray(value) &&
    !Object.hasOwn(value, 'path') &&
    !Object.hasOwn(value, 'call')
  )
    return {
      call: 'omochiMergeObjects',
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
  return {
    ...message,
    updateComponents: {
      ...message.updateComponents,
      components: message.updateComponents.components.map((component) => {
        const action = component.action as
          { event?: { context?: Record<string, unknown> } } | undefined;
        if (!action?.event?.context) return component;
        let supportsEntries = true;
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
          // Web Core v0.9 resolves calls against the surface's default catalog.
          const functions = surface.defaultCatalog?.functions;
          if (
            componentCatalog?.components.get('Button')?.schema !==
              ButtonApi.schema ||
            functions?.get(mergeObjectsFunction.name) !==
              mergeObjectsFunction ||
            functions.get(nullInputFunction.name) !== nullInputFunction
          )
            return component;
          supportsEntries =
            functions.get(objectFromEntriesFunction.name) ===
            objectFromEntriesFunction;
        }
        const context = Object.fromEntries(
          Object.entries(action.event.context).map(([name, value]) => [
            name,
            prepareContextValue(
              name === 'input' && supportsEntries
                ? preserveActionKeys(value)
                : value,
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
