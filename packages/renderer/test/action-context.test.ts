import assert from 'node:assert/strict';
import {
  MessageProcessor,
  GenericBinder,
  ComponentContext,
  ButtonApi,
  Catalog,
  type A2uiClientAction,
  type A2uiMessage,
} from '@a2ui/web_core/v0_9';
import { test } from '@omochi-ui/core/testing';
import { App, schema } from '@omochi-ui/sdk';
import { createA2uiRenderer } from '../src/a2ui.js';
import { resourceCatalog } from '../src/resources.js';
import {
  prepareRendererMessage,
  prepareSurfaceMessage,
} from '../src/messages.js';
import { mergeObjectsFunction, nullInputFunction } from '../src/expressions.js';

test('button action helpers use the surface catalog when the component names a different catalog', async (t) => {
  const legacy = new Catalog(
    'https://example.org/legacy',
    'v0.9',
    [...resourceCatalog.components.values()],
    [...resourceCatalog.functions.values()].filter(
      (fn) => fn.name !== 'omochiObjectFromEntries',
    ),
  );
  const app = new App({});
  const handled: unknown[] = [];
  app.action(
    'save',
    schema.object({
      ['__proto__']: schema.string(),
      rows: schema.array(schema.object({ ['__proto__']: schema.string() })),
      ordinary: schema.string(),
    }),
    (input) => {
      handled.push(input);
    },
  );
  for (const id of [
    'legacy-static',
    'modern-static',
    'legacy-bound',
    'modern-bound',
  ])
    app.surface(id, () => {});
  const runtime = app.build();
  t.after(() => runtime.shutdown());
  const messages: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [legacy, resourceCatalog],
    onMessage(message) {
      messages.push(message);
    },
  });
  t.after(() => renderer.close());
  for (const [surfaceId, surfaceCatalog, buttonCatalog, value] of [
    ['legacy-static', legacy, resourceCatalog, 'saved'],
    ['modern-static', resourceCatalog, legacy, 'saved'],
    ['legacy-bound', legacy, resourceCatalog, { path: '/name' }],
    ['modern-bound', resourceCatalog, legacy, { path: '/name' }],
  ] as const) {
    renderer.apply([
      {
        version: 'v0.9',
        createSurface: { surfaceId, catalogId: surfaceCatalog.id },
      },
      {
        version: 'v0.9',
        updateDataModel: { surfaceId, path: '/name', value: 'initial' },
      },
      {
        version: 'v0.9',
        updateComponents: {
          surfaceId,
          components: [
            {
              id: 'button',
              component: 'Button',
              catalogId: buttonCatalog.id,
              child: 'label',
              action: {
                event: {
                  name: 'save',
                  context: {
                    input: {
                      ['__proto__']: value,
                      rows: [{ ['__proto__']: value }],
                      ordinary: 'control',
                    },
                  },
                },
              },
            },
            { id: 'label', component: 'Text', text: 'Save' },
          ],
        },
      },
    ]);
    const surface = renderer.processor.model.getSurface(surfaceId)!;
    const button = new GenericBinder<{ action(): Promise<void> }>(
      new ComponentContext(surface, 'button'),
      ButtonApi.schema,
    );
    t.after(() => button.dispose());
    surface.dataModel.set('/name', 'edited');
    await button.snapshot.action();
    assert.equal(messages.length, 1);
    await runtime.handle(JSON.parse(JSON.stringify(messages.pop())));
    const expected = typeof value === 'string' ? value : 'edited';
    assert.deepEqual(handled.pop(), {
      ['__proto__']: expected,
      rows: [{ ['__proto__']: expected }],
      ordinary: 'control',
    });
  }
});

test('preparation uses only canonical helpers from the surface catalog', (t) => {
  const input = { field: 'value' };
  const update = (context: Record<string, unknown>) => ({
    version: 'v0.9' as const,
    updateComponents: {
      surfaceId: 'main',
      components: [
        {
          id: 'button',
          component: 'Button',
          catalogId: resourceCatalog.id,
          child: 'label',
          action: { event: { name: 'save', context } },
        },
      ],
    },
  });
  for (const [canonical, replaced, expected] of [
    [
      mergeObjectsFunction,
      nullInputFunction,
      {
        input: {
          call: mergeObjectsFunction.name,
          args: { objects: [input] },
          returnType: 'object',
        },
        other: null,
      },
    ],
    [
      nullInputFunction,
      mergeObjectsFunction,
      {
        input,
        other: { call: nullInputFunction.name, args: {}, returnType: 'any' },
      },
    ],
  ] as const) {
    const custom = new Catalog(
      'https://example.org/partial',
      'v0.9',
      [...resourceCatalog.components.values()],
      [canonical, { ...replaced, execute: () => 'custom' }],
    );
    const renderer = createA2uiRenderer({
      catalogs: [custom, resourceCatalog],
      onMessage() {},
    });
    t.after(() => renderer.close());
    renderer.apply([
      {
        version: 'v0.9',
        createSurface: { surfaceId: 'main', catalogId: custom.id },
      },
    ]);
    assert.deepEqual(
      prepareSurfaceMessage(
        update({ input, other: null }),
        renderer.processor.model,
      ),
      update(expected),
    );
  }
});

test('shared SDK fixture object input remains reactive through the latest catalog validator', async (t) => {
  const fixture = await Bun.file(
    new URL('../../../spec/fixtures/basic.json', import.meta.url),
  ).json();
  const original = structuredClone(fixture.initialMessages);
  const actions: A2uiClientAction[] = [];
  const processor = new MessageProcessor([resourceCatalog], (action) => {
    actions.push(action);
  });
  t.after(() => processor.model.dispose());
  processor.processMessages(
    fixture.initialMessages.map((message: A2uiMessage) =>
      prepareRendererMessage(message),
    ),
  );
  assert.deepEqual(fixture.initialMessages, original);
  const surface = processor.model.getSurface('main')!;
  const binder = new GenericBinder<{ action: () => void }>(
    new ComponentContext(surface, 'action:run'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  binder.snapshot.action();
  await Promise.resolve();
  assert.deepEqual(actions[0]?.context.input, { temperature: 50 });
  surface.dataModel.set('/$local/form/temperature', 75);
  binder.snapshot.action();
  await Promise.resolve();
  assert.deepEqual(actions[1]?.context.input, { temperature: 75 });
});

test('void SDK action input stays null through the latest DynamicValue schema', async (t) => {
  const fixture = await Bun.file(
    new URL('../../../spec/fixtures/basic.json', import.meta.url),
  ).json();
  fixture.initialMessages[1].updateComponents.components.find(
    (component: { id: string }) => component.id === 'action:run',
  ).action.event.context.input = null;
  const actions: A2uiClientAction[] = [];
  const processor = new MessageProcessor([resourceCatalog], (action) => {
    actions.push(action);
  });
  t.after(() => processor.model.dispose());
  processor.processMessages(
    fixture.initialMessages.map((message: A2uiMessage) =>
      prepareRendererMessage(message),
    ),
  );
  const binder = new GenericBinder<{ action: () => void }>(
    new ComponentContext(processor.model.getSurface('main')!, 'action:run'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  binder.snapshot.action();
  await Promise.resolve();
  assert.equal(actions.length, 1);
  assert.equal(actions[0]!.context.input, null);
});
