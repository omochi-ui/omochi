import { A2uiSnapshot } from '@omochi-ui/core';
import { App, schema } from '@omochi-ui/sdk';
import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { Catalog, type A2uiMessage } from '@a2ui/web_core/v0_9';
import { createComponentImplementation } from '@a2ui/react/v0_9';
import { z } from 'zod';
import { createA2uiRenderer } from '../src/a2ui.js';
import { isA2uiMessage } from '../src/messages.js';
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

test('action metadata preserves opaque surface IDs as own keys on the wire', async (t) => {
  const messages: {
    action: { name: string; surfaceId: string };
    metadata: { a2uiClientDataModel: { surfaces: Record<string, unknown> } };
  }[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage: (message) => messages.push(JSON.parse(JSON.stringify(message))),
  });
  t.after(() => renderer.close());

  for (const [surfaceId, sendDataModel] of [
    ['__proto__', true],
    ['folder/ draft ', true],
    ['hidden', false],
  ] as const) {
    renderer.apply([
      {
        version: 'v0.9',
        createSurface: {
          surfaceId,
          catalogId: resourceCatalog.id,
          sendDataModel,
        },
      },
      {
        version: 'v0.9',
        updateDataModel: { surfaceId, value: { draft: surfaceId } },
      },
    ]);
  }
  const surface = renderer.processor.model.getSurface('__proto__')!;
  await surface.dispatchAction(
    { event: { name: 'save', context: {} } },
    'root',
  );
  expect(messages).toHaveLength(1);
  const { action, metadata } = messages[0]!;
  expect(action).toMatchObject({ name: 'save', surfaceId: '__proto__' });
  const surfaces = metadata.a2uiClientDataModel.surfaces;
  expect(Object.keys(surfaces).sort()).toEqual(['__proto__', 'folder/ draft ']);
  expect(surfaces['__proto__']).toEqual({ draft: '__proto__' });
  expect(surfaces['folder/ draft ']).toEqual({ draft: 'folder/ draft ' });
});

test('rejects empty surface IDs before creating or mutating a surface', (t) => {
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage() {},
  });
  t.after(() => renderer.close());
  const invalid: A2uiMessage[] = [
    {
      version: 'v0.9',
      createSurface: { surfaceId: '', catalogId: resourceCatalog.id },
    },
    {
      version: 'v0.9',
      updateComponents: {
        surfaceId: '',
        components: [{ id: 'root', component: 'Text', text: 'Draft' }],
      },
    },
    { version: 'v0.9', updateDataModel: { surfaceId: '', value: 1 } },
    { version: 'v0.9', deleteSurface: { surfaceId: '' } },
  ];
  for (const message of invalid) {
    expect(() => renderer.apply([message])).toThrow(
      'Surface ID must be a nonempty string',
    );
    expect(renderer.getSnapshot()).toEqual([]);
  }
});

test('A2UI fixture round trips input and removes and recreates a surface without an SDK', async (t) => {
  const { GenericBinder, ComponentContext, ButtonApi } =
    await import('@a2ui/web_core/v0_9');
  const fixture = await Bun.file(
    new URL('../../../spec/fixtures/basic.json', import.meta.url),
  ).json();
  const messages: import('@omochi-ui/core/browser').ClientMessage[] = [];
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
      model.delete('/missing');
      expect(model.get('/')).toBeNull();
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

test('every live wire edit agrees with a new connection receiving the SDK snapshot', (t) => {
  const live = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage() {},
  });
  const replay = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage() {},
  });
  t.after(() => live.close());
  t.after(() => replay.close());
  const snapshot = new A2uiSnapshot();
  const create: A2uiMessage = {
    version: 'v0.9',
    createSurface: {
      surfaceId: 'main',
      catalogId: resourceCatalog.id,
      sendDataModel: true,
    },
  };
  snapshot.apply(create);
  live.apply([create]);
  const model = live.processor.model.getSurface('main')!.dataModel;
  model.delete('/missing');
  expect(model.get('/')).toBeUndefined();
  const edits: [string, unknown?][] = [
    ['/0', 'first'],
    ['/3', 'last'],
    ['/1'],
    ['/', null],
    ['/0/name', 'row'],
    ['', 5],
    ['/a', false],
    ['/a/b', 2],
    ['/a//b', 3],
    ['/a/', { b: 4 }],
    ['/a~1b/~0k', 5],
    ['/rows', [1, 2]],
    ['/rows/0/name', 'first'],
    ['/rows/0'],
    ['/a//b'],
    ['/'],
    ['/0', 'first'],
    ['/10001', 'sparse'],
    ['/', { rows: Array(100003).fill(0) }],
    ['/rows/100001/name', 'updated'],
    ['/rows/100002', 'last'],
    ['/rows/100003', 'appended'],
    ['/rows/100002'],
  ];
  for (const [path, value] of edits) {
    const edit: A2uiMessage = {
      version: 'v0.9',
      updateDataModel: {
        surfaceId: 'main',
        path,
        ...(value !== undefined && { value }),
      },
    };
    snapshot.apply(edit);
    live.apply([edit]);
    replay.reset();
    replay.apply(JSON.parse(JSON.stringify(snapshot.messages())));
    const replayModel = replay.processor.model.getSurface('main')!.dataModel;
    expect(model.get('/')).toStrictEqual(replayModel.get('/'));
    expect(live.processor.getClientDataModel()).toStrictEqual(
      replay.processor.getClientDataModel(),
    );
  }

  const rejected: A2uiMessage = {
    version: 'v0.9',
    updateDataModel: {
      surfaceId: 'main',
      path: '/extra/50000/50001',
      value: 'over budget',
    },
  };
  expect(() => snapshot.apply(rejected)).toThrow(RangeError);
  expect(() => live.apply([rejected])).toThrow(RangeError);
  expect(model.get('/extra')).toBeUndefined();
  expect(model.get('/rows/100001/name')).toBe('updated');
  expect(model.get('/rows/100002')).toBe('appended');
  expect(model.get('/rows/100003')).toBeUndefined();
  replay.reset();
  replay.apply(JSON.parse(JSON.stringify(snapshot.messages())));
  expect(
    replay.processor.model.getSurface('main')!.dataModel.get('/'),
  ).toStrictEqual(model.get('/'));
});

test('wire edits preserve live drafts and notify bindings with escaped and empty pointer segments', (t) => {
  const live = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage() {},
  });
  t.after(() => live.close());
  live.apply([
    {
      version: 'v0.9',
      createSurface: { surfaceId: 'main', catalogId: resourceCatalog.id },
    },
  ]);
  const model = live.processor.model.getSurface('main')!.dataModel;
  model.set('/$local/form/name', 'edited');
  model.set('/a~1b/answer', 'ordinary');
  const changes: unknown[] = [];
  const sub = model.subscribe('/a~1b//~0answer', (value) =>
    changes.push(value),
  );
  t.after(() => sub.unsubscribe());
  const update = (value?: unknown): A2uiMessage => ({
    version: 'v0.9',
    updateDataModel: {
      surfaceId: 'main',
      path: '/a~1b//~0answer',
      ...(value !== undefined && { value }),
    },
  });
  live.apply([update(3)]);
  expect(model.get('/a~1b//~0answer')).toBe(3);
  expect(sub.value).toBe(3);
  model.set('/a~1b//~0answer', 4);
  live.apply([update(null), update()]);
  expect(changes).toEqual([3, 4, null, undefined]);
  expect(model.get('/a~1b/answer')).toBe('ordinary');
  expect(model.get('/$local/form/name')).toBe('edited');
});

test('SDK text fields with literal JSON keys bind, update, and delete their own values', async (t) => {
  const { ComponentContext, GenericBinder, TextFieldApi } =
    await import('@a2ui/web_core/v0_9');
  const names = ['constructor', '__proto__', 'prototype', 'ordinary'];
  const app = new App({});
  app.surface('main', (ui) => {
    for (const name of names)
      ui.textField(name, { label: name, default: name });
  });
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage() {},
  });
  t.after(() => renderer.close());
  for (const message of app.build().surface('main')) {
    if (!isA2uiMessage(message))
      throw new Error('Expected an SDK surface message');
    renderer.apply([message]);
  }

  const surface = renderer.processor.model.getSurface('main')!;
  for (const name of names) {
    const binder = new GenericBinder<{
      value?: string;
      setValue(value: string): void;
    }>(new ComponentContext(surface, `input:${name}`), TextFieldApi.schema);
    t.after(() => binder.dispose());
    const changes: (string | undefined)[] = [];
    const subscription = binder.subscribe((props) => changes.push(props.value));
    t.after(() => subscription.unsubscribe());
    expect(binder.snapshot.value).toBe(name);
    renderer.apply([
      {
        version: 'v0.9',
        updateDataModel: { surfaceId: 'main', path: `/inputs/${name}` },
      },
    ]);
    expect(surface.dataModel.hasPath(`/inputs/${name}`)).toBe(false);
    expect(binder.snapshot.value).toBeUndefined();
    binder.snapshot.setValue('edited');
    expect(changes).toContain(undefined);
    expect(changes.at(-1)).toBe('edited');
    const inputs = surface.dataModel.get<Record<string, unknown>>('/inputs');
    expect(Object.hasOwn(inputs, name)).toBe(true);
    expect(inputs[name]).toBe('edited');
    expect(Object.getPrototypeOf(inputs)).toBe(Object.prototype);
  }
});

test('deleting a missing local binding preserves its scalar parent', (t) => {
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage() {},
  });
  t.after(() => renderer.close());
  renderer.apply([
    {
      version: 'v0.9',
      createSurface: { surfaceId: 'main', catalogId: resourceCatalog.id },
    },
  ]);
  const model = renderer.processor.model.getSurface('main')!.dataModel;
  model.set('/', { inputs: 'retained' });
  for (const path of [
    '/inputs/ordinary',
    '/inputs/constructor',
    '/inputs//x',
  ]) {
    model.delete(path);
    expect(model.get('/')).toEqual({ inputs: 'retained' });
  }
});

test('submitting a field preserves literal action input keys through SDK validation', async (t) => {
  const { ButtonApi, ComponentContext, GenericBinder, TextFieldApi } =
    await import('@a2ui/web_core/v0_9');
  const key = '__proto__';
  const app = new App({});
  const handled: unknown[] = [];
  const submit = app.action(
    'submit',
    schema.object({
      [key]: schema.string(),
      rows: schema.array(schema.object({ [key]: schema.string() })),
      ordinary: schema.string(),
    }),
    (input) => {
      handled.push(input);
    },
  );
  app.surface('main', (ui) => {
    const field = ui.local(key, 'initial');
    ui.textField(key, { label: 'Name', bind: field.bind() });
    ui.button(
      'Submit',
      submit.call({
        [key]: field.value(),
        rows: [{ [key]: field.value() }],
        ordinary: 'control',
      }),
    );
  });
  const runtime = app.build();
  t.after(() => runtime.shutdown());
  const messages: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage: (message) => messages.push(message),
  });
  t.after(() => renderer.close());
  for (const message of runtime.surface('main')) {
    if (!isA2uiMessage(message))
      throw new Error('Expected an SDK surface message');
    renderer.apply([message]);
  }
  const surface = renderer.processor.model.getSurface('main')!;
  const field = new GenericBinder<{ setValue(value: string): void }>(
    new ComponentContext(surface, `input:${key}`),
    TextFieldApi.schema,
  );
  const button = new GenericBinder<{ action(): Promise<void> }>(
    new ComponentContext(surface, 'action:submit'),
    ButtonApi.schema,
  );
  t.after(() => field.dispose());
  t.after(() => button.dispose());
  field.snapshot.setValue('edited');
  await button.snapshot.action();
  expect(messages).toHaveLength(1);
  await runtime.handle(JSON.parse(JSON.stringify(messages[0])));
  expect(handled).toStrictEqual([
    {
      [key]: 'edited',
      rows: [{ [key]: 'edited' }],
      ordinary: 'control',
    },
  ]);
});

test('v0.9 repeated child references have the same surface expansion limit', (t) => {
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage() {},
  });
  t.after(() => renderer.close());
  const version = 'v0.9';
  const surfaceId = 'legacy';
  renderer.apply([
    { version, createSurface: { surfaceId, catalogId: resourceCatalog.id } },
  ]);
  const components = [
    { id: 'root', component: 'Column', children: ['row', 'row'] },
    { id: 'row', component: 'Row', children: Array(5000).fill('label') },
    { id: 'label', component: 'Text', text: 'ok' },
  ];
  expect(() =>
    renderer.apply([{ version, updateComponents: { surfaceId, components } }]),
  ).toThrow();
  expect(
    renderer.processor.model.getSurface(surfaceId)!.componentsModel.get('root'),
  ).toBeUndefined();
});
