import { rendererBatch } from './messages.js';
import {
  SessionFault,
  jsonBytes,
  planDataPatch,
  MAX_JSON_DEPTH,
  type V1Message,
  type RenderBudget,
} from '@omochi-ui/core/browser';
import type { MessageProcessor, ComponentApi } from '@a2ui/web_core';

/** Normalize server patches against the live model, preserving unrelated form drafts. */
export function applyDirectDataPatch<T extends ComponentApi>(
  processor: MessageProcessor<T>,
  message: V1Message,
  budget?: RenderBudget,
): void {
  if (!('updateDataModel' in message)) throw new SessionFault('RenderError');
  const update = message.updateDataModel;
  const surface = processor.model.surfacesMap.get(update.surfaceId);
  if (!surface) throw new SessionFault('RenderError');

  const plan = planDataPatch(
    surface.dataModel.get('/'),
    update.path ?? '/',
    update.value !== null,
    update.value,
    true,
  );
  if (plan.maxDepth + 2 > MAX_JSON_DEPTH)
    throw new SessionFault('ProtocolError');
  const normalized = {
    version: '1.0' as const,
    updateDataModel: { surfaceId: update.surfaceId, path: '/' },
  };
  const release = budget?.reserve(
    jsonBytes(normalized) + (plan.byteSize ? 9 + plan.byteSize : 0),
  );
  try {
    processor.processMessages([
      {
        ...normalized,
        updateDataModel: {
          ...normalized.updateDataModel,
          value: plan.materialize(),
        },
      },
    ]);
  } finally {
    release?.();
  }
}

export function applyDirectCreate<T extends ComponentApi>(
  processor: MessageProcessor<T>,
  message: V1Message,
  budget?: RenderBudget,
): void {
  if (!('createSurface' in message)) throw new SessionFault('RenderError');
  const release = budget?.reserve(jsonBytes(message));
  try {
    processor.processMessages(rendererBatch(message));
  } finally {
    release?.();
  }
}
