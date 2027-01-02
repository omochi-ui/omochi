import { draftsFor } from '../src/drafts.js';
import { readFileSync } from 'node:fs';
import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { A2uiSnapshot } from '@omochi-ui/core/browser';
import {
  Catalog,
  ComponentContext,
  createFunctionImplementation,
  GenericBinder,
  MessageProcessor,
  NodeResolver,
} from '@a2ui/web_core';
import {
  ActionSchema,
  ComponentCommonSchema,
  ComponentIdSchema,
  DynamicStringSchema,
} from '@a2ui/web_core/v1_0';
import { createComponentImplementation } from '@a2ui/react';
import { z } from 'zod';
import { ButtonApi } from '@a2ui/web_core/catalogs/basic/v1';
import { createA2uiRenderer } from '../src/a2ui.js';
import { applyDirectCreate } from '../src/data-patch.js';
import { validateExpansion } from '../src/expansion.js';
import { createV1Catalog } from '../src/resources.js';

const catalog = createV1Catalog('native');
const main = { surfaceId: 'main', catalogId: catalog.id };
const version = '1.0';
const text = { component: 'Text', id: 'label', text: 'ok' };

function setup() {
  return createA2uiRenderer({ catalogs: [catalog], onMessage() {} });
}

test('replay of Unicode 18 extension names also depends on Web Core host tables', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const snapshot = new A2uiSnapshot();
  const name = '\u0558';
  const create = {
    version,
    createSurface: {
      ...main,
      components: [
        {
          ...text,
          id: 'root',
          '@metadata': { extensions: { [name]: 'Test' } },
        },
      ],
    },
  };
  snapshot.apply(create);
  const replay = () => renderer.apply(snapshot.messages());
  if (/^\p{XID_Start}$/u.test(name)) {
    replay();
    expect(renderer.processor.model.getSurface('main')).toBeDefined();
  } else {
    expect(replay).toThrow(/extension identifier/i);
    expect(
      renderer.processor.model.getSurface('main')?.componentsModel.get('root'),
    ).toBeUndefined();
  }
});

test('a rejected inline create leaves no surface or notifications and can be retried', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const created: string[] = [];
  const snapshots: (readonly string[])[] = [];
  renderer.apply([{ version, createSurface: { ...main, surfaceId: 'other' } }]);
  renderer.processor.onSurfaceCreated((surface) => {
    created.push(surface.id);
  });
  renderer.subscribe(() => snapshots.push(renderer.getSnapshot()));
  const field = { id: 'root', component: 'TextField', label: 'Hello' };
  const createSurface = {
    ...main,
    dataModel: { hello: null },
    components: [field],
  };
  expect(() => renderer.apply([{ version, createSurface }])).toThrow();
  expect(created).toEqual([]);
  expect(snapshots).toEqual([]);
  expect(renderer.getSnapshot()).toEqual(['other']);
  expect(renderer.processor.model.getSurface('main')).toBeUndefined();
  renderer.apply([
    {
      version,
      createSurface: {
        ...createSurface,
        components: [{ ...field, value: '' }],
      },
    },
  ]);
  expect(created).toEqual(['main']);
  expect(snapshots).toEqual([['other', 'main']]);
  expect(
    renderer.processor.model.getSurface('main')!.dataModel.get('/'),
  ).toEqual({ hello: null });
});

test('direct inline creates validate action literals before publishing exactly once', async (t) => {
  const sent: unknown[] = [];
  const processor = new MessageProcessor([catalog], (event) => {
    sent.push(event.context);
  });
  t.after(() => processor.dispose());
  const created: string[] = [];
  processor.onSurfaceCreated((surface) => created.push(surface.id));
  const insert = (title: unknown) =>
    applyDirectCreate(processor, {
      version,
      createSurface: {
        ...main,
        components: [
          {
            id: 'root',
            component: 'Button',
            child: 'label',
            action: {
              event: {
                name: 'run',
                context: { file: { path: ['folder', 'doc'], call: 5, title } },
              },
            },
          },
          text,
        ],
        dataModel: { draft: 'old' },
      },
    });
  expect(() => insert({ '@path': 123 })).toThrow();
  expect(created).toEqual([]);
  expect(processor.model.getSurface('main')).toBeUndefined();
  insert({ '@path': '/draft' });
  expect(created).toEqual(['main']);
  processor.model.deleteSurface('main');
  insert({ '@path': '/draft' });
  expect(created).toEqual(['main', 'main']);
  const surface = processor.model.getSurface('main')!;
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'root'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  surface.dataModel.set('/draft', 'new');
  await binder.snapshot.action();
  expect(sent).toEqual([
    { file: { path: ['folder', 'doc'], call: 5, title: 'new' } },
  ]);
});

test('unbudgeted inline models use the same key policy as subsequent patches', (t) => {
  const create = (vehicle: Record<string, string>) =>
    ({
      version,
      createSurface: { ...main, dataModel: { vehicle } },
    }) as const;
  const count = {
    version,
    updateDataModel: { surfaceId: main.surfaceId, path: '/count', value: 1 },
  } as const;
  const literal = { constructor: 'Acme' };
  for (const restrictDataKeys of [true, false]) {
    const renderer = createA2uiRenderer({
      catalogs: [catalog],
      restrictDataKeys,
      onMessage() {},
    });
    t.after(() => renderer.close());
    if (restrictDataKeys) {
      expect(() => renderer.apply([create(literal)])).toThrow();
      expect(
        renderer.processor.model.getSurface(main.surfaceId),
      ).toBeUndefined();
    }
    const vehicle = restrictDataKeys ? { make: 'Acme' } : literal;
    renderer.apply([create(vehicle), count]);
    const surface = renderer.processor.model.getSurface(main.surfaceId)!;
    expect(surface.dataModel.get('/')).toEqual({ vehicle, count: 1 });
  }
});

test('standalone updates and snapshot replay retain literal model keys but reject them in paths', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const vehicle = {
    constructor: 'Acme',
    prototype: 'v1',
    ['__proto__']: { make: 'Acme' },
  };
  const dataModel = { vehicle, draft: 'init' };
  const create = { version, createSurface: { ...main, dataModel } } as const;
  const patch = (path: string) =>
    ({
      version,
      updateDataModel: { surfaceId: main.surfaceId, path, value: 1 },
    }) as const;
  renderer.apply([create]);
  const live = renderer.processor.model.getSurface(main.surfaceId)!.dataModel;
  live.set('/draft', 'edited');
  renderer.apply([patch('/count')]);
  for (const key of ['constructor', 'prototype', '__proto__'])
    expect(() => renderer.apply([patch('/vehicle/' + key)])).toThrow();
  expect(live.get('/')).toEqual({ vehicle, draft: 'edited', count: 1 });

  const snapshot = new A2uiSnapshot();
  snapshot.apply(create);
  snapshot.apply(patch('/count'));
  renderer.reset();
  const budget = { reserve: () => () => {} };
  expect(() => renderer.apply(snapshot.messages(), budget)).toThrow();
  const direct = createA2uiRenderer({
    catalogs: [catalog],
    restrictDataKeys: true,
    onMessage() {},
  });
  t.after(() => direct.close());
  expect(() => direct.apply(snapshot.messages())).toThrow();
  renderer.reset();
  renderer.apply(snapshot.messages());
  const replay = renderer.processor.model.getSurface(main.surfaceId)!.dataModel;
  expect(replay.get('/')).toEqual({ vehicle, draft: 'init', count: 1 });
  expect(Object.getPrototypeOf(replay.get('/vehicle')!)).toBe(Object.prototype);
});

test('expanded child references count siblings separately and reject oversized batches before commit', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const root = { id: 'root', component: 'Column', children: ['row', 'row'] };
  const row = { id: 'row', component: 'Row', children: ['label', 'label'] };
  const large = { ...row, children: Array(5000).fill('label') };
  expect(() =>
    renderer.apply([
      { version, createSurface: { ...main, components: [root, large, text] } },
    ]),
  ).toThrow();
  renderer.apply([
    { version, createSurface: { ...main, components: [root, row, text] } },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  expect(validateExpansion(surface)).toBe(7);
  for (const update of [large, { ...row, children: ['root'] }]) {
    expect(() =>
      renderer.apply([
        {
          version,
          updateComponents: { surfaceId: 'main', components: [update] },
        },
      ]),
    ).toThrow();
    expect(validateExpansion(surface)).toBe(7);
  }
});

test('nested templates count relative paths against the candidate model at the surface boundary', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const components = [
    {
      id: 'root',
      component: 'Column',
      children: { path: '/rows', componentId: 'row' },
    },
    {
      id: 'row',
      component: 'Row',
      children: { path: 'items', componentId: 'label' },
    },
    text,
  ];
  renderer.apply([
    {
      version,
      createSurface: {
        ...main,
        components,
        dataModel: { rows: [{ items: [] }] },
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const patch = (count: number) =>
    renderer.apply([
      {
        version,
        updateDataModel: {
          surfaceId: 'main',
          path: '/rows/0/items',
          value: Array(count).fill('x'),
        },
      },
    ]);
  patch(9998);
  expect(validateExpansion(surface)).toBe(10000);
  expect(() => patch(9999)).toThrow();
  expect(() =>
    surface.dataModel.set('/rows/0/items', Array(9999).fill('x')),
  ).toThrow();
  expect(surface.dataModel.get<unknown[]>('/rows/0/items')).toHaveLength(9998);
  const entries = Object.fromEntries(
    Array.from({ length: 9998 }, (_, i) => ['row/' + i, i]),
  );
  surface.dataModel.set('/rows/0/items', entries);
  expect(validateExpansion(surface)).toBe(10000);
  expect(() => surface.dataModel.set('/rows/0/items/extra', 0)).toThrow();
  expect(surface.dataModel.get('/rows/0/items/extra')).toBeUndefined();
});

test('Web Core accepts the shared SDK references and checks', async (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const { expectedReferences } = await Bun.file(
    new URL('../../../spec/fixtures/a2ui-v1/basic.json', import.meta.url),
  ).json();
  renderer.apply([
    { version, createSurface: main },
    {
      version,
      updateComponents: { surfaceId: 'main', components: expectedReferences },
    },
  ]);
  expect(
    renderer.processor.model.getSurface('main')!.componentsModel.get('root')
      ?.type,
  ).toBe('Column');
});

test('length checks track multiple ChoicePicker selections and still accept strings', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const value = { '@path': '/picks' };
  const components = [
    { id: 'root', component: 'Column', children: ['picker', 'send'] },
    {
      id: 'picker',
      component: 'ChoicePicker',
      variant: 'multipleSelection',
      value,
      options: ['A', 'B'].map((v) => ({ label: v, value: v })),
    },
    {
      id: 'send',
      component: 'Button',
      child: 'label',
      action: { event: { name: 'send' } },
      '@checks': [
        { condition: { '@call': 'length', args: { value, min: 1, max: 1 } } },
      ],
    },
    text,
  ];
  renderer.apply([
    {
      version,
      createSurface: { ...main, components, dataModel: { picks: [] } },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const binder = new GenericBinder<{ isValid: boolean }>(
    new ComponentContext(surface, 'send'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  binder.subscribe(() => {});
  for (const picks of [[], ['A'], ['A', 'B'], 'A', 'AB']) {
    surface.dataModel.set('/picks', picks);
    expect(binder.snapshot.isValid).toBe(picks.length === 1);
  }
});

test('custom components stay in their surface catalog while declared data remains opaque', (t) => {
  const components = [
    createComponentImplementation(
      {
        name: 'Badge',
        schema: z.object({
          entries: z.array(z.object({ label: DynamicStringSchema })),
        }),
      },
      () => null,
    ),
    createComponentImplementation(
      {
        name: 'InlineCommon',
        schema: z.object({
          id: z.string().optional(),
          catalogId: z.string().optional(),
        }),
      },
      () => null,
    ),
    createComponentImplementation(
      {
        name: 'Display',
        schema: z.object({
          catalogId: z.string(),
          meta: z.unknown(),
          title: DynamicStringSchema.optional(),
        }),
      },
      () => null,
    ),
  ];
  const custom = (id: string) =>
    new Catalog(id, '1.0', components, [...catalog.functions.values()]);
  const a = custom('https://example.org/a');
  const b = custom('https://example.org/b');
  const renderer = createA2uiRenderer({ catalogs: [a, b], onMessage() {} });
  t.after(() => renderer.close());
  const call = {
    '@call': 'formatString',
    catalogId: b.id,
    args: { value: 'literal' },
  };
  const badge = {
    id: 'root',
    component: 'Badge',
    entries: [{ label: 'hello' }],
  };
  const invalid = [
    { ...badge, catalogId: b.id },
    { id: 'root', component: 'InlineCommon', catalogId: b.id },
    { ...badge, entries: [{ label: call }] },
    {
      ...badge,
      entries: [{ label: { ...call, catalogId: a.id, args: { value: call } } }],
    },
  ];
  const create = (node: Record<string, unknown> & { id: string }) =>
    renderer.apply([
      {
        version,
        createSurface: {
          surfaceId: 'main',
          catalogId: a.id,
          components: [node],
        },
      },
    ]);
  for (const node of invalid) {
    expect(() => create(node)).toThrow(/catalog/);
    expect(renderer.processor.model.getSurface('main')).toBeUndefined();
  }
  const data = {
    catalogId: b.id,
    meta: { '@call': 'marker', catalogId: 'unregistered' },
  };
  create({ id: 'root', component: 'Display', ...data });
  const surface = renderer.processor.model.getSurface('main')!;
  const update = (node: Record<string, unknown> & { id: string }) =>
    renderer.apply([
      { version, updateComponents: { surfaceId: 'main', components: [node] } },
    ]);
  const binder = new GenericBinder<{ meta: unknown }>(
    new ComponentContext(surface, 'root'),
    a.components.get('Display')!.schema,
  );
  t.after(() => binder.dispose());
  binder.subscribe(() => {});
  expect(binder.snapshot.meta).toEqual(data.meta);
  update({ id: 'root', component: 'Display', ...data, meta: [data.meta] });
  expect(binder.snapshot.meta).toEqual([data.meta]);
  update({ id: 'root', component: 'Display', ...data });
  for (const title of [
    call,
    { '@call': 'formatString', args: { value: false } },
  ]) {
    expect(() =>
      update({ id: 'root', component: 'Display', ...data, title }),
    ).toThrow();
  }
  for (const node of invalid) {
    expect(() => update(node)).toThrow(/catalog/);
    expect(surface.componentsModel.get('root')!.catalog).toBe(a);
    expect(surface.componentsModel.get('root')!.properties).toEqual(data);
  }
  update({ ...badge, entries: [{ label: { ...call, catalogId: a.id } }] });
  expect(surface.componentsModel.get('root')!.type).toBe('Badge');
});

test('mounted batches can reverse child references in either wire order without a transient cycle', (t) => {
  const root = {
    id: 'root',
    component: 'Column',
    children: ['a', 'b', 'label'],
  };
  const card = (id: string, child: string) => ({
    id,
    component: 'Card',
    child,
  });
  const initial = [card('a', 'label'), card('b', 'a')];
  const a = card('a', 'b'),
    b = card('b', 'label');
  for (const updates of [
    [a, b],
    [b, a],
  ]) {
    const renderer = setup();
    t.after(() => renderer.close());
    renderer.apply([
      {
        version,
        createSurface: { ...main, components: [root, ...initial, text] },
      },
    ]);
    const surface = renderer.processor.model.getSurface('main')!;
    const resolver = new NodeResolver(surface);
    t.after(() => resolver.dispose());
    const update = (components: typeof updates) =>
      renderer.apply([
        { version, updateComponents: { surfaceId: 'main', components } },
      ]);
    const input = structuredClone(updates);
    const seen: number[] = [];
    for (const id of ['a', 'b']) {
      const sub = surface.componentsModel.get(id)!.onUpdated.subscribe(() => {
        seen.push(validateExpansion(surface));
      });
      t.after(() => sub.unsubscribe());
    }
    update(updates);
    expect(updates).toEqual(input);
    expect(surface.componentsModel.get('a')!.properties.child).toBe('b');
    expect(surface.componentsModel.get('b')!.properties.child).toBe('label');
    expect(seen).toEqual([6, 7]);
    expect(resolver.activeNodeCount).toBe(7);
    expect(() => update([card('b', 'a')])).toThrow();
    expect(seen).toEqual([6, 7]);
  }
});

test('a component envelope id is not a child, but direct and nested child ids are checked', (t) => {
  const badge = createComponentImplementation(
    {
      name: 'Badge',
      schema: ComponentCommonSchema.partial().extend({
        label: z.string(),
        child: ComponentIdSchema.optional(),
        entries: z.array(z.object({ id: ComponentIdSchema })).optional(),
      }),
    },
    () => null,
  );
  const custom = new Catalog('urn:badge', '1.0', [badge], []);
  const root = { id: 'root', component: 'Badge', label: 'Hello' };
  for (const inline of [true, false]) {
    const renderer = createA2uiRenderer({ catalogs: [custom], onMessage() {} });
    t.after(() => renderer.close());
    renderer.apply([
      {
        version,
        createSurface: {
          ...main,
          catalogId: custom.id,
          ...(inline ? { components: [root] } : {}),
        },
      },
    ]);
    const surface = renderer.processor.model.getSurface('main')!;
    const update = (extra: object) =>
      renderer.apply([
        {
          version,
          updateComponents: {
            surfaceId: 'main',
            components: [{ ...root, ...extra }],
          },
        },
      ]);
    if (!inline) update({});
    expect(validateExpansion(surface)).toBe(1);
    expect(surface.componentsModel.get('root')!.properties.label).toBe('Hello');
    expect(() => update({ child: 'root' })).toThrow();
    expect(() => update({ entries: [{ id: 'root' }] })).toThrow();
    expect(validateExpansion(surface)).toBe(1);
  }
});

test('layout-only row edits require one expansion traversal', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const rows = Array.from({ length: 32 }, (_, index) => ({
    id: 'row' + index,
    component: 'Row',
    children: ['label'],
    justify: 'start',
  }));
  const root = {
    id: 'root',
    component: 'Column',
    children: rows.map((row) => row.id),
  };
  renderer.apply([
    { version, createSurface: { ...main, components: [root, ...rows, text] } },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const model = surface.componentsModel;
  const get = model.get.bind(model);
  let roots = 0;
  model.get = (id) => {
    if (id === surface.rootId) roots++;
    return get(id);
  };
  const updates = rows.map((row) => ({
    ...row,
    children: ['label'],
    justify: 'center',
  }));
  expect(validateExpansion(surface, updates)).toBe(rows.length * 2 + 1);
  expect(roots).toBe(1);
});

test('a mounted resolver never expands an oversized intermediate batch', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const root = {
    id: 'root',
    component: 'Column',
    children: Array(100).fill('row'),
  };
  const row = { id: 'row', component: 'Row', children: ['label'] };
  renderer.apply([
    { version, createSurface: { ...main, components: [root, row, text] } },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const resolver = new NodeResolver(surface);
  t.after(() => resolver.dispose());
  const counts = [resolver.activeNodeCount];
  const observer = surface.componentsModel
    .get('row')!
    .onUpdated.subscribe(() => {
      counts.push(resolver.activeNodeCount);
    });
  t.after(() => observer.unsubscribe());
  const expand = { ...row, children: Array(100).fill('label') };
  const shrink = { ...root, children: ['row'] };
  const apply = (components: (typeof expand)[]) =>
    renderer.apply([
      { version, updateComponents: { surfaceId: 'main', components } },
    ]);
  expect(() => apply([expand, shrink])).toThrow();
  expect(counts).toEqual([201]);
  apply([shrink, expand]);
  expect(resolver.activeNodeCount).toBe(102);
  expect(Math.max(...counts)).toBeLessThanOrEqual(10000);
});

test('explicit action metadata survives without attaching the full model', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (m) => sent.push(m),
  });
  t.after(() => renderer.close());
  renderer.apply([
    { version, createSurface: { ...main, dataModel: { secret: 'private' } } },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const metadata = { extensions: { trace: 'sample' } };
  await surface.dispatchAction({ event: { name: 'run' } }, 'root', metadata);
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ version, action: { metadata } });
  expect(sent[0]).not.toHaveProperty('metadata');
});

test('Basic event context keeps bare path and call keys as data beside real 1.0 expressions', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (m) => sent.push(m),
  });
  t.after(() => renderer.close());
  const file = {
    path: ['folder', 'doc'],
    call: 5,
    title: { '@path': '/draft' },
  };
  const button = (file: unknown) => ({
    id: 'root',
    component: 'Button',
    child: 'label',
    action: {
      event: { name: 'run', context: { file, page: { '@path': '/page' } } },
    },
  });
  const create = (file: unknown) =>
    renderer.apply([
      {
        version,
        createSurface: {
          ...main,
          components: [button(file), text],
          dataModel: { draft: 'old', page: 2 },
        },
      },
    ]);
  for (const bad of [
    { '@path': 123 },
    { ...file, title: { '@path': 123 } },
    { ...file, title: { '@call': 'formatString', args: { value: false } } },
  ])
    expect(() => create(bad)).toThrow();
  create(file);
  const surface = renderer.processor.model.getSurface('main')!;
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'root'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  surface.dataModel.set('/draft', 'new');
  await binder.snapshot.action();
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({
    action: { context: { file: { ...file, title: 'new' }, page: 2 } },
  });
});

const form = createComponentImplementation(
  { name: 'Form', schema: z.object({ action: ActionSchema }) },
  () => null,
);
const customFormCatalog = new Catalog(
  'urn:forms',
  '1.0',
  [...catalog.components.values(), form],
  [...catalog.functions.values()],
);

test('action context names are literal and only their values are expressions', async (t) => {
  for (const target of [catalog, customFormCatalog]) {
    const sent: unknown[] = [];
    const renderer = createA2uiRenderer({
      catalogs: [target],
      onMessage: (m) => sent.push(m),
    });
    t.after(() => renderer.close());
    const context = (value: unknown) => ({
      '@call': 'formatString',
      amount: { '@call': 'formatNumber', args: { value: 42 } },
      '@path': 'literal',
      catalogId: 'private',
      '@custom': { value },
    });
    const create = (value: unknown) => {
      const action = { event: { name: 'save', context: context(value) } };
      const components =
        target === catalog
          ? [{ id: 'root', component: 'Button', child: 'label', action }, text]
          : [{ id: 'root', component: 'Form', action }];
      renderer.apply([
        {
          version,
          createSurface: {
            ...main,
            catalogId: target.id,
            components,
            dataModel: { draft: 'updated' },
          },
        },
      ]);
    };
    for (const bad of [
      { '@path': 42 },
      { '@call': 42 },
      { '@call': 'formatString', args: { value: false } },
      { '@call': 'formatNumber', args: { value: { '@path': 42 } } },
    ])
      expect(() => create(bad)).toThrow();
    const path = { '@path': '/draft' };
    create(path);
    const surface = renderer.processor.model.getSurface('main')!;
    const model = surface.componentsModel.get('root')!;
    const declared = { ...model.properties.action.event.context };
    expect(declared[0]['@call']).toBe('omochiActionVersion');
    expect(declared[0].args.reads).toEqual(['/draft']);
    delete declared[0];
    expect(JSON.stringify(declared)).toBe(JSON.stringify(context(path)));
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, 'root'),
      target === catalog ? ButtonApi.schema : form.schema,
    );
    t.after(() => binder.dispose());
    await binder.snapshot.action();
    expect(sent).toHaveLength(1);
    const actual = (sent[0] as { action: { context: unknown } }).action.context;
    expect(JSON.stringify(actual)).toBe(
      JSON.stringify({ ...context('updated'), amount: '42' }),
    );
  }
});

test('custom actions check formatter arguments at click time without changing the supplied catalog', async (t) => {
  const custom = customFormCatalog;
  const invoke = custom.invoker;
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [custom],
    onMessage: (message) => sent.push(message),
  });
  t.after(() => renderer.close());
  const input = {
    '@call': 'formatNumber',
    args: { value: { '@path': '/draft' } },
  };
  renderer.apply([
    {
      version,
      createSurface: {
        surfaceId: 'main',
        catalogId: custom.id,
        components: [
          {
            id: 'root',
            component: 'Form',
            action: { event: { name: 'save', context: { input } } },
          },
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const errors: string[] = [];
  surface.onError.subscribe((error) => {
    errors.push(error.message);
  });
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'root'),
    form.schema,
  );
  t.after(() => binder.dispose());
  await binder.snapshot.action();
  expect(sent).toEqual([]);
  expect(errors).toHaveLength(1);
  expect(errors[0]).toContain('formatNumber');
  surface.dataModel.set('/draft', 42);
  await binder.snapshot.action();
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ action: { context: { input: '42' } } });
  expect(custom.invoker).toBe(invoke);
});

test('only an omitted @index offset defaults to zero in the clicked row', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (message) => sent.push(message),
  });
  t.after(() => renderer.close());
  const button = (id: string, args?: object) => ({
    id,
    component: 'Button',
    child: 'label',
    action: {
      event: {
        name: id,
        context: { input: { '@call': '@index', ...(args ? { args } : {}) } },
      },
    },
  });
  renderer.apply([
    {
      version,
      createSurface: {
        ...main,
        dataModel: { rows: [{ offset: 7 }, {}] },
        components: [
          {
            id: 'root',
            component: 'List',
            children: { path: '/rows', componentId: 'row' },
          },
          {
            id: 'row',
            component: 'Row',
            children: ['bare', 'absolute', 'relative', 'nested'],
          },
          button('bare'),
          button('absolute', { offset: { '@path': '/offset' } }),
          button('relative', { offset: { '@path': 'offset' } }),
          button('nested', {
            offset: {
              '@call': '@index',
              args: { offset: { '@path': 'offset' } },
            },
          }),
          text,
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const errors: string[] = [];
  surface.onError.subscribe((error) => {
    errors.push(error.message);
  });
  const bind = (id: string) => {
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, id, '/rows/1', undefined, 1),
      ButtonApi.schema,
    );
    t.after(() => binder.dispose());
    return binder.snapshot.action;
  };
  const absolute = bind('absolute'),
    relative = bind('relative');
  await bind('bare')();
  await absolute();
  await relative();
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ action: { context: { input: 1 } } });
  expect(errors).toHaveLength(2);
  const invalid = [
    { '@path': '/n' },
    false,
    null,
    '',
    '  ',
    'Infinity',
    '2x',
    '0x10',
    '0b10',
    '0o10',
  ];
  for (const offset of invalid) {
    surface.dataModel.set('/rows/1/offset', offset);
    await relative();
    expect(sent).toHaveLength(1);
    expect(errors.at(-1)).toContain('@index');
  }
  surface.dataModel.set('/rows/1/offset', false);
  await bind('nested')();
  expect(sent).toHaveLength(1);
  expect(errors).toHaveLength(3 + invalid.length);
  expect(errors.at(-1)).toContain('@index');
  surface.dataModel.set('/offset', 10);
  surface.dataModel.set('/rows/1/offset', 20);
  await absolute();
  await relative();
  expect(sent).toHaveLength(3);
  expect(sent[1]).toMatchObject({ action: { context: { input: 11 } } });
  expect(sent[2]).toMatchObject({ action: { context: { input: 21 } } });
  for (const offset of ['2', '2.5', ' -.5 ', '+4.2e-1']) {
    surface.dataModel.set('/rows/1/offset', offset);
    await relative();
    expect(sent.at(-1)).toMatchObject({
      action: { context: { input: Number(offset) + 1 } },
    });
    expect(surface.dataModel.get('/rows/1/offset')).toBe(offset);
  }
});

test('a string-returning userMessage leaves typed row inputs unchanged', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (message) => sent.push(message),
  });
  t.after(() => renderer.close());
  const calls = {
    number: { '@call': '@index', args: { offset: { '@path': 'offset' } } },
    boolean: { '@call': 'not', args: { value: false } },
  };
  renderer.apply([
    {
      version,
      createSurface: {
        ...main,
        dataModel: { rows: [{ offset: 7 }, { offset: 5 }] },
        components: [
          {
            id: 'root',
            component: 'List',
            children: { path: '/rows', componentId: 'row' },
          },
          { id: 'row', component: 'Row', children: Object.keys(calls) },
          ...Object.entries(calls).map(([id, input]) => ({
            id,
            component: 'Button',
            child: 'label',
            action: {
              event: {
                name: id,
                userMessage: { '@call': 'formatString', args: { value: id } },
                context: { input },
              },
            },
          })),
          text,
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  for (const [id, value] of [
    ['number', 6],
    ['boolean', true],
  ] as const) {
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, id, '/rows/1', undefined, 1),
      ButtonApi.schema,
    );
    t.after(() => binder.dispose());
    await binder.snapshot.action();
    expect(sent.at(-1)).toMatchObject({
      action: {
        name: id,
        userMessage: id,
        context: { input: value },
      },
    });
  }
});

test('userMessage stringifies a binding at click time without changing typed action inputs', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (message) => sent.push(message),
  });
  t.after(() => renderer.close());
  const input = { '@path': '/count' };
  renderer.apply([
    {
      version,
      createSurface: {
        ...main,
        components: [
          {
            id: 'root',
            component: 'Button',
            child: 'label',
            action: {
              event: { name: 'send', userMessage: input, context: { input } },
            },
          },
          text,
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'root'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  const click = binder.snapshot.action;
  for (const [i, value] of [42, true, false, 'hello'].entries()) {
    surface.dataModel.set('/count', value);
    await click();
    expect(sent).toHaveLength(i + 1);
    expect(sent[i]).toMatchObject({
      action: { userMessage: String(value), context: { input: value } },
    });
  }
});

test('the built-in object merger diagnoses a missing operand before dispatch', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (message) => sent.push(message),
  });
  t.after(() => renderer.close());
  const input = {
    '@call': 'omochiMergeObjects',
    args: { objects: [{ '@path': '/value' }] },
  };
  renderer.apply([
    {
      version,
      createSurface: {
        ...main,
        components: [
          {
            id: 'root',
            component: 'Button',
            child: 'label',
            action: { event: { name: 'send', context: { input } } },
          },
          text,
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const failures: string[] = [];
  surface.onError.subscribe((error) => {
    failures.push(error.message);
  });
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'root'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  await binder.snapshot.action();
  expect(sent).toEqual([]);
  expect(failures).toHaveLength(1);
  expect(failures[0]).toContain('mergeObjects expects JSON objects');
  surface.dataModel.set('/value', { count: 3 });
  await binder.snapshot.action();
  expect(sent[0]).toMatchObject({
    action: { context: { input: { count: 3 } } },
  });
});

test('functions cannot turn missing action references in a clicked row into empty values', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (m) => sent.push(m),
  });
  t.after(() => renderer.close());
  const format = (path: string, currency: boolean) => ({
    '@call': currency ? 'formatCurrency' : 'formatNumber',
    args: {
      value: { '@path': path },
      ...(currency ? { currency: 'USD' } : {}),
    },
  });
  const button = (id: string, path: string, currency: boolean) => ({
    id,
    component: 'Button',
    child: 'label',
    action: {
      event: {
        name: id,
        context: {
          input: {
            '@call': 'omochiMergeObjects',
            args: { objects: [{ price: format(path, currency) }] },
          },
        },
      },
    },
  });
  renderer.apply([
    {
      version,
      createSurface: {
        ...main,
        dataModel: { amount: 200, rows: [{ amount: 200 }, { amount: 400 }] },
        components: [
          { id: 'root', component: 'Column', children: ['currency', 'list'] },
          button('currency', '/amount', true),
          {
            id: 'list',
            component: 'List',
            children: { path: '/rows', componentId: 'number' },
          },
          button('number', 'amount', false),
          text,
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const failures: string[] = [];
  surface.onError.subscribe((e) => {
    failures.push(e.message);
  });
  const bind = (id: string, base = '/') => {
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, id, base),
      ButtonApi.schema,
    );
    t.after(() => binder.dispose());
    return binder.snapshot.action;
  };
  const currency = bind('currency'),
    first = bind('number', '/rows/0'),
    second = bind('number', '/rows/1');
  for (const amount of [200, null, 300]) {
    for (const path of ['/amount', '/rows/0/amount']) {
      renderer.apply([
        {
          version,
          updateDataModel: { surfaceId: 'main', path, value: amount },
        },
      ]);
    }
    await currency();
    await first();
    await second();
  }
  expect(
    sent.map(
      (m) =>
        (m as { action: { context: { input: { price: string } } } }).action
          .context.input.price,
    ),
  ).toEqual(['$200.00', '200', '400', '400', '$300.00', '300', '400']);
  expect(failures).toHaveLength(2);
  expect(failures[0]).toContain(
    "Validation failed for function 'formatCurrency'",
  );
  expect(failures[1]).toContain(
    "Validation failed for function 'formatNumber'",
  );
});

test('1.0 expression depth follows the invoked action even with identical event names', async (t) => {
  const component = createComponentImplementation(
    {
      name: 'Form',
      schema: z.object({ action: ActionSchema, onSave: ActionSchema }),
    },
    () => null,
  );
  const custom = new Catalog(
    'urn:forms',
    '1.0',
    [component],
    [...catalog.functions.values()],
  );
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [custom],
    onMessage: (m) => sent.push(m),
  });
  t.after(() => renderer.close());
  const event = (input: unknown) => ({
    event: { name: 'submit', context: { input } },
  });
  const merge = (levels: number) => {
    let value: unknown = { '@path': '/draft' };
    for (let i = 0; i < levels; i++) value = { field: value };
    return { '@call': 'omochiMergeObjects', args: { objects: [value] } };
  };
  const form = (action: unknown, onSave: unknown) => ({
    id: 'root',
    component: 'Form',
    action: event(action),
    onSave: event(onSave),
  });
  renderer.apply([
    {
      version,
      createSurface: {
        ...main,
        catalogId: custom.id,
        dataModel: { draft: 'hello' },
        components: [form(merge(98), merge(99))],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const errors: string[] = [];
  surface.onError.subscribe((e) => {
    errors.push(String(e.message));
  });
  const binder = new GenericBinder<{
    action: () => Promise<void>;
    onSave: () => Promise<void>;
  }>(new ComponentContext(surface, 'root'), component.schema);
  t.after(() => binder.dispose());
  binder.subscribe(() => {});
  await binder.snapshot.onSave();
  expect(sent).toHaveLength(0);
  await binder.snapshot.action();
  expect(sent).toHaveLength(1);
  renderer.apply([
    {
      version,
      updateComponents: {
        surfaceId: 'main',
        components: [form(merge(99), 'OK')],
      },
    },
  ]);
  await binder.snapshot.action();
  await binder.snapshot.onSave();
  expect(sent).toHaveLength(2);
  expect(sent[1]).toMatchObject({
    action: { name: 'submit', context: { input: 'OK' } },
  });
  expect(errors).toHaveLength(2);
  for (const message of errors)
    expect(message).toContain('maximum expression depth');
});

test('formatting actions match the native renderer for resolved values', async (t) => {
  const { formatActions } = JSON.parse(
    readFileSync(
      new URL(
        '../../../spec/fixtures/native-renderer-1.0.json',
        import.meta.url,
      ),
      'utf8',
    ),
  );
  for (const { event, examples } of formatActions) {
    const sent: unknown[] = [];
    const renderer = createA2uiRenderer({
      catalogs: [catalog],
      onMessage: (message) => sent.push(message),
    });
    t.after(() => renderer.close());
    renderer.apply([
      {
        version,
        createSurface: {
          ...main,
          components: [
            {
              id: 'root',
              component: 'Button',
              child: 'label',
              action: { event },
            },
            text,
          ],
        },
      },
    ]);
    const surface = renderer.processor.model.getSurface('main')!;
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, 'root'),
      ButtonApi.schema,
    );
    t.after(() => binder.dispose());
    for (const { value, context, blocked, userMessage } of examples) {
      renderer.apply([
        {
          version,
          updateDataModel: { surfaceId: 'main', path: '/', value: { value } },
        },
      ]);
      await binder.snapshot.action();
      if (blocked) {
        expect(sent).toHaveLength(0);
        continue;
      }
      expect(sent).toHaveLength(1);
      const action = (sent.pop() as { action: unknown }).action;
      expect(action).toMatchObject({ name: event.name, context });
      if (userMessage === undefined)
        expect(action).not.toHaveProperty('userMessage');
      else expect(action).toHaveProperty('userMessage', userMessage);
    }
  }
});

const cases = JSON.parse(
  readFileSync(
    new URL('../../../spec/fixtures/a2ui-v1/draft-state.json', import.meta.url),
    'utf8',
  ),
);
for (const example of cases) {
  test('draft state: ' + example.name, async (t) => {
    const sent: unknown[] = [];
    const renderer = createA2uiRenderer({
      catalogs: [catalog],
      onMessage: (message) => sent.push(message),
    });
    const replay = setup();
    t.after(() => {
      renderer.close();
      replay.close();
    });
    const components = [
      {
        id: 'root',
        component: 'Button',
        child: 'label',
        action: {
          event: {
            name: 'save',
            context: { input: { '@path': example.inputPath ?? '/' } },
          },
        },
      },
      text,
    ];
    const create = {
      version,
      createSurface: { ...main, components, dataModel: example.initial },
    } as const;
    function apply(message: Parameters<typeof renderer.apply>[0][number]) {
      renderer.apply([message]);
      replay.apply([message]);
    }
    apply(create);
    const serverModel = replay.processor.model.getSurface('main')!.dataModel;
    const surface = renderer.processor.model.getSurface('main')!;
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, 'root'),
      ButtonApi.schema,
    );
    t.after(() => binder.dispose());
    for (const {
      edit,
      server,
      confirmed,
      display,
      input,
      blocked,
      draftCount,
    } of example.steps) {
      if (edit) surface.dataModel.set(edit.path, edit.value);
      else {
        const update = {
          version,
          updateDataModel: { surfaceId: 'main', ...server },
        } as const;
        apply(update);
      }
      expect(serverModel.get('/')).toEqual(confirmed);
      const drafts = draftsFor(surface.dataModel);
      expect(drafts.confirmed).toEqual(confirmed);
      if (draftCount !== undefined) expect(drafts.size).toBe(draftCount);
      if (JSON.stringify(confirmed) === JSON.stringify(display))
        expect(drafts.size).toBe(0);
      expect(surface.dataModel.get('/')).toEqual(display);
      await binder.snapshot.action();
      if (blocked) {
        expect(sent).toHaveLength(0);
        continue;
      }
      expect(sent.splice(0)).toEqual([
        expect.objectContaining({
          action: expect.objectContaining({
            surfaceId: 'main',
            name: 'save',
            context: { input },
          }),
        }),
      ]);
    }
  });
}

test('an asynchronous Action cannot cross an edit or record change', async (t) => {
  const sent: unknown[] = [];
  const custom = new Catalog(
    'urn:wait',
    '1.0',
    [catalog.components.get('Button')!, catalog.components.get('Text')!],
    [
      createFunctionImplementation(
        { name: 'wait', schema: z.object({}), returnType: 'any' },
        () => Promise.resolve('ok'),
      ),
    ],
  );
  const renderer = createA2uiRenderer({
    catalogs: [custom],
    onMessage: (m) => sent.push(m),
  });
  t.after(() => renderer.close());
  const context = {
    _omochiVersion: 'literal',
    0: { '@path': '/id' },
    1: { '@call': 'wait', args: {} },
    input: { '@path': '/id' },
  };
  renderer.apply([
    {
      version,
      createSurface: {
        surfaceId: 'main',
        catalogId: custom.id,
        dataModel: { id: 'A' },
        components: [
          {
            id: 'root',
            component: 'Button',
            child: 'label',
            action: { event: { name: 'save', context } },
          },
          text,
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'root'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  const pending = binder.snapshot.action();
  renderer.apply([
    {
      version,
      updateDataModel: { surfaceId: 'main', path: '/id', value: 'B' },
    },
  ]);
  await pending;
  expect(sent).toHaveLength(0);
  await binder.snapshot.action();
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({
    action: {
      context: { _omochiVersion: 'literal', 0: 'B', 1: 'ok', input: 'B' },
    },
  });
  const stale = binder.snapshot.action;
  for (const replacement of [
    {
      id: 'root',
      component: 'Button',
      child: 'label',
      action: { event: { name: 'save', context: { input: 'changed' } } },
    },
    {
      id: 'root',
      component: 'Button',
      child: 'label',
      action: { event: { name: 'review', context } },
    },
    { id: 'root', component: 'Text', text: 'Done' },
  ]) {
    renderer.apply([
      {
        version,
        updateComponents: { surfaceId: 'main', components: [replacement] },
      },
    ]);
    await stale();
    expect(sent).toHaveLength(1);
  }
});

test('deleting local ancestors restores null and sizes the recomposed root before publication', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const initial = { items: [null] };
  renderer.apply([{ version, createSurface: { ...main, dataModel: initial } }]);
  const model = renderer.processor.model.getSurface('main')!.dataModel;
  const path = '/items/0/detail/name';
  model.set(path, 'draft');
  model.set('/items/0/detail', null);
  expect(model.get('/')).toEqual(initial);
  model.set(path, 'draft');
  const update = {
    version,
    updateDataModel: { surfaceId: 'main', path, value: null },
  } as const;
  const bytes = JSON.stringify({
    version,
    updateDataModel: { surfaceId: 'main', path: '/', value: initial },
  }).length;
  expect(() =>
    renderer.apply([update], {
      reserve(count) {
        expect(count).toBe(bytes);
        throw new Error('full');
      },
    }),
  ).toThrow('full');
  expect(model.get(path)).toBe('draft');
  renderer.apply([update], {
    reserve(count) {
      expect(count).toBe(bytes);
      return () => {};
    },
  });
  expect(model.get('/')).toEqual(initial);
});

test('local array growth exposes every gap to template editors', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  renderer.apply([
    { version, createSurface: { ...main, dataModel: { rows: [{}] } } },
  ]);
  const model = renderer.processor.model.getSurface('main')!.dataModel;
  model.set('/rows/3/sku', 'Tea');
  expect(Object.keys(model.get('/rows')!)).toEqual(['0', '1', '2', '3']);
  expect(model.get('/rows/1')).toBeNull();
  model.set('/rows/1/detail/name', 'Edited');
  expect(model.get('/rows')).toEqual([
    {},
    { detail: { name: 'Edited' } },
    null,
    { sku: 'Tea' },
  ]);
  expect(draftsFor(model).confirmed).toEqual({ rows: [{}] });
});

const ownership = JSON.parse(
  readFileSync(
    new URL(
      '../../../spec/fixtures/a2ui-v1/draft-ownership.json',
      import.meta.url,
    ),
    'utf8',
  ),
);

for (const example of ownership.cases) {
  test('nested editor ownership: ' + example.name, async (t) => {
    const sent: unknown[] = [];
    const renderer = createA2uiRenderer({
      catalogs: [catalog],
      onMessage: (m) => sent.push(m),
    });
    t.after(() => renderer.close());
    const { surface: initial, edit, click } = ownership;
    renderer.apply([{ version, createSurface: { ...main, ...initial } }]);
    const surface = renderer.processor.model.getSurface('main')!;
    const model = surface.dataModel;
    const orderAt = (index: number) =>
      '/orders/' + Math.floor(index / initial.dataModel.options.length);
    const optionAt = (index: number) =>
      '/options/' + (index % initial.dataModel.options.length);
    const outer = new ComponentContext(surface, 'inner', orderAt(edit.index));
    const field = new ComponentContext(
      surface,
      edit.id,
      optionAt(edit.index),
      outer.dataContext,
    );
    const owners = [
      { template: 'root', binding: '/orders', row: outer.dataContext.path },
      { template: 'inner', binding: '/options', row: field.dataContext.path },
    ];
    const drafts = draftsFor(model);
    t.after(drafts.bindEditor(field.dataContext, owners));
    const clock = drafts.field('/selection', owners);
    t.after(clock.mount());
    field.dataContext.set(
      field.componentModel.properties.value['@path'],
      edit.value,
    );
    expect(model.get('/selection')).toBe(edit.value);
    expect(drafts.confirmed).toEqual(initial.dataModel);
    const button = (order: string) => {
      const parent = new ComponentContext(surface, 'inner', order);
      const binder = new GenericBinder<{ action: () => Promise<void> }>(
        new ComponentContext(
          surface,
          click.id,
          optionAt(click.index),
          parent.dataContext,
        ),
        ButtonApi.schema,
      );
      t.after(() => binder.dispose());
      return binder.snapshot.action;
    };
    await button('/orders/1')();
    expect(sent).toHaveLength(0);
    await button('/other/0')();
    expect(sent).toHaveLength(0);
    const stale = button(orderAt(click.index));
    clock.incomplete(true);
    renderer.apply([
      { version, updateDataModel: { surfaceId: 'main', ...example.server } },
    ]);
    expect(model.get('/selection')).toBe(example.display);
    expect(clock.isIncomplete).toBe(example.display === edit.value);
    clock.incomplete(false);
    if (example.display !== edit.value) {
      await stale();
      expect(sent).toHaveLength(0);
    }
    await button(orderAt(click.index))();
    expect(sent).toEqual([
      expect.objectContaining({
        action: expect.objectContaining({ context: example.context }),
      }),
    ]);
  });
}

test('template reassignment and hidden local replacement expire absolute edits', (t) => {
  for (const replace of ['binding', 'rows', 'edit']) {
    const renderer = setup();
    t.after(() => renderer.close());
    renderer.apply([
      { version, createSurface: { ...main, ...ownership.surface } },
    ]);
    const surface = renderer.processor.model.getSurface('main')!;
    const model = surface.dataModel;
    const field = new ComponentContext(surface, 'field', '/orders/0');
    const drafts = draftsFor(model);
    t.after(
      drafts.bindEditor(field.dataContext, [
        { template: 'root', binding: '/orders', row: '/orders/0' },
      ]),
    );
    field.dataContext.set('/selection', 'edited');
    const list = (path: string) => ({
      component: 'List',
      id: 'root',
      children: { path, componentId: 'inner' },
    });
    const update = (component: ReturnType<typeof list> | typeof text) =>
      renderer.apply([
        {
          version,
          updateComponents: { surfaceId: 'main', components: [component] },
        },
      ]);
    if (replace === 'binding') update(list('/options'));
    else {
      update({ ...text, id: 'root' });
      expect(model.get('/selection')).toBe('edited');
      if (replace === 'edit') model.set('/selection', 'new');
      model.set('/orders', [{ id: 'B' }]);
    }
    expect(model.get('/selection')).toBe(
      replace === 'edit' ? 'new' : 'original',
    );
  }
});

test('the server only invalidates the changed record and trims cancelled local tails', (t) => {
  const other = { name: 'a', choices: [null, 'z'] };
  const row = { id: 'A', note: 'edited' };
  const examples = [
    [
      { order: { '0': 1, name: 'saved' } },
      '/order',
      null,
      '/order/0',
      2,
      { order: { '0': 2, name: 'saved' } },
    ],
    [
      { $local: { id: 'A', note: '' } },
      '/$local/note',
      'draft',
      '/$local/id',
      'B',
      { $local: { id: 'B', note: 'draft' } },
    ],
    [
      { $local: { order: { id: 'A', note: '' } } },
      '/$local/order/note',
      'draft',
      '/$local/order/id',
      'B',
      { $local: { order: { id: 'B', note: '' } } },
    ],
    [
      { items: [{ id: ['X'], note: 'before' }] },
      '/items/0/note',
      'draft',
      '/items/0/id',
      ['X'],
      { items: [{ id: ['X'], note: 'draft' }] },
    ],
    [
      { items: [{ name: 'a', choices: [] }, other] },
      '/items/1/name',
      'draft',
      '/items/0/choices/1',
      'z',
      { items: [other, other] },
    ],
    [
      { items: [{ id: 'A' }] },
      '/items',
      [row, { id: 'B' }],
      '/items/1/id',
      null,
      { items: [row] },
    ],
    [
      { items: [null] },
      '/items',
      [null, { id: 'B' }, row],
      '/items/1/id',
      null,
      { items: [null, null, row] },
    ],
  ] as const;
  for (const [initial, edit, draft, path, value, expected] of examples) {
    const renderer = setup();
    t.after(() => renderer.close());
    renderer.apply([
      {
        version,
        createSurface: { ...main, dataModel: structuredClone(initial) },
      },
    ]);
    const model = renderer.processor.model.getSurface('main')!.dataModel;
    model.set(edit, draft);
    renderer.apply([
      { version, updateDataModel: { surfaceId: 'main', path, value } },
    ]);
    expect(model.get('/')).toEqual(expected);
  }
});

for (const [path, original, restore] of [
  ['/choices/0', ['Red'], true],
  ['/choices/0/name', [null], true],
  ['/choices/0/name', [], false],
] as const) {
  test(`project owned drafts and pending fields after ${restore ? 'rollback' : 'confirmation'} of ${path}`, (t) => {
    const renderer = setup();
    t.after(() => renderer.close());
    const dataModel = {
      groups: [{ id: 'A' }],
      choices: [...original],
      selection: 'base',
    };
    renderer.apply([
      {
        version,
        createSurface: {
          ...main,
          dataModel,
          components: [{ ...text, id: 'root' }],
        },
      },
    ]);
    const surface = renderer.processor.model.getSurface('main')!;
    const model = surface.dataModel;
    const drafts = draftsFor(model);
    const editor = (binding: string) => {
      const row = binding + '/0';
      const context = new ComponentContext(surface, 'root', row).dataContext;
      const owners = [{ template: 'root', binding, row }];
      t.after(drafts.bindEditor(context, owners));
      return { context, owners };
    };
    editor('/groups').context.set(path, 'Blue');
    const { context, owners } = editor('/choices');
    context.set('/selection', 'for Blue');
    const clock = drafts.field('/when', owners);
    t.after(clock.mount());
    clock.incomplete(true);
    expect(model.get('/selection')).toBe('for Blue');
    const update = restore
      ? { path: '/groups/0/id', value: 'B' }
      : { path, value: 'Blue' };
    renderer.apply([
      { version, updateDataModel: { surfaceId: 'main', ...update } },
    ]);
    expect(model.get('/choices')).toEqual(
      restore ? original : [{ name: 'Blue' }],
    );
    expect(model.get('/selection')).toBe(restore ? 'base' : 'for Blue');
    expect(clock.isIncomplete).toBe(!restore);
    expect(drafts.size).toBe(restore ? 0 : 1);
  });
}

for (const direct of [false, true]) {
  test(`a different row cannot submit a shared ${direct ? 'custom form' : 'interpolated'} input`, async (t) => {
    const custom = customFormCatalog;
    const sent: unknown[] = [];
    const renderer = createA2uiRenderer({
      catalogs: [custom],
      onMessage: (m) => sent.push(m),
    });
    t.after(() => renderer.close());
    const initial = structuredClone(ownership.surface);
    initial.dataModel.orders.push({ id: 'B' });
    const button = initial.components.find(
      (c: { id: string }) => c.id === 'save',
    );
    if (direct) {
      button.component = 'Form';
      delete button.child;
    }
    button.action.event.context = direct
      ? { id: { '@path': 'id' }, input: { '@path': '/selection' } }
      : {
          input: {
            '@call': 'formatString',
            args: { value: 'Name: ${/selection}' },
          },
        };
    renderer.apply([
      { version, createSurface: { ...main, ...initial, catalogId: custom.id } },
    ]);
    const surface = renderer.processor.model.getSurface('main')!;
    const editor = new ComponentContext(surface, 'field', '/orders/0');
    t.after(
      draftsFor(surface.dataModel).bindEditor(editor.dataContext, [
        { template: 'root', binding: '/orders', row: '/orders/0' },
      ]),
    );
    editor.dataContext.set('/selection', 'for A');
    for (const path of ['/orders/1', '/options/0', '/orders/0']) {
      const binder = new GenericBinder<{ action: () => Promise<void> }>(
        new ComponentContext(surface, 'save', path),
        direct ? form.schema : ButtonApi.schema,
      );
      t.after(() => binder.dispose());
      await binder.snapshot.action();
      expect(sent).toHaveLength(path === '/orders/0' ? 1 : 0);
    }
  });
}

test('reject a template rebind before committing an oversized projection', (t) => {
  const renderer = setup();
  t.after(() => renderer.close());
  const initial = structuredClone(ownership.surface);
  initial.dataModel.selection = 'a'.repeat(16 * 1024 * 1024 - 1024);
  renderer.apply([{ version, createSurface: { ...main, ...initial } }]);
  const surface = renderer.processor.model.getSurface('main')!;
  const editor = new ComponentContext(surface, 'field', '/orders/0');
  const drafts = draftsFor(surface.dataModel);
  t.after(
    drafts.bindEditor(editor.dataContext, [
      { template: 'root', binding: '/orders', row: '/orders/0' },
    ]),
  );
  editor.dataContext.set('/selection', 'small');
  surface.dataModel.set('/other', 'b'.repeat(2048));
  expect(() =>
    renderer.apply([
      {
        version,
        updateComponents: {
          surfaceId: 'main',
          components: [
            {
              component: 'List',
              id: 'root',
              children: { componentId: 'inner', path: '/options' },
            },
          ],
        },
      },
    ]),
  ).toThrow();
  expect(surface.componentsModel.get('root')!.properties.children.path).toBe(
    '/orders',
  );
  expect(surface.dataModel.get('/selection')).toBe('small');
  expect(drafts.size).toBe(2);
});

test('computed interpolation cannot claim a whole-list save', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (m) => sent.push(m),
  });
  t.after(() => renderer.close());
  const initial = structuredClone(ownership.surface);
  initial.dataModel.orders.push({ id: 'B' });
  initial.dataModel.template = '${/orders/0/note}';
  initial.components.find(
    (c: { id: string }) => c.id === 'save',
  ).action.event.context = {
    input: {
      '@call': 'formatString',
      args: { value: { '@path': '/template' } },
    },
  };
  renderer.apply([{ version, createSurface: { ...main, ...initial } }]);
  const surface = renderer.processor.model.getSurface('main')!;
  const editor = new ComponentContext(surface, 'field', '/orders/0');
  t.after(
    draftsFor(surface.dataModel).bindEditor(editor.dataContext, [
      { template: 'root', binding: '/orders', row: '/orders/0' },
    ]),
  );
  editor.dataContext.set('note', 'for A');
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'save', '/orders/1'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  await binder.snapshot.action();
  expect(sent).toHaveLength(0);
  surface.dataModel.set('/template', '${/orders/1/id}');
  await binder.snapshot.action();
  expect(sent).toHaveLength(1);
});

test('local replacements and template changes revoke old row closures', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (m) => sent.push(m),
  });
  t.after(() => renderer.close());
  const initial = structuredClone(ownership.surface);
  initial.components.find(
    (c: { id: string }) => c.id === 'save',
  ).action.event.context = { input: { '@path': 'id' } };
  renderer.apply([{ version, createSurface: { ...main, ...initial } }]);
  const surface = renderer.processor.model.getSurface('main')!;
  const button = (path = '/options/0') => {
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, 'save', path),
      ButtonApi.schema,
    );
    t.after(() => binder.dispose());
    return binder.snapshot.action;
  };
  const first = button();
  surface.dataModel.set('/orders', [{ id: 'C' }]);
  await first();
  surface.dataModel.set('/orders', { zero: { id: 'C' } });
  const beforeMap = button();
  surface.dataModel.set('/orders', { zero: { id: 'D' } });
  await beforeMap();
  const beforeRoot = button();
  surface.dataModel.set('/', {
    ...ownership.surface.dataModel,
    orders: [{ id: 'E' }],
  });
  await beforeRoot();
  for (const [path, value] of [
    ['/orders', { zero: { id: 'A' } }],
    ['/orders', { zero: { id: 'B' } }],
    ['/orders/zero', { id: 'C' }],
  ] as const) {
    const old = button('/orders/zero');
    renderer.apply([
      { version, updateDataModel: { surfaceId: 'main', path, value } },
    ]);
    await old();
    expect(sent).toHaveLength(0);
    await button('/orders/zero')();
    expect(sent).toHaveLength(1);
    sent.length = 0;
  }
  expect(sent).toHaveLength(0);
  const second = button();
  renderer.apply([
    {
      version,
      updateComponents: {
        surfaceId: 'main',
        components: [
          {
            component: 'List',
            id: 'root',
            children: { componentId: 'inner', path: '/other' },
          },
        ],
      },
    },
  ]);
  await second();
  expect(sent).toHaveLength(0);
});

test('a root map row replacement retires its previous action', async (t) => {
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (m) => sent.push(m),
  });
  t.after(() => renderer.close());
  const initial = structuredClone(ownership.surface);
  initial.components[0].children = { componentId: 'save', path: '/' };
  initial.components.find(
    (c: { id: string }) => c.id === 'save',
  ).action.event.context = { input: { '@path': 'id' } };
  renderer.apply([
    {
      version,
      createSurface: { ...main, ...initial, dataModel: { zero: { id: 'A' } } },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const button = () => {
    const binder = new GenericBinder<{ action: () => Promise<void> }>(
      new ComponentContext(surface, 'save', '/zero'),
      ButtonApi.schema,
    );
    t.after(() => binder.dispose());
    return binder.snapshot.action;
  };
  const old = button();
  renderer.apply([
    {
      version,
      updateDataModel: { surfaceId: 'main', path: '/zero', value: { id: 'B' } },
    },
  ]);
  await old();
  expect(sent).toHaveLength(0);
  await button()();
  expect(sent).toHaveLength(1);
});
