import type { ActionPayload } from '@a2ui/web_core';
import { parseSurfaceMessage, type V1Message } from '@omochi-ui/core/browser';
export type ServerMessage = V1Message;
export function isA2uiMessage(value: unknown): value is ServerMessage {
  try {
    parseSurfaceMessage(value);
    return true;
  } catch {
    return false;
  }
}
export function messageSurfaceId(message: ServerMessage): string {
  if ('createSurface' in message) return message.createSurface.surfaceId;
  if ('updateComponents' in message) return message.updateComponents.surfaceId;
  if ('updateDataModel' in message) return message.updateDataModel.surfaceId;
  return message.deleteSurface.surfaceId;
}
export function createActionMessage(action: ActionPayload) {
  const {
    name,
    surfaceId,
    sourceComponentId,
    timestamp,
    context,
    userMessage,
    catalogId,
    metadata,
  } = action;
  return {
    version: '1.0' as const,
    action: {
      name,
      surfaceId,
      sourceComponentId,
      timestamp,
      context,
      ...(userMessage === undefined ? {} : { userMessage }),
      ...(catalogId === undefined ? {} : { catalogId }),
      ...(metadata === undefined ? {} : { metadata }),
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
    return [message];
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
