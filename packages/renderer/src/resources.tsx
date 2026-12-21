import { Fragment, type ReactNode } from 'react';
import { z } from 'zod';
import type { ImagePolicy } from '@omochi-ui/core/browser';
import { sanitizeMediaUrl } from '@a2ui/web_core';
import * as v1 from '@a2ui/web_core/catalogs/basic/v1';
import { useSignalValue } from '@a2ui/react';
import {
  assertResolvedInput,
  objectFromEntriesFunction,
  legacyBooleans,
  modernBooleans,
  mergeObjectsFunction,
  nullInputFunction,
} from './expressions.js';
import {
  createContext,
  createElement,
  useContext,
  useLayoutEffect,
  useRef,
  type CSSProperties,
} from 'react';
import { ScopedImage } from './image_view.js';
import { ScopedMarkdown } from './markdown.js';
import { type BrowserImageScope } from './images.js';
import { Catalog, type ComponentContext } from '@a2ui/web_core/v0_9';
import type { WebComponentImplementation } from '@a2ui/web_core/v0_9/universal';
import {
  A2uiColumn,
  A2uiRow,
  A2uiText as TextApi,
  A2uiImage as ImageApi,
  A2uiVideo as VideoApi,
  A2uiAudioPlayer as AudioPlayerApi,
  basicCatalog,
} from '@a2ui/web_core/v0_9/basic_catalog';
import {
  createComponentImplementation,
  type ReactCatalogComponent,
} from '@a2ui/react/v0_9';

/** Host an upstream basic element while retaining React resource-policy wrappers. */
function BasicView({
  implementation,
  context,
  captureChange,
  alternateDateTime,
}: {
  implementation: WebComponentImplementation;
  context: ComponentContext;
  captureChange?: (event: Event) => void;
  alternateDateTime?: string;
}) {
  const host = useRef<
    (HTMLElement & { updateComplete?: Promise<unknown> }) | null
  >(null);
  useLayoutEffect(() => {
    const element = host.current;
    if (!element || !alternateDateTime) return;
    // Lit recognizes only an uppercase T. Supply the missing wall time
    // after its controls mount, without rewriting the model on display.
    let active = true;
    void element.updateComplete?.then(() => {
      const input = element.querySelector<HTMLInputElement>('input[type=time]');
      if (active && input) input.value = alternateDateTime.slice(11, 16);
    });
    return () => {
      active = false;
    };
  }, [context, alternateDateTime]);
  if (
    typeof customElements !== 'undefined' &&
    !customElements.get(implementation.tagName)
  ) {
    customElements.define(implementation.tagName, implementation.element);
  }
  return createElement(implementation.tagName, {
    ref: (element: (HTMLElement & { context: ComponentContext }) | null) => {
      if (!element) return;
      host.current = element;
      element.context = context;
      if (captureChange) {
        element.addEventListener('change', captureChange, true);
        return () => element.removeEventListener('change', captureChange, true);
      }
    },
  });
}

export const ResourceContext = createContext({
  resolve: (value: string): string => value,
  scopedImages: false,
  imageScope: undefined as BrowserImageScope | undefined,
});
// Host-specific URIs may need translation before Web Core can check the URL.
function resolveMedia(resolve: (uri: string) => string, value: unknown) {
  return typeof value === 'string' && value
    ? sanitizeMediaUrl(resolve(value))
    : undefined;
}
function useResource(value: unknown) {
  return resolveMedia(useContext(ResourceContext).resolve, value) ?? '';
}
const Text = createComponentImplementation(TextApi, ({ props, context }) => {
  const { scopedImages, imageScope } = useContext(ResourceContext);
  if (
    !scopedImages ||
    (props.variant &&
      ['h1', 'h2', 'h3', 'h4', 'h5', 'caption'].includes(props.variant))
  ) {
    return <BasicView implementation={TextApi} context={context} />;
  }
  return (
    <div
      className={props.variant ?? 'body'}
      style={{
        minWidth: 0,
        flexGrow: props.weight,
        flexBasis: props.weight !== undefined ? 0 : undefined,
      }}
    >
      <ScopedMarkdown
        imageScope={imageScope}
        text={
          typeof props.text === 'string' ? props.text : String(props.text ?? '')
        }
      />
    </div>
  );
});
function imageStyle(props: {
  variant?: string;
  fit?: CSSProperties['objectFit'] | 'scaleDown';
  weight?: number;
}): CSSProperties {
  return {
    display: 'block',
    maxWidth:
      props.variant === 'smallFeature'
        ? 'var(--a2ui-image-small-feature-size, 100px)'
        : '100%',
    objectFit: props.fit === 'scaleDown' ? 'scale-down' : (props.fit ?? 'fill'),
    borderRadius:
      props.variant === 'avatar' ? '50%' : 'var(--a2ui-image-border-radius, 0)',
    width:
      props.variant === 'icon'
        ? 'var(--a2ui-image-icon-size, 24px)'
        : props.variant === 'avatar'
          ? 'var(--a2ui-image-avatar-size, 40px)'
          : undefined,
    flexGrow: props.weight,
    flexBasis: props.weight !== undefined ? 0 : undefined,
    maxHeight:
      props.variant === 'largeFeature'
        ? 'var(--a2ui-image-large-feature-size, 400px)'
        : undefined,
    height:
      props.variant === 'icon'
        ? 24
        : props.variant === 'avatar'
          ? 40
          : props.variant === 'header'
            ? 200
            : undefined,
  };
}
const Image = createComponentImplementation(ImageApi, ({ props, context }) => {
  const src = useResource(props.url);
  const images = useContext(ResourceContext);
  const style = imageStyle(props);
  if (images.scopedImages)
    return (
      <ScopedImage
        scope={images.imageScope}
        uri={props.url}
        description={props.description ?? ''}
        style={style}
      />
    );
  if (src === props.url)
    return <BasicView implementation={ImageApi} context={context} />;
  return (
    <img src={src || undefined} alt={props.description ?? ''} style={style} />
  );
});
const Video = createComponentImplementation(VideoApi, ({ props, context }) => {
  const src = useResource(props.url);
  return src !== props.url ? (
    <video src={src || undefined} controls style={{ maxWidth: '100%' }} />
  ) : (
    <BasicView implementation={VideoApi} context={context} />
  );
});
const AudioPlayer = createComponentImplementation(
  AudioPlayerApi,
  ({ props, context }) => {
    const src = useResource(props.url);
    return src !== props.url ? (
      <div>
        <audio src={src || undefined} controls />
        {props.description && <p>{props.description}</p>}
      </div>
    ) : (
      <BasicView implementation={AudioPlayerApi} context={context} />
    );
  },
);
// The upstream layout elements access a disposed controller in updated().
// Keep layout in React so a queued update after surface removal is harmless.
function layoutStyle(
  props: { justify?: string; align?: string; weight?: number },
  direction: 'row' | 'column',
): CSSProperties {
  const justify: Record<string, CSSProperties['justifyContent']> = {
    start: 'flex-start',
    end: 'flex-end',
    center: 'center',
    spaceBetween: 'space-between',
    spaceAround: 'space-around',
    spaceEvenly: 'space-evenly',
    stretch: 'stretch',
  };
  const align: Record<string, CSSProperties['alignItems']> = {
    start: 'flex-start',
    end: 'flex-end',
    center: 'center',
    stretch: 'stretch',
    baseline: 'baseline',
  };
  return {
    display: 'flex',
    flexDirection: direction,
    width: '100%',
    minWidth: 0,
    gap: `var(--a2ui-${direction}-gap, var(--a2ui-spacing-m))`,
    justifyContent: justify[props.justify ?? 'start'],
    alignItems: align[props.align ?? 'stretch'],
    flexGrow: props.weight,
    flexBasis: props.weight !== undefined ? 0 : undefined,
  };
}
const Column = createComponentImplementation(
  A2uiColumn,
  ({ props, buildChild }) => (
    <div
      role="group"
      aria-label={props.accessibility?.label}
      aria-description={props.accessibility?.description}
      style={layoutStyle(props, 'column')}
    >
      {Array.isArray(props.children) &&
        props.children.map((child) =>
          typeof child === 'string'
            ? buildChild(child)
            : buildChild(child.id, child.basePath),
        )}
    </div>
  ),
);
const Row = createComponentImplementation(A2uiRow, ({ props, buildChild }) => (
  <div
    role="group"
    aria-label={props.accessibility?.label}
    aria-description={props.accessibility?.description}
    style={layoutStyle(props, 'row')}
  >
    {Array.isArray(props.children) &&
      props.children.map((child) =>
        typeof child === 'string'
          ? buildChild(child)
          : buildChild(child.id, child.basePath),
      )}
  </div>
));
const layoutReplacements = [
  ['Column', Column],
  ['Row', Row],
] as const;
const replacements = new Map([
  ...layoutReplacements,
  ['Text', Text],
  ['Image', Image],
  ['Video', Video],
  ['AudioPlayer', AudioPlayer],
]);
const DirectText = createComponentImplementation(TextApi, ({ props }) => {
  const { imageScope } = useContext(ResourceContext);
  const tag =
    props.variant && ['h1', 'h2', 'h3', 'h4', 'h5'].includes(props.variant)
      ? props.variant
      : 'div';
  return createElement(
    tag,
    {
      className: props.variant ?? 'body',
      style: { minWidth: 0, flexGrow: props.weight },
    },
    <ScopedMarkdown
      imageScope={imageScope}
      text={
        typeof props.text === 'string' ? props.text : String(props.text ?? '')
      }
    />,
  );
});
const DirectImage = createComponentImplementation(ImageApi, ({ props }) => {
  const { imageScope } = useContext(ResourceContext);
  return (
    <ScopedImage
      scope={imageScope}
      uri={props.url}
      description={props.description ?? ''}
      style={imageStyle(props)}
    />
  );
});
const DirectVideo = createComponentImplementation(VideoApi, () => (
  <span role="status">Video unavailable</span>
));
const DirectAudio = createComponentImplementation(AudioPlayerApi, () => (
  <span role="status">Audio unavailable</span>
));
const directReplacements = new Map([
  ...layoutReplacements,
  ['Text', DirectText],
  ['Image', DirectImage],
  ['Video', DirectVideo],
  ['AudioPlayer', DirectAudio],
]);

export function createResourceCatalog(policy: 'url' | 'scoped' = 'url') {
  const selected = policy === 'url' ? replacements : directReplacements;
  return new Catalog<ReactCatalogComponent>(
    basicCatalog.id,
    basicCatalog.protocolVersion,
    [...basicCatalog.components].map(
      ([name, component]) => selected.get(name) ?? component,
    ),
    [
      ...[...basicCatalog.functions.values()].filter(
        (fn) =>
          !legacyBooleans.some((replacement) => replacement.name === fn.name),
      ),
      ...legacyBooleans,
      mergeObjectsFunction,
      nullInputFunction,
      objectFromEntriesFunction,
    ],
    basicCatalog.themeSchema,
  );
}
export const resourceCatalog = createResourceCatalog('url');

// Web Core's length validator implements array semantics but its argument
// schema only permits DynamicString, including after a binding resolves.
const lengthArguments = z.union([
  v1.LengthApi.schema,
  z
    .object({
      value: z.array(z.unknown()),
      min: z.number().int().nonnegative().optional(),
      max: z.number().int().nonnegative().optional(),
    })
    .strict()
    .refine(({ min, max }) => min !== undefined || max !== undefined),
]);

function NativeResource({
  uri,
  children,
}: {
  uri: string;
  children: (src: string) => ReactNode;
}) {
  const src = useResource(uri);
  return children(src);
}

function displayText(value: unknown): string {
  return typeof value === 'string' ||
    typeof value === 'number' ||
    typeof value === 'boolean'
    ? String(value)
    : '';
}

function weightStyle(weight?: number): CSSProperties {
  return {
    minWidth: 0,
    flexGrow: weight,
    flexBasis: weight !== undefined ? 0 : undefined,
  };
}

export function createV1Catalog(policy: ImagePolicy) {
  const catalog = v1.basicCatalog;
  const views = new Map<string, ReactCatalogComponent>();
  views.set(
    'Text',
    createComponentImplementation(v1.A2uiText, ({ props, context }) => {
      const extensions = useSignalValue(
        context.componentModel.metadataSignal,
      )?.extensions;
      const images = useContext(ResourceContext);
      const text = displayText(props.text);
      const heading = extensions?.omochiHeading;
      const tag =
        typeof heading === 'string' && /^h[1-5]$/.test(heading)
          ? heading
          : 'span';
      return createElement(
        tag,
        {
          style: {
            ...weightStyle(props.weight),
            whiteSpace: 'pre-wrap',
          },
          className: props.variant ?? 'body',
          ...accessible(props.accessibility),
        },
        extensions?.omochiMarkdown === true ||
          (extensions?.omochiMarkdown !== false &&
            /!\[[^\]]*\]\([^)]+\)/.test(text)) ? (
          <ScopedMarkdown
            imageScope={images.imageScope}
            text={text}
            resolveImage={
              policy === 'native' && !images.scopedImages && !images.imageScope
                ? (uri) => resolveMedia(images.resolve, uri) ?? ''
                : undefined
            }
          />
        ) : (
          text
        ),
      );
    }),
  );
  views.set(
    'Image',
    createComponentImplementation(v1.A2uiImage, ({ props, context }) => {
      const images = useContext(ResourceContext);
      if (typeof props.url !== 'string' || !props.url) return null;
      if (policy !== 'native' || images.scopedImages || images.imageScope)
        return (
          <ScopedImage
            scope={images.imageScope}
            aria={accessible(props.accessibility)}
            uri={props.url}
            description={
              displayText(props.accessibility?.label) ||
              displayText(props.description)
            }
            style={imageStyle(props)}
          />
        );
      return (
        <NativeResource uri={props.url}>
          {(src) =>
            src !== props.url ||
            props.url.startsWith('omochi:') ||
            props.accessibility ? (
              <img
                {...accessible(props.accessibility)}
                alt={
                  displayText(props.accessibility?.label) ||
                  displayText(props.description)
                }
                src={src || undefined}
                style={imageStyle(props)}
              />
            ) : (
              <BasicView implementation={v1.A2uiImage} context={context} />
            )
          }
        </NativeResource>
      );
    }),
  );
  views.set(
    'DateTimeInput',
    createComponentImplementation(
      v1.A2uiDateTimeInput,
      ({ props, context }) => {
        // The controls expose only the calendar date, hour and minute.
        // Keep the original seconds and zone verbatim, without converting
        // the wall clock through the browser's local time zone.
        const clock =
          typeof props.value === 'string'
            ? /^(?:\d{4}-\d{2}-\d{2}([Tt ]))?\d{2}:\d{2}((?::\d{2}(?:[.,]\d+)?)?(?:[Zz]|[+-]\d{2}(?::?\d{2})?)?)$/.exec(
                props.value,
              )
            : undefined;
        const separator = clock?.[1] ?? 'T';
        const suffix = clock?.[2];
        function editClock(event: Event) {
          const field = event.target;
          if (
            !(field instanceof HTMLInputElement) ||
            (field.type !== 'time' && field.type !== 'date')
          )
            return;
          if (!props.enableDate) {
            if (!field.value || suffix === undefined) return;
            event.stopPropagation();
            props.setValue?.(field.value.slice(0, 5) + suffix);
            return;
          }
          // Either half can be cleared while editing. Commit only once
          // both controls contain a value, in either order.
          event.stopPropagation();
          const host = event.currentTarget as HTMLElement;
          const date =
            host.querySelector<HTMLInputElement>('input[type=date]')?.value;
          const time =
            host.querySelector<HTMLInputElement>('input[type=time]')?.value;
          if (date && time)
            props.setValue?.(
              date + separator + time.slice(0, 5) + (suffix ?? ':00'),
            );
        }
        return (
          <BasicView
            implementation={v1.A2uiDateTimeInput}
            context={context}
            captureChange={props.enableTime ? editClock : undefined}
            alternateDateTime={separator !== 'T' ? clock?.[0] : undefined}
          />
        );
      },
    ),
  );
  for (const api of [v1.A2uiRow, v1.A2uiColumn, v1.A2uiList] as const) {
    views.set(
      api.name,
      createComponentImplementation(
        api,
        ({ props, context, buildChild, accessibilityRef }) => {
          const extensions = useSignalValue(
            context.componentModel.metadataSignal,
          )?.extensions;
          const isList = api.name === 'List';
          const list = isList ? extensions?.omochiListStyle : undefined;
          const tag =
            list === 'ordered' ? 'ol' : list === 'unordered' ? 'ul' : 'div';
          const direction =
            api.name === 'Row' ||
            ('direction' in props && props.direction === 'horizontal')
              ? 'row'
              : 'column';
          const occurrences = new Map<string, number>();
          return createElement(
            tag,
            {
              ref: accessibilityRef,
              role:
                tag !== 'div'
                  ? undefined
                  : isList
                    ? 'list'
                    : props.accessibility?.label
                      ? 'group'
                      : undefined,
              ...accessible(props.accessibility),
              style: layoutStyle(props, direction),
            },
            Array.isArray(props.children) &&
              props.children.map((child) => {
                const content =
                  typeof child === 'string'
                    ? buildChild(child)
                    : buildChild(child.id, child.basePath);
                const identity =
                  typeof child === 'string'
                    ? child
                    : JSON.stringify([child.id, child.basePath]);
                const occurrence = occurrences.get(identity) ?? 0;
                occurrences.set(identity, occurrence + 1);
                const key = JSON.stringify([identity, occurrence]);
                if (!isList) return <Fragment key={key}>{content}</Fragment>;
                return tag === 'div' ? (
                  <div role="listitem" key={key}>
                    {content}
                  </div>
                ) : (
                  <li key={key}>{content}</li>
                );
              }),
          );
        },
      ),
    );
  }
  views.set(
    'Video',
    createComponentImplementation(v1.A2uiVideo, ({ props }) => {
      const images = useContext(ResourceContext);
      if (typeof props.url !== 'string' || !props.url) return null;
      if (policy !== 'native')
        return (
          <span role="status" style={weightStyle(props.weight)}>
            Video unavailable
          </span>
        );
      // A native poster attribute cannot enforce image scoping.
      const poster =
        !images.scopedImages && !images.imageScope
          ? resolveMedia(images.resolve, props.posterUrl)
          : undefined;
      return (
        <video
          {...accessible(props.accessibility)}
          style={{ maxWidth: '100%', ...weightStyle(props.weight) }}
          controls
          src={resolveMedia(images.resolve, props.url)}
          poster={poster}
        />
      );
    }),
  );
  views.set(
    'AudioPlayer',
    createComponentImplementation(v1.A2uiAudioPlayer, ({ props }) => {
      if (typeof props.url !== 'string' || !props.url) return null;
      if (policy !== 'native')
        return (
          <span role="status" style={weightStyle(props.weight)}>
            Audio unavailable
          </span>
        );
      const description = displayText(props.description);
      return (
        <NativeResource uri={props.url}>
          {(src) => (
            <div style={weightStyle(props.weight)}>
              <audio
                style={{ maxWidth: '100%' }}
                controls
                {...accessible(props.accessibility)}
                aria-label={
                  displayText(props.accessibility?.label) ||
                  description ||
                  undefined
                }
                src={src || undefined}
              />
              {description && <p>{description}</p>}
            </div>
          )}
        </NativeResource>
      );
    }),
  );
  const result = new Catalog<ReactCatalogComponent>(
    catalog.id,
    catalog.protocolVersion,
    [...catalog.components].map(
      ([name, component]) => views.get(name) ?? component,
    ),
    [
      ...[...catalog.functions.values()]
        .filter((fn) => !modernBooleans.some((b) => b.name === fn.name))
        .map((fn) =>
          fn.name === 'length' ? { ...fn, schema: lengthArguments } : fn,
        ),
      ...modernBooleans,
      mergeObjectsFunction,
      nullInputFunction,
    ],
    catalog.themeSchema,
  );
  // Web Core has resolved arguments against the clicked template row here.
  // Check before the catalog coerces missing values (e.g. formatNumber → '').
  const invoke = result.invoker;
  const invoker: typeof invoke = (name, args, context, signal) => {
    // mergeObjects already validates every operand before merging, including
    // missing references, and reports which inputs must be JSON objects.
    if (context.isActionExecution && name !== mergeObjectsFunction.name)
      assertResolvedInput(args, name);
    return invoke(name, args, context, signal);
  };
  return Object.assign(result, { invoker });
}

function accessible(value?: {
  label?: string;
  description?: string;
  live?: 'assertive' | 'off' | 'polite';
  hidden?: boolean;
}) {
  return {
    'aria-label': displayText(value?.label) || undefined,
    'aria-description': displayText(value?.description) || undefined,
    'aria-live': value?.live,
    'aria-hidden':
      typeof value?.hidden === 'boolean' ? value.hidden : undefined,
  };
}
