import { A2uiButton as ButtonApi } from '@a2ui/web_core/catalogs/basic/v1';
import assert from 'node:assert/strict';
import {
  MessageProcessor,
  GenericBinder,
  ComponentContext,
  type ActionPayload as A2uiClientAction,
} from '@a2ui/web_core';
import { test } from '@omochi-ui/core/testing';
import { resourceCatalog } from '../src/resources.js';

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
  processor.processMessages(fixture.initialMessages);
  assert.deepEqual(fixture.initialMessages, original);
  const surface = processor.model.getSurface('main')!;
  const binder = new GenericBinder<{ action: () => void }>(
    new ComponentContext(surface, 'x616374696f6e3a72756e'),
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

test('void SDK action uses empty context', async (t) => {
  const fixture = await Bun.file(
    new URL('../../../spec/fixtures/basic.json', import.meta.url),
  ).json();
  fixture.initialMessages[1].updateComponents.components.find(
    (component: { id: string }) => component.id === 'x616374696f6e3a72756e',
  ).action.event.context = {};
  const actions: A2uiClientAction[] = [];
  const processor = new MessageProcessor([resourceCatalog], (action) => {
    actions.push(action);
  });
  t.after(() => processor.model.dispose());
  processor.processMessages(fixture.initialMessages);
  const binder = new GenericBinder<{ action: () => void }>(
    new ComponentContext(
      processor.model.getSurface('main')!,
      'x616374696f6e3a72756e',
    ),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  binder.snapshot.action();
  await Promise.resolve();
  assert.equal(actions.length, 1);
  assert.equal(actions[0]!.context.input, undefined);
});
