import { componentId } from '../src/v1.js';
import assert from 'node:assert/strict';
import { test } from '@omochi-ui/core/testing';
import { isV1Client } from '@omochi-ui/core';
import {
  App,
  schema,
  ProtocolError,
  DeclarationError,
  type Expr,
  type JsonValue,
  type ModelBinding,
} from '../src/index.js';

const input = schema.object({
  temperature: schema.number(),
  note: schema.optional(schema.string()),
});
test('validates wire input before running a handler', async () => {
  let calls = 0;
  const app = new App({});
  app.action('run', input, () => {
    calls++;
  });
  const runtime = app.build();
  for (const value of [
    {},
    { temperature: 'bad' },
    { temperature: 1, extra: true },
    { temperature: Infinity },
  ] satisfies JsonValue[]) {
    await assert.rejects(
      runtime.invoke('run', value as JsonValue),
      ProtocolError,
    );
  }
  await runtime.invoke('run', { temperature: 1 });
  assert.equal(calls, 1);
});
test('serializes nested expressions and rejects non-JSON input', () => {
  const app = new App({});
  const action = app.action(
    'run',
    schema.object({ values: schema.array(schema.number()) }),
    () => {},
  );
  app.surface('main', (ui) => {
    const local = ui.local('form', { n: 2 });
    assert.deepEqual(
      action.call({ values: [1, local.field('n').value()] }).input,
      { values: [1, { path: '/$local/form/n' }] },
    );
    assert.throws(() => action.call({ values: [NaN] }), DeclarationError);
  });
  app.build().render();
});
test('schemas handle tuples, null, maps and unions without coercion', () => {
  const s = schema.object({
    tuple: schema.tuple(schema.string(), schema.boolean()),
    map: schema.map(schema.nullable(schema.integer())),
    kind: schema.union(schema.literal('a'), schema.literal('b')),
  });
  const v = { tuple: ['x', true], map: { one: null, two: 2 }, kind: 'a' };
  assert.deepEqual(s.parse(v), v);
  assert.throws(() => s.parse({ ...v, map: { two: '2' } }), ProtocolError);
});

// Compile-only regression cases. Calling this function is intentionally unnecessary.
function typing() {
  const app = new App({});
  const run = app.action('run', input, () => {});
  // @ts-expect-error missing required input
  run.call({});
  // @ts-expect-error wrong input type
  run.call({ temperature: 'bad' });
  app.surface('main', (ui) => {
    const local = ui.local('form', { temperature: 1, name: 'x' });
    // @ts-expect-error missing field
    local.field('missing');
    // @ts-expect-error writable binding has wrong type
    ui.slider('n', 0, 1, { bind: local.field('name').bind() });
    // @ts-expect-error expression result has wrong type
    const _expr: Expr<number> = local.field('name').value();
    ui.slider('n', 0, 1, {
      default: 1,
      // @ts-expect-error default and binding are exclusive
      bind: local.field('temperature').bind(),
    });
  });
}
void typing;

test('shared action input validation fixture', async () => {
  const fixture = await Bun.file(
    new URL('../../../../spec/fixtures/action-input.json', import.meta.url),
  ).json();
  for (const value of fixture.valid)
    assert.deepEqual(input.parse(value), value);
  for (const value of fixture.invalid)
    assert.throws(() => input.parse(value), ProtocolError);
});

test('shared action messages preserve input precedence', async () => {
  const fixture = await Bun.file(
    new URL('../../../../spec/fixtures/action-input.json', import.meta.url),
  ).json();
  for (const { name, message, input } of fixture.messages) {
    assert.equal(isV1Client(message), true, name);
    const calls: (string | null)[] = [];
    const app = new App({});
    const run = app.action('run', schema.nullable(schema.string()), (value) => {
      calls.push(value);
    });
    app.surface('main', (ui) =>
      ui.button('Run', run.call(null), { key: 'go' }),
    );
    await app.build().handle(message);
    assert.deepEqual(calls, [input], name);
  }
});

test('action input presence follows own JSON properties', async () => {
  const calls: (string | null)[] = [];
  const app = new App({});
  const run = app.action('run', schema.nullable(schema.string()), (value) => {
    calls.push(value);
  });
  app.surface('main', (ui) => ui.button('Run', run.call(null), { key: 'go' }));
  const runtime = app.build();
  // Undefined and inherited properties are absent from JSON messages.
  for (const context of [
    { input: undefined },
    Object.create({ input: 'inherited' }),
  ]) {
    const message = JSON.parse(
      JSON.stringify({
        version: '1.0',
        action: {
          sourceComponentId: componentId('go'),
          timestamp: '2026-12-17T00:00:00Z',
          surfaceId: 'main',
          name: 'run',
          context,
        },
      }),
    );
    await runtime.handle(message);
  }
  await runtime.handle({
    version: '1.0',
    action: {
      sourceComponentId: componentId('go'),
      timestamp: '2026-12-17T00:00:00Z',
      surfaceId: 'main',
      name: 'run',
      context: Object.create({ input: 'inherited' }),
    },
  });
  assert.deepEqual(calls, [null, null, null]);
});

test('optional members stay optional through nullable and union', () => {
  for (const value of [
    schema.nullable(schema.optional(schema.string())),
    schema.union(schema.number(), schema.optional(schema.string())),
  ]) {
    const object = schema.object({ value });
    assert.deepEqual(object.parse({}), {});
    assert.deepEqual(object.parse({ value: 'yes' }), { value: 'yes' });
    assert.throws(() => object.parse({ value: false }), ProtocolError);
  }
});

test('invalid action inputs do not terminate the receive loop', async () => {
  const app = new App({});
  const calls: number[] = [];
  const run = app.action('run', schema.number(), (n) => {
    calls.push(n);
  });
  app.surface('main', (ui) => ui.button('Run', run.call(42), { key: 'go' }));
  const runtime = app.build();
  await runtime.start({
    capabilities: new Set(),
    async send() {},
    async *[Symbol.asyncIterator]() {
      yield {
        version: '1.0',
        action: {
          sourceComponentId: componentId('go'),
          timestamp: '2026-12-17T00:00:00Z',
          surfaceId: 'main',
          name: 'run',
          context: { input: 'invalid' },
        },
      };
      yield {
        version: '1.0',
        action: {
          sourceComponentId: componentId('go'),
          timestamp: '2026-12-17T00:00:00Z',
          surfaceId: 'main',
          name: 'run',
          context: { input: 42 },
        },
      };
    },
  });
  assert.deepEqual(calls, [42]);
});

test('handler and transport failures still terminate the receive loop', async () => {
  for (const error of [
    new Error('handler failed'),
    new ProtocolError('handler protocol error'),
  ]) {
    const app = new App({});
    const run = app.action('run', schema.number(), () => {
      throw error;
    });
    app.surface('main', (ui) => ui.button('Run', run.call(42), { key: 'go' }));
    await assert.rejects(
      app.build().start({
        capabilities: new Set(),
        async send() {},
        async *[Symbol.asyncIterator]() {
          yield {
            version: '1.0',
            action: {
              sourceComponentId: componentId('go'),
              timestamp: '2026-12-17T00:00:00Z',
              surfaceId: 'main',
              name: 'run',
              context: { input: 42 },
            },
          };
        },
      }),
      (e) => e === error,
    );
  }
  const app = new App({});
  await assert.rejects(
    app.build().start({
      capabilities: new Set(),
      async send() {
        throw new Error('transport failed');
      },
      async *[Symbol.asyncIterator]() {},
    }),
    /transport failed/,
  );
});

function scalarTyping() {
  new App({}).surface('main', (ui) => {
    ui.checkBox('enabled', {
      label: 'Enabled',
      bind: ui.local('enabled', false).bind(),
    });
    ui.slider('n', 0, 10, { bind: ui.local('n', 0).bind() });
    ui.textField('text', { label: 'Text', bind: ui.local('text', '').bind() });
    ui.textField('invalid', {
      label: 'Invalid',
      // @ts-expect-error binding is still invariant
      bind: ui.local('flag', true).bind(),
    });
    const form = ui.local('form', {
      nested: { enabled: false },
      flags: [false],
      pair: [false, ''] as [false, ''],
    });
    const flags: ModelBinding<boolean[]> = form.field('flags').bind();
    const pair: ModelBinding<[boolean, string]> = form.field('pair').bind();
    ui.textField('invalidNested', {
      label: 'Invalid',
      // @ts-expect-error nested bindings remain invariant
      bind: form.field('nested').field('enabled').bind(),
    });
    void flags;
    void pair;
  });
}
void scalarTyping;

test('nested local defaults widen to bindable control types', () => {
  const app = new App({});
  app.surface('main', (ui) => {
    const form = ui.local('form', {
      enabled: false,
      nested: { enabled: true, label: '', count: 0 },
      choices: ['one'],
    });
    ui.checkBox('enabled', {
      label: 'Enabled',
      bind: form.field('enabled').bind(),
    });
    const nested = form.field('nested');
    ui.checkBox('nestedEnabled', {
      label: 'Nested enabled',
      bind: nested.field('enabled').bind(),
    });
    ui.textField('label', {
      label: 'Label',
      bind: nested.field('label').bind(),
    });
    ui.slider('count', 0, 10, { bind: nested.field('count').bind() });
    ui.choicePicker('choices', {
      options: [{ label: 'One', value: 'one' }],
      bind: form.field('choices').bind(),
    });
  });
  const declaration = app.build().declaration('main');
  assert.deepEqual(declaration.locals.form?.initial, {
    enabled: false,
    nested: { enabled: true, label: '', count: 0 },
    choices: ['one'],
  });
  assert.deepEqual(
    declaration.root.slots?.[0]?.nodes.map((node) => node.props.value),
    [
      { path: '/$local/form/enabled' },
      { path: '/$local/form/nested/enabled' },
      { path: '/$local/form/nested/label' },
      { path: '/$local/form/nested/count' },
      { path: '/$local/form/choices' },
    ],
  );
});

test('object merges are typed and require an explicit renderer capability', async () => {
  const {
    mergeObjects,
    Expr,
    MERGE_OBJECTS_CAPABILITY,
    CapabilityError,
    Reconciler,
  } = await import('../src/index.js');
  const fixture = await Bun.file(
    new URL('../../../../spec/fixtures/action-input.json', import.meta.url),
  ).json();
  const app = new App({});
  const run = app.action(
    'run',
    schema.object({ title: schema.string(), count: schema.number() }),
    () => {},
  );
  // @ts-expect-error scalar expressions are not object operands
  mergeObjects(Expr.reference<number>('/scalar'));
  // @ts-expect-error arrays are not object operands
  mergeObjects([1, 2]);
  const input = mergeObjects(
    { title: 'x' },
    Expr.reference<{ count: number }>('/$local/nested'),
  );
  assert.deepEqual(run.call(input).input, fixture.merge.expression);
  const { UI } = await import('../src/index.js');
  const custom = new UI('main', {
    id: 'urn:test:catalog',
    name: 'Custom',
    wireSites: [['Button', 'child', 'child']],
  });
  custom.button('Run', run.call(input));
  const built = custom.build();
  assert.deepEqual(built.requiredCapabilities, [MERGE_OBJECTS_CAPABILITY]);
  assert.throws(() => new Reconciler([], '1.0').render(built), CapabilityError);
  // @ts-expect-error inferred merge output does not satisfy action input
  run.call(mergeObjects({ title: 'x' }, { count: 'wrong' }));
  app.surface('main', (ui) => ui.button('Run', run.call(input)));
  const declaration = app.build().declaration('main');
  assert.deepEqual(declaration.requiredCapabilities, [
    MERGE_OBJECTS_CAPABILITY,
  ]);
  assert.throws(
    () => new Reconciler([], '1.0').render(declaration),
    CapabilityError,
  );
  assert.ok(
    new Reconciler([MERGE_OBJECTS_CAPABILITY]).render(declaration).length,
  );
});
