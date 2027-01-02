import { draftsFor } from './drafts.js';
import {
  jsonBytes,
  parseSurfaceMessage,
  type ClientMessage,
  type RenderBudget,
} from '@omochi-ui/core/browser';
import {
  messageSurfaceId,
  createActionMessage,
  type ServerMessage,
} from './messages.js';
import { applyDirectCreate, applyDirectDataPatch } from './data-patch.js';
import { adaptCatalogBindings } from './templates.js';
import { installCatalogValidation } from './catalog.js';
import { orderComponentUpdates, validateExpansion } from './expansion.js';
import { assertResolvedInput, renewButtons } from './expressions.js';
import { useSyncExternalStore, type ReactNode } from 'react';
import { ResourceContext } from './resources.js';
import type { BrowserImageScope } from './images.js';
import { renderMarkdown } from '@a2ui/markdown-it';
import {
  A2uiSurface,
  MarkdownContext,
  type ReactCatalogComponent,
} from '@a2ui/react';
import { MessageProcessor, DataModel, type Catalog } from '@a2ui/web_core';

export type Processor = MessageProcessor<ReactCatalogComponent>;

export interface A2uiRendererOptions {
  catalogs: Catalog<ReactCatalogComponent>[];
  /** Apply the browser connection's literal-key restrictions even without a budget. */
  restrictDataKeys?: boolean;
  onMessage(message: ClientMessage): void;
}

/** A transport-independent A2UI sink. Surface IDs are opaque. */
export function createA2uiRenderer(options: A2uiRendererOptions) {
  let closed = false;
  let applying = false;
  const listeners = new Set<() => void>();
  const processor = new MessageProcessor<ReactCatalogComponent>(
    options.catalogs.map(adaptCatalogBindings),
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
      options.onMessage(createActionMessage(action));
    },
  );
  installCatalogValidation(processor);
  let snapshot: readonly string[] = [];
  const publish = () => {
    snapshot = [...processor.model.surfacesMap.keys()];
    for (const listener of listeners) listener();
  };
  const reset = () => {
    const ids = [...processor.model.surfacesMap.keys()];
    for (const id of ids) {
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
          if (!('createSurface' in message)) parseSurfaceMessage(message);
          if ('createSurface' in message) {
            const { dataModel } = message.createSurface;
            // With a budget, applyDirectCreate validates the whole message.
            if (options.restrictDataKeys && !budget && dataModel !== undefined)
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
