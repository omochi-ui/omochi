import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { Catalog, ComponentContext, GenericBinder } from '@a2ui/web_core';
import { DynamicStringSchema } from '@a2ui/web_core/v1_0';
import { createComponentImplementation } from '@a2ui/react';
import { z } from 'zod';
import { ButtonApi } from '@a2ui/web_core/catalogs/basic/v1';
import { createA2uiRenderer } from '../src/a2ui.js';
import { validateExpansion } from '../src/expansion.js';
import { createV1Catalog } from '../src/resources.js';

const catalog = createV1Catalog('native');
const main = { surfaceId: 'main', catalogId: catalog.id };
const version = '1.0';
const text = { component: 'Text', id: 'label', text: 'ok' };

function setup() {
  return createA2uiRenderer({ catalogs: [catalog], onMessage() {} });
}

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
        schema: z.object({ catalogId: z.string(), meta: z.unknown() }),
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
  const data = { catalogId: b.id, meta: call };
  create({ id: 'root', component: 'Display', ...data });
  const surface = renderer.processor.model.getSurface('main')!;
  const update = (node: Record<string, unknown> & { id: string }) =>
    renderer.apply([
      { version, updateComponents: { surfaceId: 'main', components: [node] } },
    ]);
  for (const node of invalid) {
    expect(() => update(node)).toThrow(/catalog/);
    expect(surface.componentsModel.get('root')!.catalog).toBe(a);
    expect(surface.componentsModel.get('root')!.properties).toEqual(data);
  }
  update({ ...badge, entries: [{ label: { ...call, catalogId: a.id } }] });
  expect(surface.componentsModel.get('root')!.type).toBe('Badge');
});
