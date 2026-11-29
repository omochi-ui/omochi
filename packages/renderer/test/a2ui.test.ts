import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { Catalog, type A2uiMessage } from '@a2ui/web_core/v0_9';
import { createComponentImplementation } from '@a2ui/react/v0_9';
import { z } from 'zod';
import { createA2uiRenderer } from '../src/a2ui.js';
import { resourceCatalog } from '../src/resources.js';

test('each update uses the active catalog for its component, including after surface recreation', (t) => {
  const customButton = createComponentImplementation(
    {
      name: 'Button',
      schema: z.object({
        action: z.object({
          event: z.object({
            context: z.object({
              severity: z.object({ level: z.number() }),
            }),
          }),
        }),
      }),
    },
    () => null,
  );
  const custom = new Catalog(
    'https://example.org/custom',
    'v0.9',
    [customButton],
    [...resourceCatalog.functions.values()],
  );
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog, custom],
    onMessage() {},
  });
  t.after(() => renderer.close());
  const create = (catalogId: string): A2uiMessage => ({
    version: 'v0.9',
    createSurface: { surfaceId: 'main', catalogId },
  });
  const remove: A2uiMessage = {
    version: 'v0.9',
    deleteSurface: { surfaceId: 'main' },
  };
  const customUpdate = (catalogId?: string): A2uiMessage => ({
    version: 'v0.9',
    updateComponents: {
      surfaceId: 'main',
      components: [
        {
          id: 'root',
          component: 'Button',
          ...(catalogId && { catalogId }),
          action: { event: { context: { severity: { level: 3 } } } },
        },
      ],
    },
  });
  const sdkUpdate: A2uiMessage = {
    version: 'v0.9',
    updateComponents: {
      surfaceId: 'main',
      components: [
        {
          id: 'root',
          component: 'Button',
          child: 'label',
          action: { event: { name: 'run', context: { input: null } } },
        },
        { id: 'label', component: 'Text', text: 'Run' },
      ],
    },
  };
  renderer.apply([
    create(custom.id),
    customUpdate(),
    remove,
    create(resourceCatalog.id),
    sdkUpdate,
    remove,
    create(resourceCatalog.id),
    customUpdate(custom.id),
    customUpdate(),
  ]);
  expect(
    renderer.processor.model.getSurface('main')?.componentsModel.get('root')
      ?.catalog,
  ).toBe(custom);
});

test('standalone actions reject unresolved paths and preserve resolved null inputs', async (t) => {
  const { GenericBinder, ComponentContext, ButtonApi } =
    await import('@a2ui/web_core/v0_9');
  const messages: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage: (message) => messages.push(message),
  });
  t.after(() => renderer.close());
  renderer.apply([
    {
      version: 'v0.9',
      createSurface: { surfaceId: 'main', catalogId: resourceCatalog.id },
    },
    {
      version: 'v0.9',
      updateComponents: {
        surfaceId: 'main',
        components: [
          {
            id: 'root',
            component: 'Button',
            child: 'label',
            action: {
              event: { name: 'run', context: { input: { path: '/missing' } } },
            },
          },
          { id: 'label', component: 'Text', text: 'Run' },
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const errors: string[] = [];
  surface.onError.subscribe((error) => {
    errors.push(String(error.message));
  });
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'root'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  await binder.snapshot.action();
  expect(messages).toEqual([]);
  expect(errors.join(' ')).toContain('action input could not be resolved');
  surface.dataModel.set('/missing', { count: 3 });
  await binder.snapshot.action();
  expect(messages).toHaveLength(1);
  expect(messages[0]).toMatchObject({
    action: { context: { input: { count: 3 } } },
  });
  renderer.apply([
    {
      version: 'v0.9',
      updateComponents: {
        surfaceId: 'main',
        components: [
          {
            id: 'void',
            component: 'Button',
            child: 'label',
            action: { event: { name: 'run', context: { input: null } } },
          },
        ],
      },
    },
  ]);
  const voidBinder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'void'),
    ButtonApi.schema,
  );
  t.after(() => voidBinder.dispose());
  await voidBinder.snapshot.action();
  expect(messages).toHaveLength(2);
  expect(messages[1]).toMatchObject({ action: { context: { input: null } } });
});

test('standalone renderer accepts opaque surface IDs and disposes them', () => {
  const messages: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage: (message) => messages.push(message),
  });
  try {
    renderer.apply([
      {
        version: 'v0.9',
        createSurface: {
          surfaceId: 'opaque/id',
          catalogId: resourceCatalog.id,
        },
      },
    ]);
    expect(renderer.getSnapshot()).toEqual(['opaque/id']);
    expect(messages).toEqual([]);
    renderer.reset();
    expect(renderer.getSnapshot()).toEqual([]);
    renderer.close();
    renderer.close();
    expect(() => renderer.apply([])).toThrow('Renderer is closed');
  } finally {
    renderer.close();
  }
});

test('A2UI fixture round trips input and removes and recreates a surface without an SDK', async (t) => {
  const { GenericBinder, ComponentContext, ButtonApi } =
    await import('@a2ui/web_core/v0_9');
  const fixture = await Bun.file(
    new URL('../../../spec/fixtures/basic.json', import.meta.url),
  ).json();
  const messages: import('@a2ui/web_core/v0_9').A2uiClientMessage[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage: (message) => messages.push(message),
  });
  t.after(() => renderer.close());
  renderer.apply(fixture.initialMessages);
  const surface = renderer.processor.model.getSurface('main')!;
  const binder = new GenericBinder<{ action: () => void }>(
    new ComponentContext(surface, 'action:run'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  surface.dataModel.set('/$local/form/temperature', 75);
  binder.snapshot.action();
  await Promise.resolve();
  expect(messages).toHaveLength(1);
  const message = messages[0]!;
  expect('action' in message && message.action.context.input).toEqual({
    temperature: 75,
  });
  renderer.apply(fixture.afterActionMessages);
  renderer.apply([{ version: 'v0.9', deleteSurface: { surfaceId: 'main' } }]);
  expect(renderer.getSnapshot()).toEqual([]);
  renderer.apply(fixture.initialMessages);
  expect(renderer.getSnapshot()).toEqual(['main']);
  expect(renderer.processor.model.getSurface('main')).not.toBe(surface);
});

test('live v0.9 nulls and deletions resolve like a replayed model', async (t) => {
  const { ButtonApi, ComponentContext, GenericBinder, getValue } =
    await import('@a2ui/web_core/v0_9');
  const outputs: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage(message) {
      if ('action' in message) outputs.push(message.action.context.input);
    },
  });
  t.after(() => renderer.close());
  const surfaceId = 'main';
  const create: A2uiMessage = {
    version: 'v0.9',
    createSurface: {
      surfaceId,
      catalogId: resourceCatalog.id,
      sendDataModel: true,
    },
  };
  const components: A2uiMessage = {
    version: 'v0.9',
    updateComponents: {
      surfaceId,
      components: [
        {
          id: 'root',
          component: 'Button',
          child: 'label',
          action: {
            event: {
              name: 'choose',
              context: { input: { path: '/form/selection' } },
            },
          },
        },
        { id: 'label', component: 'Text', text: 'Choose' },
      ],
    },
  };
  const update = (path: string, value?: unknown): A2uiMessage => ({
    version: 'v0.9',
    updateDataModel: {
      surfaceId,
      path,
      ...(value === undefined ? {} : { value }),
    },
  });
  const initial = { form: { selection: 5 }, list: [10, 20, 30] };
  const replay = { form: { selection: null }, list: [10, 30] };
  for (const edits of [
    [update('/', initial), update('/form/selection', null), update('/list/1')],
    [update('/', replay)],
  ]) {
    renderer.apply([create, components, ...edits]);
    const surface = renderer.processor.model.getSurface(surfaceId)!;
    const model = surface.dataModel;
    expect(model.get('/')).toEqual(replay);
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, 'root'),
      ButtonApi.schema,
    );
    try {
      await binder.snapshot.action();
      expect(outputs.pop()).toBeNull();
      renderer.apply([update('/form/selection')]);
      expect(model.hasPath('/form/selection')).toBe(false);
      await binder.snapshot.action();
      expect(outputs).toEqual([]);
      const root = model.getSignal('/');
      renderer.apply([update('/', null)]);
      expect(getValue(root)).toBeNull();
      expect(renderer.processor.getClientDataModel()).toMatchObject({
        surfaces: { main: null },
      });
      renderer.apply([update('/')]);
      expect(getValue(root)).toBeUndefined();
      renderer.apply([update('/form/selection', 42)]);
      await binder.snapshot.action();
      expect(outputs.pop()).toBe(42);
    } finally {
      binder.dispose();
      renderer.reset();
    }
  }
});
