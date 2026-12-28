import { draftsFor } from './drafts.js';
import {
  jsonBytes,
  parseSurfaceMessage,
  validateReplayDepth,
  type ClientMessage,
  type RenderBudget,
} from '@omochi-ui/core/browser';
import type { ServerMessage } from './messages.js';
import { applyDirectCreate, applyDirectDataPatch } from './data-patch.js';
import { withTemplateRows } from './templates.js';
import { installCatalogValidation } from './catalog.js';
import {
  guardTemplateData,
  orderComponentUpdates,
  validateExpansion,
} from './expansion.js';
import {
  createActionMessage,
  messageSurfaceId,
  prepareSurfaceMessage,
} from './messages.js';
import { applyDataModelUpdate, initializeWireModel } from './data-model.js';
import { assertResolvedInput, renewButtons } from './expressions.js';
import { useSyncExternalStore, type ReactNode } from 'react';
import { ResourceContext } from './resources.js';
import type { BrowserImageScope } from './images.js';
import { renderMarkdown } from '@a2ui/markdown-it';
import {
  A2uiSurface,
  MarkdownContext,
  type ReactCatalogComponent,
} from '@a2ui/react/v0_9';
import {
  MessageProcessor,
  DataModel,
  ComponentModel,
  batchWrite,
  type A2uiMessage,
  type Catalog,
} from '@a2ui/web_core/v0_9';

// Web Core 0.18 only routes inherited catalogs on v0.9. Seed explicitly
// named catalogs for validation and restore the prior models on rejection.
function applyLegacy(processor: Processor, message: A2uiMessage) {
  if ('updateComponents' in message) {
    const { surfaceId, components } = message.updateComponents;
    const surface = processor.model.getSurface(surfaceId);
    if (surface) validateExpansion(surface, components);
  }
  if (
    !('updateComponents' in message) ||
    !message.updateComponents.components.some(
      (c) => typeof c.catalogId === 'string',
    )
  ) {
    processor.processMessages([message]);
    return;
  }
  const surface = processor.model.getSurface(
    message.updateComponents.surfaceId,
  );
  if (!surface) throw new Error('unknown surface');
  const model = surface.componentsModel;
  const restore = new Map<string, ComponentModel | undefined>();
  batchWrite(() => {
    try {
      const components = message.updateComponents.components.map((node) => {
        if (typeof node.catalogId !== 'string') return node;
        const { catalogId, ...payload } = node;
        const catalog = surface.availableCatalogs.get(catalogId);
        const old = model.get(node.id);
        const type = node.component ?? old?.type;
        if (!type || !catalog) throw new Error('invalid component catalog');
        if (!restore.has(node.id)) restore.set(node.id, old);
        if (old) model.removeComponent(node.id);
        model.addComponent(new ComponentModel(node.id, type, {}, catalog));
        return payload;
      });
      processor.processMessages([
        {
          ...message,
          updateComponents: { ...message.updateComponents, components },
        },
      ]);
    } catch (error) {
      for (const [id, previous] of restore) {
        model.removeComponent(id);
        if (previous) model.addComponent(previous);
      }
      throw error;
    }
  });
}

export type Processor = MessageProcessor<ReactCatalogComponent>;

export interface A2uiRendererOptions {
  catalogs: Catalog<ReactCatalogComponent>[];
  /** Delegate data edits unchanged when the connection owns its model semantics. */
  dataModelUpdates?: 'v0.9' | 'processor';
  /** Apply direct connection key restrictions during snapshot replay, too. */
  restrictDataKeys?: boolean;
  onMessage(message: ClientMessage): void;
}

function clientDataModel(processor: Processor) {
  const metadata = processor.getClientDataModel('v0.9');
  const surface = processor.model.getSurface('__proto__');
  if (
    metadata &&
    surface?.protocolVersion === 'v0.9' &&
    surface.sendDataModel
  ) {
    // Web Core 0.15 assigns IDs into a plain object, dropping this own key.
    metadata.surfaces = {
      ...(metadata.surfaces as Record<string, unknown>),
      [surface.id]: surface.dataModel.get('/'),
    };
  }
  return metadata;
}

/** A transport-independent A2UI sink. Surface IDs are opaque. */
export function createA2uiRenderer(options: A2uiRendererOptions) {
  let closed = false;
  let applying = false;
  const listeners = new Set<() => void>();
  const processor = new MessageProcessor<ReactCatalogComponent>(
    options.catalogs.map(withTemplateRows),
    (action) => {
      if (closed || applying) return;
      const surface = processor.model.getSurface(action.surfaceId);
      if (!surface || !draftsFor(surface.dataModel).ready) return;
      try {
        assertResolvedInput(action.context);
      } catch (failure) {
        void surface?.dispatchError({
          code: 'VALIDATION_FAILED',
          message: failure instanceof Error ? failure.message : String(failure),
        });
        return;
      }
      options.onMessage(
        surface?.protocolVersion === '1.0'
          ? {
              version: '1.0',
              action: {
                name: action.name,
                surfaceId: action.surfaceId,
                sourceComponentId: action.sourceComponentId,
                timestamp: action.timestamp,
                context: action.context,
                ...(action.metadata === undefined
                  ? {}
                  : { metadata: action.metadata }),
                ...(action.userMessage === undefined
                  ? {}
                  : { userMessage: action.userMessage }),
                ...(action.catalogId === undefined
                  ? {}
                  : { catalogId: action.catalogId }),
              },
            }
          : createActionMessage(action, clientDataModel(processor)),
      );
    },
  );
  installCatalogValidation(processor);
  processor.onSurfaceCreated((surface) => {
    if (surface.protocolVersion === 'v0.9') {
      if (options.dataModelUpdates !== 'processor')
        initializeWireModel(surface.dataModel);
      guardTemplateData(surface);
    }
  });
  let snapshot: readonly string[] = [];
  const publish = () => {
    snapshot = [...processor.model.surfacesMap.keys()];
    for (const listener of listeners) listener();
  };
  const reset = () => {
    for (const id of [...processor.model.surfacesMap.keys()]) {
      processor.model.deleteSurface(id);
    }
    publish();
  };
  return {
    processor,
    getSnapshot: () => snapshot,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    apply(messages: readonly ServerMessage[], budget?: RenderBudget) {
      if (closed) throw new Error('Renderer is closed');
      if (applying) throw new Error('Reentrant renderer update');
      let changed = false;
      applying = true;
      try {
        for (const message of messages) {
          const id = messageSurfaceId(message);
          const surface = processor.model.getSurface(id);
          if (
            surface &&
            ('createSurface' in message ||
              surface.protocolVersion !== message.version)
          )
            throw new Error('duplicate or mismatched surface');
          if (id === '')
            throw new Error('Surface ID must be a nonempty string');
          if (message.version === '1.0') {
            parseSurfaceMessage(message);
            if ('createSurface' in message) {
              const { dataModel } = message.createSurface;
              validateReplayDepth(dataModel);
              // With a budget, applyDirectCreate validates the whole message.
              if (
                options.restrictDataKeys &&
                !budget &&
                dataModel !== undefined
              )
                jsonBytes(dataModel);
              applyDirectCreate(processor, message, budget);
            } else if (!surface) {
              if ('deleteSurface' in message) continue;
              throw new Error('unknown surface');
            } else if ('updateDataModel' in message) {
              applyDirectDataPatch(
                processor,
                message,
                budget,
                budget || options.restrictDataKeys ? 'restricted' : 'literal',
              );
            } else if ('updateComponents' in message) {
              const update = message.updateComponents;
              const components = orderComponentUpdates(
                surface,
                update.components,
              );
              const drafts = draftsFor(surface.dataModel);
              const plan = drafts.planComponents(components);
              if (plan?.root !== undefined)
                validateExpansion(
                  surface,
                  components,
                  () => new DataModel(plan.root as Record<string, unknown>),
                );
              processor.processMessages([
                { ...message, updateComponents: { ...update, components } },
              ]);
              drafts.changed(plan);
              renewButtons(surface.componentsModel.values);
            } else processor.processMessages([message]);
          } else if (
            'updateDataModel' in message &&
            options.dataModelUpdates !== 'processor'
          )
            applyDataModelUpdate(processor, message);
          else
            applyLegacy(
              processor,
              prepareSurfaceMessage(message, processor.model),
            );
          changed = true;
        }
      } finally {
        applying = false;
        if (changed) publish();
      }
    },
    reset() {
      if (!closed) reset();
    },
    close() {
      if (closed) return;
      closed = true;
      try {
        reset();
      } finally {
        processor.model.dispose();
        listeners.clear();
      }
    },
  };
}

export type A2uiRenderer = ReturnType<typeof createA2uiRenderer>;

export function RendererSurface({
  renderer,
  surfaceId,
  ...resources
}: Omit<Parameters<typeof SurfaceView>[0], 'processor'> & {
  renderer: A2uiRenderer;
}) {
  useSyncExternalStore(
    renderer.subscribe,
    renderer.getSnapshot,
    renderer.getSnapshot,
  );
  return (
    <SurfaceView
      processor={renderer.processor}
      surfaceId={surfaceId}
      {...resources}
    />
  );
}

export function SurfaceView({
  processor,
  surfaceId,
  fallback = null,
  resolveResource = (uri) => uri,
  imageScope,
  scopedImages = false,
}: {
  processor: Processor | null;
  surfaceId: string;
  fallback?: ReactNode;
  resolveResource?: (uri: string) => string;
  imageScope?: BrowserImageScope;
  scopedImages?: boolean;
}) {
  const surface = processor?.model.surfacesMap.get(surfaceId);
  return (
    <div className="omochi-surface a2ui-light">
      <ResourceContext.Provider
        value={{ resolve: resolveResource, imageScope, scopedImages }}
      >
        <MarkdownContext.Provider value={renderMarkdown}>
          {surface ? (
            <A2uiSurface key={surfaceId} surface={surface} />
          ) : (
            fallback
          )}
        </MarkdownContext.Provider>
      </ResourceContext.Provider>
    </div>
  );
}
