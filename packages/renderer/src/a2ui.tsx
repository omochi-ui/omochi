import {
  createActionMessage,
  messageSurfaceId,
  prepareSurfaceMessage,
} from './messages.js';
import { applyDataModelUpdate, initializeWireModel } from './data-model.js';
import { assertResolvedInput } from './expressions.js';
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
  type A2uiClientMessage,
  type A2uiMessage,
  type Catalog,
} from '@a2ui/web_core/v0_9';

export type Processor = MessageProcessor<ReactCatalogComponent>;

export interface A2uiRendererOptions {
  catalogs: Catalog<ReactCatalogComponent>[];
  /** Delegate data edits unchanged when the connection owns its model semantics. */
  dataModelUpdates?: 'v0.9' | 'processor';
  onMessage(message: A2uiClientMessage): void;
}

function clientDataModel(processor: Processor) {
  const metadata = processor.getClientDataModel();
  const surface = processor.model.getSurface('__proto__');
  if (metadata && surface?.sendDataModel) {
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
    options.catalogs,
    (action) => {
      if (closed || applying) return;
      try {
        assertResolvedInput(action.context);
      } catch (failure) {
        void processor.model.getSurface(action.surfaceId)?.dispatchError({
          code: 'VALIDATION_FAILED',
          message: failure instanceof Error ? failure.message : String(failure),
        });
        return;
      }
      options.onMessage(
        createActionMessage(action, clientDataModel(processor)),
      );
    },
  );
  if (options.dataModelUpdates !== 'processor')
    processor.onSurfaceCreated((surface) =>
      initializeWireModel(surface.dataModel),
    );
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
    apply(messages: readonly A2uiMessage[]) {
      if (closed) throw new Error('Renderer is closed');
      applying = true;
      try {
        for (const message of messages) {
          if (messageSurfaceId(message) === '')
            throw new Error('Surface ID must be a nonempty string');
          if (
            'updateDataModel' in message &&
            options.dataModelUpdates !== 'processor'
          )
            applyDataModelUpdate(processor, message);
          else
            processor.processMessages([
              prepareSurfaceMessage(message, processor.model),
            ]);
        }
      } finally {
        applying = false;
        publish();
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
