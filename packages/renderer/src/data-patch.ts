import { renewButtons } from './expressions.js';
import { installCatalogValidation } from './catalog.js';
import { rendererBatch } from './messages.js';
import {
  SessionFault,
  jsonBytes,
  type JsonKeyPolicy,
  type V1Message,
  type RenderBudget,
} from '@omochi-ui/core/browser';
import { guardTemplateData, validateExpansion } from './expansion.js';
import { MessageProcessor, type ComponentApi } from '@a2ui/web_core';
import { draftsFor } from './drafts.js';

/** Normalize server patches against the live model, preserving unrelated form drafts. */
export function applyDirectDataPatch<T extends ComponentApi>(
  processor: MessageProcessor<T>,
  message: V1Message,
  budget?: RenderBudget,
  keys: JsonKeyPolicy = 'restricted',
): void {
  if (!('updateDataModel' in message)) throw new SessionFault('RenderError');
  const update = message.updateDataModel;
  const surface = processor.model.surfacesMap.get(update.surfaceId);
  if (!surface) throw new SessionFault('RenderError');

  const normalized = {
    version: '1.0' as const,
    updateDataModel: { surfaceId: update.surfaceId, path: '/' },
  };
  guardTemplateData(surface);
  draftsFor(surface.dataModel).server(
    update.path ?? '/',
    update.value,
    keys,
    jsonBytes(normalized) + 9,
    budget,
    (value, reset) => {
      processor.processMessages([
        {
          ...normalized,
          updateDataModel: { ...normalized.updateDataModel, value },
        },
      ]);
      if (reset) renewButtons(surface.componentsModel.values);
    },
  );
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
    if (components || dataModel) {
      // Web Core publishes before installing inline components. Validate the
      // entire normalized create in isolation so failed attempts emit nothing.
      const staging = new MessageProcessor(processor.catalogs);
      installCatalogValidation(staging);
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
