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
  useInsertionEffect,
  useLayoutEffect,
  useId,
  useMemo,
  useRef,
  type CSSProperties,
} from 'react';
import {
  calendarDate,
  clockLimit,
  limitDateTime,
  parseClock,
  emptyRange,
} from './clock.js';
import { draftsFor, inputPath, pointer, type DraftOwner } from './drafts.js';
import { innerView } from './templates.js';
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

function restoreClock(
  element: HTMLElement,
  clock: ReturnType<typeof parseClock>,
  date = '',
) {
  for (const input of element.querySelectorAll('input')) {
    if (input.type !== 'date' && input.type !== 'time') continue;
    const next = clock?.[input.type] ?? (input.type === 'date' ? date : '');
    if (input.value !== next || input.validity.badInput) input.value = next;
  }
}

// Lit resolves the display props independently of React. Adapt the same
// snapshot for controls in BasicView and elements hosted by upstream Lit
// (including Button and Tabs). Never change the input setter or model.
function displayName(value: object) {
  const label =
    'innerLabel' in value
      ? value.innerLabel
      : 'label' in value
        ? value.label
        : undefined;
  const description =
    'innerDescription' in value
      ? value.innerDescription
      : 'description' in value
        ? value.description
        : undefined;
  return {
    ...(label !== undefined && { label: displayText(label) }),
    ...(description !== undefined && { description: displayText(description) }),
  };
}

function displayLabels(value: unknown) {
  if (!value || typeof value !== 'object') return value;
  return {
    ...value,
    ...displayName(value),
    ...('title' in value && { title: displayText(value.title) }),
  };
}

function displayElement(
  api: WebComponentImplementation,
): WebComponentImplementation {
  const Base = api.element as new () => HTMLElement & {
    controller?: { props: Record<string, unknown> };
    context?: ComponentContext;
    disconnectedCallback(): void;
    addController(c: { hostUpdate(): void }): void;
  };
  class DisplayElement extends Base {
    constructor() {
      super();
      this.addController({
        hostUpdate: () => {
          const props = this.controller?.props;
          if (!props) return;
          for (const key of ['label', 'description', 'placeholder'])
            if (key in props) props[key] = displayText(props[key]);
          if (api === v1.A2uiTextField && 'value' in props)
            props.value = displayText(props.value);
          if (props.accessibility)
            props.accessibility = displayLabels(props.accessibility);
          if (Array.isArray(props.options))
            props.options = props.options.map(displayLabels);
          if (Array.isArray(props.tabs))
            props.tabs = props.tabs.map(displayLabels);
        },
      });
    }
  }
  if (api === v1.A2uiTabs || api === v1.A2uiModal) {
    class BoundLayout extends DisplayElement {
      declare activeIndex: number;
      declare isOpen: boolean;
      private binding?: ComponentContext;
      private unbind?: () => void;

      constructor() {
        super();
        this.addController({
          hostUpdate: () => {
            if (!this.context || this.context === this.binding) return;
            this.unbind?.();
            this.binding = this.context;
            const { dataContext, componentModel } = this.binding;
            this.unbind = draftsFor(dataContext.dataModel).bindLayout(
              dataContext,
              componentModel.id,
              () => (api === v1.A2uiModal ? this.isOpen : this.activeIndex),
            );
          },
        });
      }

      disconnectedCallback() {
        this.unbind?.();
        this.unbind = undefined;
        this.binding = undefined;
        super.disconnectedCallback();
      }
    }
    return { ...api, tagName: 'omochi-' + api.tagName, element: BoundLayout };
  }

  return { ...api, tagName: 'omochi-' + api.tagName, element: DisplayElement };
}

// Custom element constructors must be stable across catalogs and surfaces.
const displayElements = new Map<
  WebComponentImplementation,
  WebComponentImplementation
>();
for (const api of v1.basicCatalog.components.values())
  displayElements.set(api, displayElement(api));

function restoreDraftControls(host: HTMLElement, type: string, value: unknown) {
  if (type === 'DateTimeInput') {
    restoreClock(host, parseClock(value), calendarDate(value));
    return;
  }
  for (const input of host.querySelectorAll<
    HTMLInputElement | HTMLTextAreaElement
  >('input, textarea')) {
    if (
      input instanceof HTMLInputElement &&
      (input.type === 'checkbox' || input.type === 'radio')
    ) {
      input.checked = Array.isArray(value)
        ? value.includes(input.value)
        : typeof value === 'string'
          ? input.value === value
          : value === true;
    } else if (type !== 'ChoicePicker') {
      input.value = displayText(value);
    }
  }
}

/** Host an upstream basic element while retaining React resource-policy wrappers. */
function BasicView({
  implementation,
  context,
  captureEdit,
  draftEditor = false,
  clockValue,
  previousClock,
  radioGroup,
  clockMin,
  clockMax,
}: {
  implementation: WebComponentImplementation;
  context: ComponentContext;
  captureEdit?: (event: Event) => void;
  draftEditor?: boolean;
  clockValue?: string;
  previousClock?: ReturnType<typeof parseClock>;
  radioGroup?: string;
  clockMin?: unknown;
  clockMax?: unknown;
}) {
  const host = useRef<
    (HTMLElement & { updateComplete?: Promise<unknown> }) | null
  >(null);
  implementation = displayElements.get(implementation) ?? implementation;
  const owners = useContext(DraftRows);
  const data = context.dataContext;
  const { id, type, properties } = context.componentModel;
  const path = inputPath(data, properties.value);
  useLayoutEffect(() => {
    if (!draftEditor) return;
    return draftsFor(data.dataModel).bindEditor(data, owners, id, (value) => {
      if (host.current) restoreDraftControls(host.current, type, value);
    });
  }, [draftEditor, data, id, type, path, owners, properties.variant]);
  useLayoutEffect(() => {
    if (type !== 'Slider' || !host.current) return;
    const element = host.current as HTMLElement & {
      controller?: { props?: { value?: unknown } };
      addController(controller: { hostUpdated(): void }): void;
      removeController(controller: { hostUpdated(): void }): void;
    };
    // Browsers clamp range inputs when min/max change, even when the
    // model's value did not change and Lit would skip the value binding.
    const controller = {
      hostUpdated: () => {
        // A missing HTML step defaults to 1, snapping fractional model values.
        for (const input of element.querySelectorAll<HTMLInputElement>(
          'input[type=range]',
        ))
          if (!input.hasAttribute('step')) input.step = 'any';
        const resolved =
          path !== undefined
            ? data.dataModel.get(path)
            : (element.controller?.props?.value ?? properties.value);
        if (typeof resolved === 'number')
          restoreDraftControls(element, type, resolved);
      },
    };
    element.addController(controller);
    controller.hostUpdated();
    return () => element.removeController(controller);
  }, [type, path, data, properties.value]);
  // Lit also renders when a filter changes without a React update.
  // Scope the group to the mounted occurrence, even for non-ASCII row keys.
  useLayoutEffect(() => {
    if (!radioGroup || !host.current) return;
    const element = host.current as HTMLElement & {
      addController(c: { hostUpdated(): void }): void;
      removeController(c: { hostUpdated(): void }): void;
    };
    const controller = {
      hostUpdated() {
        for (const radio of element.querySelectorAll<HTMLInputElement>(
          'input[type=radio]',
        )) {
          if (radio.name !== radioGroup) radio.name = radioGroup;
        }
      },
    };
    element.addController(controller);
    controller.hostUpdated();
    return () => element.removeController(controller);
  }, [radioGroup]);
  // Lit compares HH:mm and the date separately. A server reset that only
  // changes the hidden seconds must also replace incomplete local edits.
  const resetClock = useRef(false);
  useLayoutEffect(() => {
    resetClock.current = true;
  }, [context.dataContext.dataModel, clockValue]);
  // Updating only a constraint must not reset an unfinished local edit.
  useLayoutEffect(() => {
    const element = host.current;
    if (!element || clockValue === undefined) return;
    const clock = parseClock(clockValue);
    if (clockValue !== '' && !clock) return;
    let active = true;
    let cleanup: (() => void) | undefined;
    void element.updateComplete?.then(() => {
      if (!active) return;
      const date = element.querySelector<HTMLInputElement>('input[type=date]');
      const time = element.querySelector<HTMLInputElement>('input[type=time]');
      const source = clock ?? previousClock;
      const updateLimits = () => {
        const day = resetClock.current ? clock?.date : date?.value;
        for (const side of ['min', 'max'] as const) {
          const raw = side === 'min' ? clockMin : clockMax;
          // A first edit has no offset, just like a floating clock value.
          const bound = clockLimit(raw, source?.zone ?? '', !!date);
          // Even assigning an unchanged limit resets Chromium's digit buffer.
          const dateLimit = bound?.date ?? calendarDate(raw) ?? '';
          const timeLimit =
            bound &&
            (!date || !bound.date || bound.date === (day || source?.date))
              ? bound.time
              : '';
          if (date && date[side] !== dateLimit) date[side] = dateLimit;
          if (time && time[side] !== timeLimit) time[side] = timeLimit;
        }
      };
      updateLimits();
      // Selecting a day does not update the model until a time is entered.
      element.addEventListener('change', updateLimits, true);
      cleanup = () => element.removeEventListener('change', updateLimits, true);
      if (resetClock.current) {
        restoreClock(element, clock);
        resetClock.current = false;
      }
    });
    return () => {
      active = false;
      cleanup?.();
    };
  }, [context, clockValue, previousClock, clockMin, clockMax]);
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
      if (captureEdit) {
        const events = ['input', 'change', 'blur'];
        for (const type of events)
          element.addEventListener(type, captureEdit, true);
        return () => {
          for (const type of events)
            element.removeEventListener(type, captureEdit, true);
        };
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
  if (value !== null && typeof value === 'object') return JSON.stringify(value);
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

const DraftRows = createContext<readonly DraftOwner[]>([]);

function TemplateRow({
  template,
  binding,
  row,
  children,
}: DraftOwner & { children: ReactNode }) {
  const ancestors = useContext(DraftRows);
  const owners = useMemo(
    () => [...ancestors, { template, binding, row }],
    [ancestors, template, binding, row],
  );
  return <DraftRows.Provider value={owners}>{children}</DraftRows.Provider>;
}

// A server reset or a new binding discards incomplete browser input. A
// change to a limit alone must keep the mounted fields and their contents.
function useDraftField(
  context: ComponentContext,
  mode: string,
  value: unknown,
) {
  const owners = useContext(DraftRows);
  const { dataContext } = context;
  const model = dataContext.dataModel;
  const { id, properties } = context.componentModel;
  const target = inputPath(dataContext, properties.value);
  const fieldState = useMemo(
    () =>
      draftsFor(model).field(target, owners, {
        id,
        base: dataContext.path,
      }),
    [owners, model, target, id, dataContext.path, mode],
  );
  useLayoutEffect(fieldState.mount, [fieldState]);
  useLayoutEffect(() => {
    fieldState.incomplete(false, false);
  }, [value, fieldState]);
  const revision = useSignalValue(fieldState.revision);
  const binding = JSON.stringify([revision, dataContext.path, target, mode]);
  return { fieldState, binding };
}

function DraftEditor({
  context,
  implementation,
}: {
  context: ComponentContext;
  implementation: WebComponentImplementation;
}) {
  return (
    <BasicView implementation={implementation} context={context} draftEditor />
  );
}

function NumberInput({
  context,
  value,
  setValue,
}: {
  context: ComponentContext;
  value: unknown;
  setValue?: (next: string) => void;
}) {
  const { fieldState, binding } = useDraftField(context, 'number', value);
  function editNumber(event: Event) {
    const input = event.target;
    if (!(input instanceof HTMLInputElement) || input.type !== 'number') return;
    // A sign or a partial exponent shares the DOM value of an explicit clear.
    const incomplete = input.validity.badInput;
    const pending = fieldState.isIncomplete;
    fieldState.incomplete(incomplete, event.type !== 'blur');
    if (incomplete && event.type === 'input') event.stopPropagation();
    if (
      pending &&
      !incomplete &&
      event.type === 'blur' &&
      input.value !== value
    )
      setValue?.(input.value);
  }
  return (
    <BasicView
      key={binding}
      implementation={v1.A2uiTextField}
      context={context}
      captureEdit={editNumber}
      draftEditor
    />
  );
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
      const aria = accessible(props.accessibility);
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
          ...aria,
          role: tag === 'span' && aria['aria-label'] ? 'note' : undefined,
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
      const aria = accessible(props.accessibility);
      const images = useContext(ResourceContext);
      if (typeof props.url !== 'string' || !props.url) return null;
      const description = aria['aria-label'] || displayText(props.description);
      if (policy !== 'native' || images.scopedImages || images.imageScope)
        return (
          <ScopedImage
            scope={images.imageScope}
            aria={aria}
            uri={props.url}
            description={description}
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
                {...aria}
                alt={description}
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
    'TextField',
    createComponentImplementation(v1.A2uiTextField, ({ props, context }) =>
      props.variant === 'number' ? (
        <NumberInput
          context={context}
          value={props.value}
          setValue={props.setValue}
        />
      ) : (
        <DraftEditor implementation={v1.A2uiTextField} context={context} />
      ),
    ),
  );
  for (const api of [v1.A2uiCheckBox, v1.A2uiSlider] as const) {
    views.set(
      api.name,
      createComponentImplementation(api, ({ context }) => (
        <DraftEditor implementation={api} context={context} />
      )),
    );
  }
  views.set(
    'ChoicePicker',
    createComponentImplementation(v1.A2uiChoicePicker, ({ context }) => {
      const group = useId();
      return (
        <BasicView
          implementation={v1.A2uiChoicePicker}
          context={context}
          radioGroup={group}
          draftEditor
        />
      );
    }),
  );
  views.set(
    'DateTimeInput',
    createComponentImplementation(
      v1.A2uiDateTimeInput,
      ({ props, context }) => {
        const clock = parseClock(props.value);
        const cleared = useRef<ReturnType<typeof parseClock>>(undefined);
        const { fieldState, binding } = useDraftField(
          context,
          props.enableDate ? (props.enableTime ? 'datetime' : 'date') : 'time',
          props.value,
        );
        useLayoutEffect(() => {
          cleared.current = undefined;
        }, [context.dataContext.dataModel, binding]);
        useLayoutEffect(() => {
          if (props.value !== '') cleared.current = undefined;
        }, [props.value]);

        function editClock(event: Event) {
          const field = event.target;
          if (
            !(field instanceof HTMLInputElement) ||
            (field.type !== 'time' && field.type !== 'date')
          )
            return;
          const host = event.currentTarget as HTMLElement;
          const dateField =
            host.querySelector<HTMLInputElement>('input[type=date]');
          const timeField =
            host.querySelector<HTMLInputElement>('input[type=time]');
          const edited = event.type !== 'blur';
          // An unfinished segment can leave value empty without firing change.
          // Check both controls on blur as well, before treating it as a clear.
          if (dateField?.validity.badInput || timeField?.validity.badInput) {
            if (event.type === 'change') event.stopPropagation();
            fieldState.incomplete(true, edited);
            return;
          }
          if (event.type === 'input') return;
          const date = dateField?.value;
          const time = timeField?.value;
          // Deleting the last segment may also leave value unchanged. Commit
          // that clear on blur only if this field had an unfinished edit.
          const pending = !edited && fieldState.isIncomplete;
          if (
            !date &&
            !time &&
            (pending || (props.enableTime && event.type === 'change'))
          ) {
            if (event.type === 'change') event.stopPropagation();
            fieldState.incomplete(false);
            if (clock) cleared.current = clock;
            if (props.value !== '') props.setValue?.('');
            return;
          }
          if (!props.enableTime) {
            fieldState.incomplete(false, edited);
            // Browsers permit typing past the picker bounds. Let the Basic
            // handler commit valid dates (including a clear) only.
            const day = field.value;
            if (limitDateTime(day, props) !== day) {
              if (event.type === 'change') event.stopPropagation();
              const typing = edited && document.activeElement === field;
              fieldState.incomplete(typing);
              // Chromium fires change for each digit. Replacing a focused
              // field after the first digit would discard its input buffer.
              if (!typing)
                field.value = clock?.date ?? calendarDate(props.value) ?? '';
            } else if (pending && day !== props.value) {
              // A limit may have changed since we suppressed the change.
              props.setValue?.(day);
            }
            return;
          }
          const incomplete =
            Boolean(props.enableDate) && Boolean(date) !== Boolean(time);
          if (event.type === 'change') event.stopPropagation();
          if (incomplete || !time || (!edited && !pending)) {
            fieldState.incomplete(incomplete, edited);
            return;
          }
          const source = clock ?? cleared.current;
          const day = date ? date + (source?.separator ?? 'T') : '';
          const suffix = source?.suffix ?? (date ? ':00' : '');
          const value = day + time.slice(0, 5) + suffix;
          const next = limitDateTime(value, props);
          if (
            next === emptyRange ||
            (next !== value &&
              event.type === 'change' &&
              document.activeElement === field)
          ) {
            fieldState.incomplete(true, edited);
            return;
          }
          fieldState.incomplete(false);
          if (next === undefined || next === props.value) {
            // The model stays unchanged, so no render will reset these fields.
            restoreClock(host, clock);
            return;
          }
          props.setValue?.(next);
        }
        return (
          <BasicView
            key={binding}
            implementation={v1.A2uiDateTimeInput}
            context={context}
            captureEdit={editClock}
            draftEditor
            previousClock={cleared.current}
            clockMin={props.min}
            clockMax={props.max}
            clockValue={
              props.enableTime && typeof props.value === 'string'
                ? props.value
                : undefined
            }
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
        // The group owns its name. React's host only applies hidden/live.
        ({ props, context, buildChild }) => {
          const extensions = useSignalValue(
            context.componentModel.metadataSignal,
          )?.extensions;
          const { id, properties } = context.componentModel;
          const path = properties.children?.path;
          const owners = useContext(DraftRows);
          const data = context.dataContext;
          // Register every List before the layout effects attach editors to
          // pending drafts, including editors in earlier siblings.
          useInsertionEffect(
            () =>
              typeof path === 'string'
                ? draftsFor(data.dataModel).bindTemplate(data, id, owners, path)
                : undefined,
            [data, id, path, owners],
          );
          const isList = api.name === 'List';
          const list = isList ? extensions?.omochiListStyle : undefined;
          const tag =
            list === 'ordered' ? 'ol' : list === 'unordered' ? 'ul' : 'div';
          const direction =
            api.name === 'Row' ||
            ('direction' in props && props.direction === 'horizontal')
              ? 'row'
              : 'column';
          const aria = accessible(props.accessibility);
          const occurrences = new Map<string, number>();
          return createElement(
            tag,
            {
              role:
                tag !== 'div'
                  ? undefined
                  : isList
                    ? 'list'
                    : aria['aria-label']
                      ? 'group'
                      : undefined,
              ...aria,
              style: layoutStyle(props, direction),
            },
            Array.isArray(props.children) &&
              props.children.map((child) => {
                const node =
                  typeof child === 'string'
                    ? buildChild(child)
                    : buildChild(child.id, child.basePath);
                // React collapses a child with the same data path to its ID.
                const content =
                  typeof path === 'string' ? (
                    <TemplateRow
                      template={context.componentModel.id}
                      binding={pointer(data.resolvePath(path)) || '/'}
                      row={
                        typeof child === 'string' ? data.path : child.basePath
                      }
                    >
                      {node}
                    </TemplateRow>
                  ) : (
                    node
                  );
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
          <span
            role="status"
            {...accessible(props.accessibility)}
            style={weightStyle(props.weight)}
          >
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
          <span
            role="status"
            {...accessible(props.accessibility)}
            style={weightStyle(props.weight)}
          >
            Audio unavailable
          </span>
        );
      const description = displayText(props.description);
      const aria = accessible(props.accessibility);
      return (
        <NativeResource uri={props.url}>
          {(src) => (
            <div style={weightStyle(props.weight)}>
              <audio
                style={{ maxWidth: '100%' }}
                controls
                {...aria}
                aria-label={aria['aria-label'] || description || undefined}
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
    [...catalog.components].map(([name, component]) => {
      const view = views.get(name);
      return view
        ? { ...view, [innerView]: true }
        : displayElements.get(component)!;
    }),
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
  const { label, description } = displayName(value ?? {});
  return {
    'aria-label': label || undefined,
    'aria-description': description || undefined,
    'aria-live': value?.live,
    'aria-hidden':
      typeof value?.hidden === 'boolean' ? value.hidden : undefined,
  };
}
