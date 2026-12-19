import { validateComponentCatalog } from './catalog.js';
import { rendererBatch } from './messages.js';
import {
  SessionFault,
  jsonBytes,
  planDataPatch,
  MAX_JSON_DEPTH,
  type V1Message,
  type RenderBudget,
} from '@omochi-ui/core/browser';
import { guardTemplateData, validateExpansion } from './expansion.js';
import { MessageProcessor, type ComponentApi } from '@a2ui/web_core';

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
    guardTemplateData(surface);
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
    const batch = rendererBatch(message);
    const { surfaceId, components, dataModel } = message.createSurface;
    if (processor.model.getSurface(surfaceId))
      throw new SessionFault('ProtocolError');
    if (components) {
      const catalog = processor.catalogs.find(
        (c) => c.id === message.createSurface.catalogId,
      );
      for (const node of components) validateComponentCatalog(node, catalog);
    }
    if (components || dataModel) {
      // Web Core publishes before installing inline components. Validate the
      // entire normalized create in isolation so failed attempts emit nothing.
      const staging = new MessageProcessor(processor.catalogs);
      try {
        staging.processMessages(batch);
        validateExpansion(staging.model.getSurface(surfaceId)!);
      } finally {
        staging.dispose();
      }
    }
    try {
      processor.processMessages(batch);
      guardTemplateData(processor.model.getSurface(surfaceId)!);
    } catch (failure) {
      if (processor.model.getSurface(surfaceId))
        processor.model.deleteSurface(surfaceId);
      throw failure;
    }
  } finally {
    release?.();
  }
}
