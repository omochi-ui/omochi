import { installCatalogValidation } from './catalog.js';
import { rendererBatch } from './messages.js';
import {
  SessionFault,
  assertMessageSurfaceId,
  jsonBytes,
  planDataPatch,
  parseSurfaceMessage,
  validateReplayDepth,
  MAX_JSON_DEPTH,
  type JsonKeyPolicy,
  type V1Message,
  type RenderBudget,
} from '@omochi-ui/core/browser';
import { guardTemplateData, validateExpansion } from './expansion.js';
import {
  MessageProcessor,
  peekValue,
  setValue,
  signal,
  type ComponentApi,
  type DataModel,
  type Signal,
} from '@a2ui/web_core';

// Web Core receives every patch as a root write. Only an authoritative
// replacement must invalidate unfinished edits even if a value is unchanged.
const rootRevisions = new WeakMap<DataModel, Signal<number>>();

export function rootRevision(model: DataModel) {
  let revision = rootRevisions.get(model);
  if (!revision) {
    revision = signal(0);
    rootRevisions.set(model, revision);
  }
  return revision;
}

/** Normalize server patches against the live model, preserving unrelated form drafts. */
export function applyDirectDataPatch<T extends ComponentApi>(
  processor: MessageProcessor<T>,
  message: V1Message,
  budget?: RenderBudget,
  keys: JsonKeyPolicy = 'restricted',
): void {
  const parsed = parseSurfaceMessage(message);
  if (!('updateDataModel' in parsed)) throw new SessionFault('RenderError');
  const update = parsed.updateDataModel;
  const surface = processor.model.surfacesMap.get(update.surfaceId);
  if (!surface) throw new SessionFault('RenderError');
  if (surface.protocolVersion !== parsed.version)
    throw new SessionFault('ProtocolError');

  const plan = planDataPatch(
    surface.dataModel.get('/'),
    update.path ?? '/',
    update.value !== null,
    update.value,
    true,
    keys,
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
    if (/^\/*$/.test(update.path ?? '')) {
      const revision = rootRevisions.get(surface.dataModel);
      if (revision) setValue(revision, peekValue(revision) + 1);
    }
  } finally {
    release?.();
  }
}

export function applyDirectCreate<T extends ComponentApi>(
  processor: MessageProcessor<T>,
  message: V1Message,
  budget?: RenderBudget,
): void {
  const parsed = parseSurfaceMessage(message);
  if (!('createSurface' in parsed)) throw new SessionFault('RenderError');
  assertMessageSurfaceId(parsed);
  const { surfaceId, components, dataModel } = parsed.createSurface;
  validateReplayDepth(dataModel);
  const release = budget?.reserve(jsonBytes(parsed));
  try {
    const batch = rendererBatch(parsed);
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
    // Direct callers can supply a bare Web Core processor. Its validation
    // and action bindings must match staging before it publishes the create.
    installCatalogValidation(processor);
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
