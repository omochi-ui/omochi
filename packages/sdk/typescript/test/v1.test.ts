import { isV1Client } from '@omochi-ui/core';
import { A2uiSnapshot } from '../src/node/snapshot.js';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from '@omochi-ui/core/testing';
import {
  Action,
  BASIC_CATALOG,
  CapabilityError,
  DeclarationError,
  UI,
  mergeObjects,
  MERGE_OBJECTS_CAPABILITY,
} from '../src/index.js';
import type { DataBinding, FunctionCall } from '../src/catalog.js';
import { Reconciler } from '../src/reconcile.js';
import { componentId, expression } from '../src/v1.js';
import type { Declaration, JsonObject, JsonValue } from '../src/types.js';

function readFixture(name: string) {
  return JSON.parse(
    readFileSync(
      new URL(
        '../../../../spec/fixtures/a2ui-v1/' + name + '.json',
        import.meta.url,
      ),
      'utf8',
    ),
  );
}

function fixture(name: string) {
  const value = readFixture(name);
  if (name === 'data-model' || name === 'draft-delivery') {
    const views = readFixture('draft-views');
    const cases =
      name === 'data-model'
        ? value
        : [...value.transitions, ...Object.values(value.views)];
    for (const item of cases)
      for (const sample of [item, ...(item.steps ?? [])])
        for (const key of ['root', 'afterRoot', 'viaRoot', 'unsafeRoot'])
          if (typeof sample[key] === 'string')
            sample[key] = structuredClone(views[sample[key]]);
  }
  return value;
}

test('a built declaration retains the inputs from its component tree', () => {
  const ui = new UI('main', BASIC_CATALOG);
  ui.textField('a', { label: 'A' });
  const declaration = ui.build();
  ui.textField('b', { label: 'B' });

  const messages = new Reconciler([], '1.0').render(declaration);
  assert.deepEqual(messages.at(-1)?.updateDataModel, {
    surfaceId: 'main',
    path: '/',
    value: { inputs: { a: '' }, $local: {} },
  });
  assert.deepEqual(ui.build().data.inputs, { a: '', b: '' });
});

test('1.0 identities and dynamic values', () => {
  for (const { key, id } of fixture('component-ids'))
    assert.equal(componentId(key), id);
  for (const { input, expected } of fixture('expressions'))
    assert.deepEqual(expression(input as JsonValue), expected);
});

test('1.0 converts generated catalog sites and leaves static JSON alone', () => {
  const { declaration, custom } = fixture('basic');
  declaration.catalogId = 'urn:test:catalog';
  declaration.root.slots[0].nodes = [
    { key: 'a', component: 'Empty', props: {} },
    { key: 'b', component: 'Badge', props: custom.props },
  ];
  const r = new Reconciler([MERGE_OBJECTS_CAPABILITY], '1.0');
  const render = () =>
    r.render(declaration, [
      ['Badge', 'metadata', 'literal'],
      ['Badge', 'targets.*', 'child'],
      ['Badge', 'accessibility', 'literal'],
      ['Badge', 'accessibility.label', 'child'],
      ['Badge', 'checks', 'literal'],
      ['Badge', '@checks.*.condition', 'expression'],
      ['Badge', 'panels.*.child', 'child'],
      ['Badge', 'panels.*.title', 'expression'],
      ['Badge', 'action.event.context', 'fields'],
      ['Badge', 'children', 'children'],
      ['Badge', 'dynamic', 'expression'],
      ['Badge', 'catalogId', 'literal'],
      ['Badge', 'binding', 'binding'],
      ['Badge', 'nullableBinding', 'nullable-binding'],
      ['Badge', 'wrapped', 'expression'],
      ['Badge', 'wrapped.args.query', 'binding'],
    ]);
  const messages = render();
  for (const props of custom.invalidProps) {
    declaration.root.slots[0].nodes[1].props = props;
    assert.throws(render);
  }
  declaration.root.slots[0].nodes[1].props = custom.props;
  assert.deepEqual(render(), []);
  const update = messages[1]!.updateComponents as { components: JsonValue[] };
  assert.deepEqual(update.components[1], custom.expected);
});

test('custom templates keep @index in arguments and void calls in actions', () => {
  const { declaration, customTemplate } = fixture('basic');
  declaration.catalogId = 'urn:test:catalog';
  declaration.root = customTemplate.root;
  const reconciler = new Reconciler([MERGE_OBJECTS_CAPABILITY], '1.0');
  const render = () =>
    reconciler.render(declaration, [
      ['Badge', 'checks', 'literal'],
      ['Badge', 'checks.*.condition', 'expression'],
      ['Badge', 'label', 'expression'],
      ['Badge', 'tap.functionCall', 'expression'],
      ['Badge', 'tap.event.context', 'fields'],
    ]);
  const update = render()[1]!.updateComponents as { components: JsonValue[] };
  assert.deepEqual(update.components[0], customTemplate.expected);
  const item = declaration.root.slots[0].nodes[0];
  const good = item.props;
  for (const props of customTemplate.invalidProps) {
    item.props = props;
    assert.throws(render);
    item.props = good;
    assert.deepEqual(render(), []);
  }
});

test('1.0 reconciles a complete declaration and rejects duplicate keys atomically', () => {
  const { declaration, initialMessages } = fixture('basic') as {
    declaration: Declaration;
    initialMessages: JsonValue[];
  };
  const r = new Reconciler([MERGE_OBJECTS_CAPABILITY], '1.0');
  assert.deepEqual(r.render(declaration), initialMessages);
  const invalid = fixture('invalid');
  const field = fixture('catalog').find(
    (c: { patterns?: string[] }) => c.patterns,
  ).root;
  for (const patch of [
    ...invalid.declarations,
    ...invalid.patterns.map((validationRegexp: string) => ({
      ...field,
      slots: [],
      props: { ...field.props, validationRegexp },
    })),
  ]) {
    const bad = structuredClone(declaration);
    Object.assign(patch.data || patch.locals ? bad : bad.root, patch);
    assert.throws(() => r.render(bad));
    assert.deepEqual(r.render(declaration), []);
  }
  const refs = fixture('basic');
  assert.deepEqual(r.render({ ...declaration, root: refs.references }), [
    {
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: refs.expectedReferences,
      },
    },
  ]);
  r.render(declaration);
  const nodes = declaration.root.slots![0]!.nodes;
  nodes.push(nodes[0]!);
  assert.throws(() => r.render(declaration), /duplicate/);
  nodes.pop();
  assert.deepEqual(r.render(declaration), []);
  assert.deepEqual(r.close('main'), [
    { version: '1.0', deleteSurface: { surfaceId: 'main' } },
  ]);
});

test('1.0 Basic Catalog maps headings, template references and checks', () => {
  const cases = fixture('catalog');
  const field = cases.find((c: { patterns?: string[] }) => c.patterns);
  for (const pattern of field.patterns) {
    const copy = structuredClone(field);
    copy.root.props.validationRegexp = pattern;
    copy.expected[0]['@checks'][0].condition.args.pattern = pattern;
    cases.push(copy);
  }
  for (const { root, expected } of [...cases, fixture('basic').voidAction]) {
    const { declaration } = fixture('basic');
    const messages = new Reconciler([], '1.0').render({ ...declaration, root });
    assert.deepEqual(messages[1]!.updateComponents, {
      surfaceId: 'main',
      components: expected,
    });
  }
});

test('direct Button declarations require an action', () => {
  // @ts-expect-error A child does not specify what activating the button does.
  const missing: import('../src/catalog.js').ButtonProps = { child: 'label' };
  assert.equal(missing.action, undefined);
  const event = { name: 'approve', userMessage: 'Approved' };
  const functionCall = {
    call: 'formatString',
    args: { value: 'x' },
    returnType: 'string' as const,
  };
  const accept = (action: import('../src/catalog.js').WireAction) => action;
  accept({ event });
  accept({ functionCall });
  // @ts-expect-error An action must have exactly one variant.
  accept({ event, functionCall });
  // @ts-expect-error An action with no variant cannot be dispatched.
  accept({});
  const { declaration } = fixture('basic');
  declaration.root = {
    key: 'root',
    component: 'Button',
    props: { action: { event } },
    slots: [
      {
        path: '/child',
        kind: 'single',
        nodes: [
          { key: 'label', component: 'Text', props: { text: 'Approve' } },
        ],
      },
    ],
  };
  const messages = new Reconciler([], '1.0').render(declaration);
  const update = messages[1]!.updateComponents as {
    components: { action?: unknown }[];
  };
  assert.deepEqual(update.components.at(-1)?.action, { event });
});

test('accessibility hidden accepts booleans, raw paths and boolean bindings', () => {
  const ui = new UI('main', BASIC_CATALOG);
  const hidden = ui.local('hidden', false);
  ui.text('Literal', { accessibility: { hidden: true } });
  ui.text('Path', { accessibility: { hidden: { path: '/hidden' } } });
  ui.text('Bound', { accessibility: { hidden: hidden.bind() } });
  ui.text('Read', { accessibility: { hidden: hidden.value() } });
  const result = new Reconciler([], '1.0').render(ui.build());
  const update = result[1]!.updateComponents as {
    components: Record<string, JsonValue>[];
  };
  assert.deepEqual(
    update.components.slice(0, 4).map((item) => item['@accessibility']),
    [
      { hidden: true },
      { hidden: { '@path': '/hidden' } },
      { hidden: { '@path': '/$local/hidden' } },
      { hidden: { '@path': '/$local/hidden' } },
    ],
  );
  const text = ui.local('text', 'false');
  // @ts-expect-error A string binding cannot control visibility.
  ui.text('Invalid', { accessibility: { hidden: text.bind() } });
  // @ts-expect-error A string expression cannot control visibility.
  ui.text('Invalid read', { accessibility: { hidden: text.value() } });
});

test('local reads belong to one render even after encoding an action', () => {
  for (const complete of [false, true]) {
    const source = new UI('source', BASIC_CATALOG);
    const flag = source.local('hidden', true);
    const binding = flag.bind();
    const read = flag.value();
    const call = new Action<{ flag: boolean }>('save').call({ flag: read });
    if (complete) source.build();
    for (const ref of [binding, read]) {
      for (const prop of ['hidden', 'checks']) {
        const target = new UI('target', BASIC_CATALOG);
        target.local('hidden', false);
        if (prop === 'hidden')
          target.text('Name', { accessibility: { hidden: ref } });
        else
          target.textField('name', {
            label: 'Name',
            checks: [{ condition: ref }],
          });
        assert.throws(() => target.build(), DeclarationError);
      }
    }
    const next = new UI('source', BASIC_CATALOG);
    next.local('hidden', false);
    next.button('Save', call);
    assert.throws(() => next.build(), DeclarationError);
  }
});

test('validate the final props and detach them from later writes', () => {
  const ui = new UI('main', BASIC_CATALOG);
  const own = ui.local('hidden', false).bind();
  const foreign = new UI('other', BASIC_CATALOG).local('hidden', true).bind();
  const checks = [{ condition: own }];
  const accessibility = { hidden: own };
  ui.textField('name', { label: 'Name', checks, accessibility });
  checks[0]!.condition = foreign;
  assert.throws(() => ui.build(), DeclarationError);
  checks[0]!.condition = own;
  const declaration = ui.build();
  checks[0]!.condition = foreign;
  accessibility.hidden = foreign;
  const props = declaration.root.slots![0]!.nodes[0]!.props;
  assert.notEqual(props.checks, checks);
  assert.notEqual(props.accessibility, accessibility);
  assert.deepEqual(props.checks, [{ condition: { path: '/$local/hidden' } }]);
  assert.deepEqual(props.accessibility, { hidden: { path: '/$local/hidden' } });
});

test('metadata never declares a merge capability', () => {
  const ui = new UI('main', BASIC_CATALOG);
  const metadata = fixture('basic').custom.props['@metadata'];
  ui.text('Hello', { key: 'label', metadata });
  const declaration = ui.build();
  assert.deepEqual(declaration.requiredCapabilities, []);
  const update = new Reconciler([], '1.0').render(declaration)[1]!
    .updateComponents as { components: Record<string, JsonValue>[] };
  assert.deepEqual(update.components[0]!['@metadata'], metadata);
});

test('merged check conditions preserve reference owners and require the merge capability', () => {
  const ui = new UI('main', BASIC_CATALOG);
  const status = ui.local('status', { valid: true });
  const condition = mergeObjects(status.value(), { message: 'x' });
  ui.textField('name', { label: 'Name', checks: [{ condition }] });
  const declaration = ui.build();
  assert.deepEqual(declaration.requiredCapabilities, [
    MERGE_OBJECTS_CAPABILITY,
  ]);
  assert.throws(
    () => new Reconciler([], '1.0').render(declaration),
    CapabilityError,
  );
  const messages = new Reconciler([MERGE_OBJECTS_CAPABILITY], '1.0').render(
    declaration,
  );
  const update = messages[1]!.updateComponents as { components: JsonValue[] };
  assert.deepEqual(
    (update.components[0] as Record<string, JsonValue>)['@checks'],
    [
      {
        condition: {
          '@call': 'omochiMergeObjects',
          args: {
            objects: [{ '@path': '/$local/status' }, { message: 'x' }],
          },
        },
      },
    ],
  );

  const other = new UI('other', BASIC_CATALOG);
  other.local('status', { valid: false });
  other.textField('name', {
    label: 'Name',
    checks: [{ condition: mergeObjects(condition, { code: 'INVALID' }) }],
  });
  assert.throws(() => other.build(), /another render/);
});

test('check bindings accept raw paths, booleans and structured validation results', () => {
  const ui = new UI('main', BASIC_CATALOG);
  const ok = ui.local('ok', true);
  const status = ui.local('status', {
    valid: false,
    message: 'Invalid',
    code: 'INVALID',
  });
  const text = ui.local('text', 'false');
  ui.textField('name', {
    label: 'Name',
    checks: [
      { condition: { path: '/ok' } },
      { condition: ok.bind() },
      { condition: status.bind() },
      { condition: ok.value() },
      { condition: status.value() },
    ],
  });
  const result = new Reconciler([], '1.0').render(ui.build());
  const update = result[1]!.updateComponents as { components: JsonValue[] };
  assert.deepEqual(
    (update.components[0] as Record<string, JsonValue>)['@checks'],
    [
      { condition: { '@path': '/ok' } },
      { condition: { '@path': '/$local/ok' } },
      { condition: { '@path': '/$local/status' } },
      { condition: { '@path': '/$local/ok' } },
      { condition: { '@path': '/$local/status' } },
    ],
  );
  ui.textField('other', {
    label: 'Other',
    // @ts-expect-error A string binding cannot serve as a validation result.
    checks: [{ condition: text.bind() }],
  });
  ui.textField('read', {
    label: 'Read',
    // @ts-expect-error A string expression cannot serve as a validation result.
    checks: [{ condition: text.value() }],
  });
});

test('validation result calls are accepted only for suitable Basic functions', () => {
  const build = (call: string) => {
    const ui = new UI('main', BASIC_CATALOG);
    ui.textField('name', {
      label: 'Name',
      checks: [
        {
          condition: {
            call,
            args: { value: { path: '/inputs/name' } },
            returnType: 'validationResult',
          },
        },
      ],
    });
    return ui.build();
  };
  const reconciler = new Reconciler([], '1.0');
  reconciler.render(build('required'));
  assert.throws(
    () => reconciler.render(build('formatString')),
    /invalid check/,
  );
  assert.deepEqual(reconciler.render(build('required')), []);
});

test('check call arguments encode local references recursively', () => {
  const ui = new UI('main', BASIC_CATALOG);
  const name = ui.local('name', 'Tea');
  const ok = ui.local('ok', true);
  const path: DataBinding = { path: '/$local/name' };
  const format: FunctionCall = {
    call: 'formatString',
    args: { value: name.bind().path },
    returnType: 'string',
  };
  ui.textField('name', {
    label: 'Name',
    checks: [
      ...[name.value(), name.bind(), path, format].map((value) => ({
        condition: {
          call: 'required',
          args: { value },
          returnType: 'validationResult' as const,
        },
      })),
      {
        condition: {
          call: 'omochiMergeObjects',
          args: { objects: [{ valid: ok.value() }] },
          returnType: 'object',
        },
      },
    ],
  });
  const messages = new Reconciler([MERGE_OBJECTS_CAPABILITY], '1.0').render(
    ui.build(),
  );
  const update = messages[1]!.updateComponents as { components: JsonObject[] };
  assert.deepEqual(update.components[0]!['@checks'], [
    ...[
      { '@path': '/$local/name' },
      { '@path': '/$local/name' },
      { '@path': '/$local/name' },
      { '@call': 'formatString', args: { value: '/$local/name' } },
    ].map((value) => ({ condition: { '@call': 'required', args: { value } } })),
    {
      condition: {
        '@call': 'omochiMergeObjects',
        args: { objects: [{ valid: { '@path': '/$local/ok' } }] },
      },
    },
  ]);
});

test('direct TextField declarations require a value', () => {
  // @ts-expect-error Direct declarations must provide the binding or initial value.
  const missing: import('../src/catalog.js').TextFieldProps = { label: 'A' };
  assert.equal(missing.value, undefined);
});

test('a missing slot index is rejected before a JSON round trip or diff commit', () => {
  const { declaration } = fixture('basic');
  const r = new Reconciler([], '1.0');
  const render = (index: number) =>
    r.render({
      ...declaration,
      root: {
        key: 'root',
        component: 'Column',
        props: {},
        slots: [
          {
            kind: 'single',
            path: '/children/' + index,
            nodes: [{ key: 'a', component: 'Text', props: { text: 'A' } }],
          },
        ],
      },
    });
  assert.throws(() => render(1), DeclarationError);
  const messages = render(0);
  const snapshot = new A2uiSnapshot();
  for (const message of JSON.parse(JSON.stringify(messages)))
    snapshot.apply(message);
  assert.deepEqual(render(0), []);
  const replay = snapshot.messages();
  const choice = { component: 'ChoicePicker', value: [], options: [] };
  const field = { component: 'TextField', label: 'Name', value: '' };
  const sparse: Record<string, JsonValue>[] = [
    { component: 'Column', children: Array(1) },
    { component: 'Tabs', tabs: Array(1) },
    { ...field, '@checks': Array(1) },
    {
      ...field,
      '@checks': [
        { condition: { '@call': 'and', args: { values: Array(2) } } },
      ],
    },
    { ...choice, options: Array(1) },
    { ...choice, value: Array(1) },
  ];
  for (const node of sparse) {
    assert.throws(() =>
      snapshot.apply({
        version: '1.0',
        updateComponents: {
          surfaceId: 'main',
          components: [{ id: 'root', ...node }],
        },
      }),
    );
    assert.deepEqual(snapshot.messages(), replay);
  }
});

test('an explicit any return hint does not restrict a URL', () => {
  const { declaration } = fixture('basic');
  const { unknownUrlRoot } = fixture('snapshot');
  const messages = new Reconciler([], '1.0').render({
    ...declaration,
    root: unknownUrlRoot,
  });
  const update = messages[1]?.updateComponents as { components: JsonObject[] };
  const root = update.components.find((component) => component.id === 'root');
  assert.deepEqual(root?.action, {
    functionCall: {
      '@call': 'openUrl',
      args: { url: { '@call': 'myCheck', args: { value: 'x' } } },
    },
  });
});

test('a rejected Basic declaration leaves the pending data change for retry', () => {
  const { declaration } = fixture('basic');
  const r = new Reconciler(['omochi.mergeObjects/1'], '1.0');
  const { mergedRoot, invalidRoots } = fixture('snapshot');
  declaration.root = mergedRoot;
  assert.throws(
    () => new Reconciler([], '1.0').render(declaration),
    CapabilityError,
  );
  declaration.data = { n: 0 };
  r.render(declaration);
  declaration.data.n = 1;
  for (const root of invalidRoots)
    assert.throws(
      () => r.render({ ...declaration, root }),
      DeclarationError,
      JSON.stringify(root),
    );
  assert.deepEqual(r.render(declaration), [
    {
      version: '1.0',
      updateDataModel: { surfaceId: 'main', path: '/n', value: 1 },
    },
  ]);
});

test('index scope follows every ordinary path after a Basic batch', () => {
  const { messages, indexScope } = fixture('snapshot');
  const create = (components: JsonValue[]) => ({
    version: '1.0' as const,
    createSurface: { ...messages[0].createSurface, components },
  });
  const snapshot = new A2uiSnapshot();
  const update = (components: JsonValue[]) =>
    snapshot.apply({
      version: '1.0',
      updateComponents: { surfaceId: 'main', components },
    });
  snapshot.apply(create(indexScope.initial));
  const replay = snapshot.messages();
  for (const node of indexScope.invalid) {
    const nodes = indexScope.initial.map((v: { id: string }) =>
      v.id === node.id ? node : v,
    );
    assert.throws(() => new A2uiSnapshot().apply(create(nodes)));
    assert.throws(() => update([node]));
    assert.deepEqual(snapshot.messages(), replay);
  }
  update(indexScope.corrected);
});

test('validate cycles after overlaying the full Basic batch', () => {
  const { messages, graph } = fixture('snapshot');
  const snapshot = new A2uiSnapshot();
  const createSurface = {
    ...messages[0].createSurface,
    components: graph.initial,
  };
  const update = (components: JsonValue[]) =>
    snapshot.apply({
      version: '1.0',
      updateComponents: { surfaceId: 'main', components },
    });
  assert.throws(() =>
    snapshot.apply({
      version: '1.0',
      createSurface: {
        ...createSurface,
        components: [graph.initial[1], ...graph.cycle],
      },
    }),
  );
  snapshot.apply({ version: '1.0', createSurface });
  const replay = snapshot.messages();
  assert.throws(() => update(graph.cycle));
  assert.deepEqual(snapshot.messages(), replay);
  update(graph.reversed);
  assert.deepEqual(snapshot.messages()[1]!.updateComponents, {
    surfaceId: 'main',
    components: [graph.initial[0], ...graph.reversed.toReversed()],
  });
});

test('non-JSON values do not advance initial or incremental delivery', () => {
  const { declaration } = fixture('basic');
  const r = new Reconciler([], '1.0');
  const render = (a: unknown) => r.render({ ...declaration, data: { a } });
  const invalid = () => render(new Date('2026-01-01'));
  assert.throws(invalid, /non-JSON/);
  const snapshot = new A2uiSnapshot();
  const initial = render({});
  assert.equal(initial.length, 3);
  for (const message of initial) snapshot.apply(message);
  assert.throws(invalid, /non-JSON/);
  assert.deepEqual(render({}), []);
});

test('non-finite data never commits a local reset or its replay', () => {
  const { declaration } = fixture('basic');
  const r = new Reconciler([], '1.0');
  const s = new A2uiSnapshot();
  const render = (initial: JsonValue, resetKey: number) =>
    r.render({
      ...declaration,
      locals: { amount: { initial, resetKey } },
    });
  assert.throws(() => render([Infinity], 0));
  for (const message of render(1, 0)) s.apply(message);
  const replay = s.messages();
  for (const initial of [Infinity, -Infinity, NaN, { nested: [Infinity] }]) {
    assert.throws(() => render(initial, 1));
    assert.throws(() =>
      s.apply({
        version: '1.0',
        updateDataModel: {
          surfaceId: 'main',
          path: '/$local/amount',
          value: initial,
        },
      }),
    );
    assert.deepEqual(s.messages(), replay);
  }
  assert.deepEqual(render(2, 1), [
    {
      version: '1.0',
      updateDataModel: { surfaceId: 'main', path: '/$local/amount', value: 2 },
    },
  ]);
});

test('invalid Basic calls preserve sibling data for a corrected retry', () => {
  const { declaration } = fixture('basic');
  const { invalidInputs, retryInput } = fixture('snapshot');
  const r = new Reconciler(['omochi.mergeObjects/1'], '1.0');
  const snapshot = new A2uiSnapshot();
  declaration.locals = {};
  declaration.data.counter = 0;
  for (const message of r.render(declaration)) snapshot.apply(message);
  declaration.data.counter = 1;
  const context =
    declaration.root.slots[0].nodes.at(-1).props.action.event.context;
  for (const input of invalidInputs) {
    context.input = input;
    assert.throws(() => r.render(declaration));
  }
  context.input = retryInput;
  for (const message of r.render(declaration)) snapshot.apply(message);
  assert.deepEqual(snapshot.messages().at(-1)?.updateDataModel, {
    surfaceId: 'main',
    path: '/',
    value: { ...declaration.data, $local: {} },
  });
});

test('snapshot measures binding paths before normalizing relative paths', () => {
  const { messages, bindingPathLengths } = fixture('snapshot');
  for (const { absolute, bytes, accepted } of bindingPathLengths) {
    const snapshot = new A2uiSnapshot();
    snapshot.apply(messages[0]);
    const prefix = (absolute ? '/' : '') + ('x'.repeat(1024) + '/').repeat(7);
    const path = prefix + 'x'.repeat(bytes - prefix.length);
    const apply = () =>
      snapshot.apply({
        version: '1.0',
        updateComponents: {
          surfaceId: 'main',
          components: [
            { id: 'root', component: 'Text', text: { '@path': path } },
          ],
        },
      });
    if (accepted) assert.doesNotThrow(apply);
    else assert.throws(apply);
  }
});

test('snapshot validates row keys reached by template expansion before committing', () => {
  const { messages, templatePathKeyLengths } = fixture('snapshot');
  const components: JsonObject[] = [
    {
      id: 'root',
      component: 'Column',
      children: { path: '/rows', componentId: 'inner' },
    },
    {
      id: 'inner',
      component: 'Column',
      children: { path: 'items', componentId: 'leaf' },
    },
    { id: 'leaf', component: 'Text', text: 'Leaf' },
  ];
  for (const { length, accepted } of templatePathKeyLengths) {
    const data = { rows: { ['あ'.repeat(length)]: { items: [{}] } } };
    const model = {
      version: '1.0' as const,
      updateDataModel: { surfaceId: 'main', path: '/', value: data },
    };
    const nodes = {
      version: '1.0' as const,
      updateComponents: { surfaceId: 'main', components },
    };
    for (const [initial, update] of [
      [nodes, model],
      [model, nodes],
    ]) {
      const snapshot = new A2uiSnapshot();
      snapshot.apply(messages[0]);
      snapshot.apply(initial);
      const before = snapshot.messages();
      if (accepted) assert.doesNotThrow(() => snapshot.apply(update));
      else {
        assert.throws(() => snapshot.apply(update), /resolved template path/);
        assert.deepEqual(snapshot.messages(), before);
      }
    }
  }
});

test('snapshot validates composed binding depth and the complete expansion budget', () => {
  const { messages, templateBindingDepths, templateTraversal } =
    fixture('snapshot');
  const check = (leaf: JsonObject, rows: JsonValue, accepted: boolean) => {
    const snapshot = new A2uiSnapshot();
    snapshot.apply(messages[0]);
    snapshot.apply({
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: [
          {
            id: 'root',
            component: 'Column',
            children: { path: '/rows', componentId: 'leaf' },
          },
          leaf,
        ],
      },
    });
    const before = snapshot.messages();
    const update = () =>
      snapshot.apply({
        version: '1.0',
        updateDataModel: { surfaceId: 'main', path: '/rows', value: rows },
      });
    if (accepted) assert.doesNotThrow(update);
    else {
      assert.throws(
        update,
        /resolved (binding|template) path|template expansion limit/,
      );
      assert.deepEqual(snapshot.messages(), before);
    }
  };
  for (const { segments, absolute, accepted } of templateBindingDepths) {
    const path = (absolute ? '/' : '') + Array(segments).fill('x').join('/');
    check(
      {
        id: 'leaf',
        component: 'TextField',
        label: 'Row',
        value: { '@path': path },
      },
      [{}],
      accepted,
    );
  }
  for (const { rows, unsafeKey, accepted } of templateTraversal) {
    const data = Object.fromEntries(
      Array.from({ length: rows }, (_, i) => [String(i), null]),
    );
    if (unsafeKey)
      Object.defineProperty(data, 'constructor', {
        value: null,
        enumerable: true,
      });
    check({ id: 'leaf', component: 'Text', text: 'row' }, data, accepted);
  }
});

test('render validates template update order before advancing its baseline', () => {
  const { templatePathKeyLengths } = fixture('snapshot');
  const declaration: Declaration = fixture('basic').declaration;
  const { length } = templatePathKeyLengths.find(
    ({ accepted }: { accepted: boolean }) => !accepted,
  );
  declaration.root = {
    key: 'root',
    component: 'Text',
    props: { text: 'before' },
    slots: [],
  };
  const oversized = { ['あ'.repeat(length)]: 'tea' };
  declaration.data = { rows: oversized, other: oversized };
  const r = new Reconciler([], '1.0');
  const snapshot = new A2uiSnapshot();
  for (const message of r.render(declaration)) snapshot.apply(message);
  declaration.root = {
    key: 'root',
    component: 'List',
    props: {},
    slots: [
      {
        path: '/children',
        kind: 'template',
        dataPath: '/rows',
        nodes: [
          { key: 'leaf', component: 'Text', props: { text: 'row' }, slots: [] },
        ],
      },
    ],
  };
  assert.throws(() => r.render(declaration), /resolved template path/);
  assert.throws(() => r.render(declaration), /resolved template path/);
  declaration.data = { rows: ['tea'], other: oversized };
  const updates = r.render(declaration);
  assert.equal(updates.length, 2);
  assert.ok(updates[0]!.updateDataModel);
  for (const message of updates) snapshot.apply(message);
  declaration.root.slots![0]!.dataPath = '/other';
  declaration.data = { rows: oversized, other: ['coffee'] };
  const transition = r.render(declaration);
  assert.equal(transition.length, 3);
  assert.equal((transition[0]!.updateDataModel as JsonObject).path, '/other');
  assert.ok(transition[1]!.updateComponents);
  assert.equal((transition[2]!.updateDataModel as JsonObject).path, '/rows');
  for (const message of transition) snapshot.apply(message);
  assert.deepEqual(r.render(declaration), []);
  declaration.root.slots![0]!.dataPath = '/rows';
  declaration.data = { rows: ['tea'], other: oversized };
  const reverse = r.render(declaration);
  assert.equal((reverse[0]!.updateDataModel as JsonObject).path, '/rows');
  assert.ok(reverse[1]!.updateComponents);
  assert.equal((reverse[2]!.updateDataModel as JsonObject).path, '/other');
  for (const message of reverse) snapshot.apply(message);
  assert.deepEqual(r.render(declaration), []);
});

test('render orders component prefixes and template capacity', () => {
  const { outer, inner, maxChildren, oldRow, newRow } =
    fixture('snapshot').templateTransition;
  const declaration: Declaration = fixture('basic').declaration;
  const leaf = { key: 'leaf', component: 'Text', props: { text: 'row' } };
  const list = (key: string, node: Declaration['root'], dataPath: string) => ({
    key,
    component: 'List',
    props: {},
    slots: [
      { kind: 'template' as const, path: '/children', nodes: [node], dataPath },
    ],
  });
  {
    const { full, half, scalars } = fixture('snapshot').templateBacktrack;
    const fields = (n: number) =>
      Object.fromEntries(
        Array.from({ length: scalars }, (_, i) => ['c' + i, n]),
      );
    const b = list('b', leaf, '/b/0/old');
    declaration.root = {
      key: 'root',
      component: 'Column',
      props: {},
      slots: [
        {
          path: '/children',
          kind: 'list',
          nodes: [
            list(
              'a',
              { ...leaf, key: 'other' },
              fixture('snapshot').templateBacktrack.path,
            ),
            b,
            fixture('snapshot').templateBacktrack.sibling,
          ],
        },
      ],
    };
    declaration.data = {
      ...fields(0),
      d: [],
      a: { rows: [] },
      b: [{ old: [], new: Array(full).fill(null) }],
    };
    const r = new Reconciler([], '1.0');
    const snapshot = new A2uiSnapshot();
    for (const message of r.render(declaration)) snapshot.apply(message);
    b.slots[0]!.dataPath = '/b/0/new';
    declaration.data = {
      ...fields(1),
      d: [],
      ...Object.fromEntries(
        Array.from({ length: scalars }, (_, i) => ['new' + i, 1]),
      ),
      a: { rows: Array(half).fill(null), ...fields(1) },
      b: [{ old: Array(half).fill(null), new: [] }],
    };
    for (const message of r.render(declaration)) snapshot.apply(message);
    assert.deepEqual(r.render(declaration), []);
  }
  {
    const { wholeModel, half } = fixture('snapshot').templateBacktrack;
    const inner = list('inner', leaf, 'old');
    declaration.root = list('root', list('middle', inner, '.'), '.');
    declaration.data = {
      a: [],
      b: [{ old: [], new: Array(wholeModel).fill(null) }],
    };
    const r = new Reconciler([], '1.0');
    const replay = new A2uiSnapshot();
    for (const message of r.render(declaration)) replay.apply(message);
    inner.slots[0]!.dataPath = 'new';
    declaration.data = {
      a: [{ old: Array(half).fill(null), new: Array(half).fill(null) }],
      b: [{ old: Array(half).fill(null), new: [] }],
    };
    for (const message of r.render(declaration)) replay.apply(message);
    assert.deepEqual(r.render(declaration), []);
  }
  const nested = list('inner', leaf, '/few');
  const root = list('root', nested, '/many');
  declaration.root = root;
  declaration.data = {
    many: Array(outer).fill(null),
    few: Array(inner).fill(null),
  };
  const reconciler = new Reconciler([], '1.0');
  const snapshot = new A2uiSnapshot();
  for (const message of reconciler.render(declaration)) snapshot.apply(message);
  root.slots[0]!.dataPath = '/few';
  nested.slots[0]!.dataPath = '/many';
  const [batch] = reconciler.render(declaration);
  const updates = (batch!.updateComponents as JsonObject)
    .components as JsonObject[];
  assert.equal(updates[0]!.id, 'root');
  for (const node of updates)
    snapshot.apply({
      version: '1.0',
      updateComponents: {
        surfaceId: declaration.surfaceId,
        components: [node],
      },
    });
  const children = Array(maxChildren + 1).fill('leaf');
  declaration.root = {
    key: 'root',
    component: 'Column',
    props: { children },
    slots: [{ path: '/children/0', kind: 'single', nodes: [leaf] }],
  };
  for (const candidate of [reconciler, new Reconciler([], '1.0')])
    assert.throws(() => candidate.render(declaration), /expansion limit/);
  children.pop();
  for (const message of reconciler.render(declaration)) snapshot.apply(message);

  declaration.root = list('root', leaf, '/rows');
  const rows = Object.fromEntries(
    Array.from({ length: maxChildren - 1 }, (_, i) => [`row${i}`, 1]),
  );
  declaration.data = { rows: { ...rows, [oldRow]: 1 } };
  for (const message of reconciler.render(declaration)) snapshot.apply(message);
  declaration.data = { rows: { ...rows, [newRow]: 1 } };
  const changes = reconciler.render(declaration);
  assert.deepEqual(
    changes.map((message) => (message.updateDataModel as JsonObject).path),
    [`/rows/${oldRow}`, `/rows/${newRow}`],
  );
  for (const message of changes) snapshot.apply(message);
});

test('component scheduling checks binding depth and can shrink a middle List first', () => {
  const { shrinks, grows, maxRelativeDepth } =
    fixture('snapshot').templateComponentOrdering;
  const { declaration } = fixture('basic');
  const leaf = {
    key: 'leaf',
    component: 'Text',
    props: { text: 'row' as JsonValue },
  };
  const list = (key: string, dataPath: string) => ({
    key,
    component: 'List',
    props: {},
    slots: [
      {
        path: '/children',
        kind: 'template' as const,
        nodes: [key === 'root' ? leaf : { ...leaf, key: key + 'Leaf' }],
        dataPath,
      },
    ],
  });
  const lists = [
    list('left', '/empty'),
    list('middle', '/large'),
    list('right', '/empty'),
  ];
  declaration.root = {
    key: 'root',
    component: 'Column',
    props: {},
    slots: [{ path: '/children', kind: 'list', nodes: lists }],
  };
  declaration.data = {
    empty: [],
    large: Array(shrinks).fill(null),
    grow: Array(grows).fill(null),
  };
  const r = new Reconciler([], '1.0');
  const snapshot = new A2uiSnapshot();
  for (const message of r.render(declaration)) snapshot.apply(message);
  lists[0]!.slots[0]!.dataPath = lists[2]!.slots[0]!.dataPath = '/grow';
  lists[1]!.slots[0]!.dataPath = '/empty';
  const [batch] = r.render(declaration);
  const updates = (batch!.updateComponents as JsonObject)
    .components as JsonObject[];
  assert.equal((updates[0]!.children as JsonObject).path, '/empty');
  for (const node of updates)
    snapshot.apply({
      version: '1.0',
      updateComponents: { surfaceId: 'main', components: [node] },
    });

  const depth = (count: number) => ({
    path: Array(count).fill('v').join('/'),
  });
  declaration.root = list('root', '/small');
  declaration.data = { small: [{}] };
  leaf.props.text = depth(1);
  for (const message of r.render(declaration)) snapshot.apply(message);
  leaf.props.text = depth(maxRelativeDepth + 1);
  for (let attempt = 0; attempt < 2; attempt++)
    assert.throws(() => r.render(declaration), /invalid resolved binding path/);
  leaf.props.text = depth(maxRelativeDepth);
  const accepted = r.render(declaration);
  assert.equal(accepted.length, 1);
  for (const message of accepted) snapshot.apply(message);
});

test('component scheduling revisits a prefix with no safe continuation', () => {
  const { blockedPrefixes, unrelatedTexts, relativeText } =
    fixture('snapshot').templateComponentOrdering;
  const { declaration } = fixture('basic');
  const invalid = { ['あ'.repeat(342)]: null };
  const child = (prefix: string) =>
    Object.fromEntries(
      ['0', '1'].map((bit) => [
        'c' + bit,
        blockedPrefixes.includes(prefix + bit) ? invalid : [],
      ]),
    );
  declaration.data = Object.fromEntries(
    ['0', '1'].map((bit) => [
      'b' + bit,
      [{ name: bit, a0: [child(bit + '0')], a1: [child(bit + '1')] }],
    ]),
  );
  const list = (key: string, path: string, node: Declaration['root']) => ({
    key,
    component: 'List',
    props: {},
    slots: [
      {
        path: '/children',
        kind: 'template' as const,
        dataPath: path,
        nodes: [node],
      },
    ],
  });
  const tree = (n: number, addText: boolean, relative = false) =>
    list('root', '/b' + n, {
      key: 'column',
      component: 'Column',
      props: {},
      slots: [
        {
          path: '/children',
          kind: 'list',
          nodes: [
            ...Array.from(
              { length: addText && n === 0 ? 0 : unrelatedTexts },
              (_, index) => ({
                key: 'text' + index,
                component: 'Text',
                props: { text: relative ? relativeText : String(n) },
              }),
            ),
            list(
              'a',
              'a' + n,
              list('c', 'c' + n, {
                key: 'leaf',
                component: 'Text',
                props: { text: 'row' },
              }),
            ),
          ],
        },
      ],
    });
  for (const [addText, relative] of [
    [false, false],
    [true, false],
    [false, true],
  ] as const) {
    const r = new Reconciler([], '1.0');
    const snapshot = new A2uiSnapshot();
    declaration.root = tree(0, addText);
    for (const message of r.render(declaration)) snapshot.apply(message);
    declaration.root = tree(1, addText, relative);
    const [batch] = r.render(declaration);
    const updates = (batch!.updateComponents as JsonObject)
      .components as JsonObject[];
    assert.deepEqual(
      updates
        .filter((node) => node.component === 'List')
        .map((node) => (node.children as JsonObject).path),
      ['a1', 'c1', '/b1'],
    );
    assert.equal(
      updates.filter((node) => node.component === 'Text').length,
      unrelatedTexts,
    );
    for (const node of updates)
      snapshot.apply({
        version: '1.0',
        updateComponents: { surfaceId: 'main', components: [node] },
      });
    assert.deepEqual(r.render(declaration), []);
  }
});

test('1.0 snapshot replay, atomic rejection and generation reuse', () => {
  const { messages, expectedData, contextMap, mergedChecks } =
    fixture('snapshot');
  const snapshot = new A2uiSnapshot();
  for (const message of messages) snapshot.apply(message);
  snapshot.apply(contextMap);
  snapshot.apply(mergedChecks);
  const replay = snapshot.messages();
  assert.deepEqual(replay[2]!.updateDataModel, {
    surfaceId: 'main',
    path: '/',
    value: expectedData,
  });
  const custom = new A2uiSnapshot();
  const checks = fixture('snapshot').customChecks;
  custom.apply(checks.valid);
  const before = custom.messages();
  for (const message of checks.invalid) {
    assert.throws(() => custom.apply(message), JSON.stringify(message));
    assert.deepEqual(custom.messages(), before);
  }
  for (const node of fixture('snapshot').invalidComponents) {
    assert.throws(
      () =>
        snapshot.apply({
          version: '1.0',
          updateComponents: { surfaceId: 'main', components: [node] },
        }),
      JSON.stringify(node),
    );
    assert.deepEqual(snapshot.messages(), replay);
  }
  const invalid = fixture('invalid');
  for (const message of [...invalid.schema, ...invalid.state, messages[0]]) {
    assert.throws(() => snapshot.apply(message));
    assert.deepEqual(snapshot.messages(), replay);
  }
  const corrected = invalid.state.find(
    (m: { updateComponents?: { components: { component: string }[] } }) =>
      m.updateComponents?.components[0]?.component === 'Button',
  );
  corrected.updateComponents.components[0].action.event.context.input.args.value =
    'ok';
  const accepted = new A2uiSnapshot();
  for (const message of [...replay, corrected]) accepted.apply(message);
  const restored = new A2uiSnapshot();
  for (const message of accepted.messages()) restored.apply(message);
  assert.deepEqual(restored.messages(), accepted.messages());
  const fresh = new A2uiSnapshot();
  for (const message of replay) fresh.apply(message);
  assert.deepEqual(fresh.messages(), replay);
  for (let i = 0; i < 2; i++)
    fresh.apply({ version: '1.0', deleteSurface: { surfaceId: 'main' } });
  fresh.apply({
    version: '1.0',
    createSurface: { surfaceId: 'main', catalogId: 'test' },
  });
  assert.equal(fresh.messages().length, 1);
});

test('protected array patches reject oversized indices without committing an earlier edit', () => {
  const { declaration } = fixture('basic');
  declaration.root = {
    key: 'root',
    component: 'TextField',
    props: { label: 'Name', value: { path: '/rows/0/name' } },
  };
  const rows = [{ name: 'Alice' }, ...Array(10001).fill(0)];
  declaration.data = { rows };
  const r = new Reconciler([], '1.0');
  const client = new A2uiSnapshot();
  for (const m of r.render(declaration)) client.apply(m);
  rows[10000] = rows[10001] = 1;
  assert.throws(() => r.render(declaration));
  assert.throws(() => r.render(declaration));
  rows[10001] = 0;
  const changes = r.render(declaration);
  assert.deepEqual(changes, [
    {
      version: '1.0',
      updateDataModel: { surfaceId: 'main', path: '/rows/10000', value: 1 },
    },
  ]);
  client.apply(changes[0]!);
});

test('1.0 data updates include explicit deletion and replace arrays', () => {
  for (const {
    catalogId,
    before,
    beforeSync,
    initialMessages,
    edit,
    rejected,
    confirmed,
    after,
    messages,
    expectedInputs,
    binding,
    root,
    viaRoot,
    afterRoot,
    locals,
    expectedKey = 'inputs',
  } of fixture('data-model')) {
    const { declaration } = fixture('basic');
    if (catalogId) declaration.catalogId = catalogId;
    const r = new Reconciler([], '1.0');
    if (binding)
      declaration.root = {
        key: 'root',
        component: 'TextField',
        props: { label: 'Input', value: { path: binding } },
      };
    if (locals) declaration.locals = locals;
    if (root) declaration.root = root;
    const initial = r.render({ ...declaration, data: before });
    if (initialMessages) assert.deepEqual(initial, initialMessages);
    const client = new A2uiSnapshot();
    if (edit) {
      for (const message of initial) client.apply(message);
      for (const message of Array.isArray(edit) ? edit : [edit])
        client.apply(message);
      const invalid = {
        ...declaration,
        root: afterRoot ?? declaration.root,
        data: rejected,
      };
      if (beforeSync) {
        const synced = new Reconciler([], '1.0');
        synced.render({ ...declaration, data: beforeSync });
        synced.syncData('main', before);
        assert.throws(() => synced.render(invalid));
      }
      assert.throws(() => r.render(invalid));
      assert.deepEqual(r.render({ ...declaration, data: before }), []);
      if (viaRoot) {
        const intermediate = { ...declaration, root: viaRoot, data: before };
        for (const message of r.render(intermediate)) client.apply(message);
        assert.throws(() => r.render(invalid));
        assert.deepEqual(r.render(intermediate), []);
      }
    }
    if (afterRoot) declaration.root = afterRoot;
    const changes = r.render({ ...declaration, data: after });
    assert.deepEqual(changes, messages);
    if (edit) {
      if (afterRoot) {
        const unsafe = { ...declaration, data: rejected };
        assert.throws(() => r.render(unsafe));
        assert.deepEqual(r.render({ ...declaration, data: after }), []);
        assert.throws(() => r.render(unsafe));
      }
      for (const message of changes) client.apply(message);
      const update = client.messages()[2]!.updateDataModel as {
        value: Record<string, JsonValue>;
      };
      assert.deepEqual(
        expectedKey === null ? update.value : update.value[expectedKey],
        expectedInputs,
      );
      if (confirmed) {
        for (const message of r.render({ ...declaration, data: confirmed }))
          client.apply(message);
        const model = client.messages()[2]!.updateDataModel as {
          value: Record<string, JsonValue>;
        };
        assert.deepEqual(model.value.profile, confirmed.profile);
      }
    }
  }
});

test('1.0 reconciles array holes like explicit nulls at every index', () => {
  const { declaration } = fixture('basic');
  declaration.root = {
    key: 'root',
    component: 'TextField',
    props: { label: 'Name', value: { path: '/rows/1/name' } },
  };
  const row = { name: 'a', n: 1 };
  const sparse: JsonValue[] = [];
  sparse[1] = row;
  for (const changeSibling of [false, true]) {
    const r = new Reconciler([], '1.0');
    const render = (rows: JsonValue[]) =>
      r.render({ ...declaration, data: { rows } });
    render(sparse);
    assert.deepEqual(render([null, row]), []);
    assert.deepEqual(render(sparse), []);
    const filled = [{ name: 'b' }, { ...row, n: changeSibling ? 2 : 1 }];
    const patch = (path: string, value: JsonValue) => ({
      version: '1.0',
      updateDataModel: { surfaceId: 'main', path, value },
    });
    assert.deepEqual(render(filled), [
      patch('/rows/0', filled[0]!),
      ...(changeSibling ? [patch('/rows/1/n', 2)] : []),
    ]);
    assert.deepEqual(render(filled), []);
  }

  // A write through a nested array splits that column into indexed cells.
  declaration.root = {
    key: 'root',
    component: 'Column',
    props: {},
    slots: [
      {
        kind: 'list',
        path: '/children',
        nodes: ['/rows/0/name', '/rows/3/v/0/name'].map((path, i) => ({
          key: 'name' + i,
          component: 'TextField',
          props: { label: 'Name', value: { path } },
        })),
      },
    ],
  };
  for (const v of [Array(1), [null]]) {
    const r = new Reconciler([], '1.0');
    const render = (a: number) =>
      r.render({
        ...declaration,
        data: {
          rows: [
            { n: 1 + a, v },
            { n: a, v: [null] },
            { n: 2 + a, v },
            { n: 5, v: [{ a }] },
          ],
        },
      });
    render(0);
    assert.deepEqual(
      render(1).map((m) => (m.updateDataModel as JsonObject).path),
      ['/rows/2/n', '/rows/0/n', '/rows/1/n', '/rows/3/v/0/a'],
    );
  }
});

test('1.0 only charges newly allocated array gaps', () => {
  const s = new A2uiSnapshot();
  let data: JsonValue = 1;
  for (let i = 0; i < 11; i++) data = [...Array(10000).fill(null), data];
  const createSurface = {
    surfaceId: 's',
    catalogId: 'test',
    dataModel: { rows: data },
  };
  assert.throws(() =>
    s.apply({
      version: '1.0',
      createSurface: { ...createSurface, metadata: { extensions: [] } },
    }),
  );
  s.apply({ version: '1.0', createSurface });
  const patch = (key: string) =>
    s.apply({
      version: '1.0',
      updateDataModel: {
        surfaceId: 's',
        path: '/' + key + '/10000'.repeat(11),
        value: 2,
      },
    });
  patch('rows');
  assert.throws(() => patch('missing'));
});

test('rejected custom component names do not commit sibling data', () => {
  const { declaration } = fixture('basic');
  const r = new Reconciler([], '1.0');
  declaration.catalogId = 'urn:test';
  declaration.root = { key: 'root', component: 'Panel', props: {} };
  declaration.data = { z: 0 };
  r.render(declaration);
  declaration.data.z = 1;
  for (const name of ['Surface', 'bad-name']) {
    declaration.root.component = name;
    assert.throws(() => r.render(declaration));
  }
  declaration.root.component = 'Panel';
  assert.deepEqual(r.render(declaration), [
    {
      version: '1.0',
      updateDataModel: {
        surfaceId: declaration.surfaceId,
        path: '/z',
        value: 1,
      },
    },
  ]);
});

test('1.0 retries sibling changes after an invalid reset', () => {
  const { declaration } = fixture('basic');
  const r = new Reconciler([], '1.0');
  r.render(declaration);
  declaration.data.n = 1;
  const long = 'a'.repeat(1025);
  declaration.locals[long] = { initial: 1 };
  assert.throws(() => r.render(declaration));
  delete declaration.locals[long];
  assert.deepEqual(r.render(declaration), [
    {
      version: '1.0',
      updateDataModel: { surfaceId: 'main', path: '/n', value: 1 },
    },
  ]);
});

test('snapshot retains only current surface and component metadata', () => {
  const { messages, replay } = fixture('snapshot').generations;
  const snapshot = new A2uiSnapshot();
  for (const message of messages) snapshot.apply(message);
  assert.deepEqual(snapshot.messages(), replay);
});

test('model rows are independent JSON values even for shared inputs', () => {
  for (const inline of [true, false]) {
    const row = { n: 1 };
    const dataModel = { rows: [row, row] };
    const snapshot = new A2uiSnapshot();
    snapshot.apply({
      version: '1.0',
      createSurface: {
        surfaceId: 's',
        catalogId: 'test',
        ...(inline ? { dataModel } : {}),
      },
    });
    if (!inline)
      snapshot.apply({
        version: '1.0',
        updateDataModel: { surfaceId: 's', path: '/', value: dataModel },
      });
    snapshot.apply({
      version: '1.0',
      updateDataModel: { surfaceId: 's', path: '/rows/0/n', value: 2 },
    });
    assert.deepEqual(snapshot.messages().at(-1), {
      version: '1.0',
      updateDataModel: {
        surfaceId: 's',
        path: '/',
        value: { rows: [{ n: 2 }, { n: 1 }] },
      },
    });
  }
});

test('inline and incremental values leave room for their replay envelopes', () => {
  function nested(depth: number) {
    let value: JsonValue = 1;
    while (depth-- > 0) value = { a: value };
    return value;
  }
  for (const component of [false, true]) {
    const limit = component ? 122 : 124;
    for (const inline of [true, false]) {
      const snapshot = new A2uiSnapshot();
      const create = { surfaceId: 's', catalogId: 'custom' };
      if (!inline) snapshot.apply({ version: '1.0', createSurface: create });
      const apply = (depth: number) => {
        const body: Record<string, JsonValue> = component
          ? {
              components: [
                { id: 'root', component: 'Panel', payload: nested(depth) },
              ],
            }
          : inline
            ? { dataModel: nested(depth) }
            : { path: '/a'.repeat(depth), value: 1 };
        if (inline)
          snapshot.apply({
            version: '1.0',
            createSurface: { ...create, ...body },
          });
        else if (component)
          snapshot.apply({
            version: '1.0',
            updateComponents: { surfaceId: 's', ...body },
          });
        else
          snapshot.apply({
            version: '1.0',
            updateDataModel: { surfaceId: 's', ...body },
          });
      };
      const before = snapshot.messages();
      assert.throws(() => apply(limit + 1), /depth/);
      assert.deepEqual(snapshot.messages(), before);
      apply(limit);
      assert.equal(snapshot.messages().length, 2);
    }
  }
});

test('custom catalog static fields survive replay verbatim', () => {
  const snapshot = new A2uiSnapshot();
  const components = [
    {
      component: 'Inspector',
      id: 'root',
      catalogId: 'other',
      payload: { '@call': 'marker', catalogId: 'other' },
    },
  ];
  snapshot.apply({
    version: '1.0',
    createSurface: { surfaceId: 's', catalogId: 'custom', components },
  });
  assert.deepEqual(snapshot.messages()[1], {
    version: '1.0',
    updateComponents: { surfaceId: 's', components },
  });
});

test('1.0 client timestamps match Gateway acceptance', () => {
  const [frame] = fixture('actions');
  for (const { value, valid } of fixture('invalid').timestamps) {
    frame.action.timestamp = value;
    assert.equal(isV1Client(frame), valid);
  }
});

test('1.0 treats undefined optional properties as omitted without accepting null', () => {
  const build = (explicit: boolean) => {
    const ui = new UI('main', BASIC_CATALOG);
    ui.choicePicker('size', {
      options: [{ label: 'S', value: 's' }],
      ...(explicit ? { filterable: undefined } : {}),
      checks: [
        {
          condition: { path: '/allowed' },
          ...(explicit ? { message: undefined } : {}),
        },
      ],
    });
    return ui.build();
  };
  const reconciler = new Reconciler([], '1.0');
  assert.deepEqual(
    reconciler.render(build(true)),
    new Reconciler([], '1.0').render(build(false)),
  );
  assert.deepEqual(reconciler.render(build(false)), []);
  const bad = build(false);
  const props = bad.root.slots![0]!.nodes[0]!.props;
  props.filterable = null;
  assert.throws(() => reconciler.render(bad), /invalid boolean/);
  delete props.filterable;
  props.checks = [{ condition: { path: '/allowed' }, message: null }];
  assert.throws(() => reconciler.render(bad), /invalid check/);
});

test('only adopted Basic defaults are validated', () => {
  const ui = new UI('main', BASIC_CATALOG);
  const value = JSON.parse('"oops"');
  assert.throws(
    () => ui.slider('qty', 0, 10, { default: value }),
    /invalid Slider value/,
  );
});
test('raw custom button actions stay literal with a helper-like key', () => {
  const { declaration, literalButton: root } = fixture('basic');
  const messages = new Reconciler([], '1.0').render(
    { ...declaration, root, catalogId: 'urn:custom' },
    [
      ['Button', 'action', 'literal'],
      ['Button', 'child', 'child'],
    ],
  );
  const update = messages[1]!.updateComponents as {
    components: Record<string, JsonValue>[];
  };
  assert.deepEqual(update.components.at(-1)!.action, root.props.action);
});
test('slot masking only updates one occurrence of a shared tab', () => {
  const { declaration } = fixture('basic');
  const tab = { title: 'Tab', child: 'a' };
  const root = {
    key: 'root',
    component: 'Tabs',
    props: { tabs: [tab, tab] },
    slots: [
      {
        path: '/tabs/0/child',
        kind: 'single' as const,
        nodes: [{ key: 'a', component: 'Text', props: { text: 'A' } }],
      },
    ],
  };
  const messages = new Reconciler([], '1.0').render({ ...declaration, root });
  assert.deepEqual(
    (messages[1] as any).updateComponents.components.at(-1).tabs,
    [
      { title: 'Tab', child: 'x61' },
      { title: 'Tab', child: 'x61' },
    ],
  );
  assert.equal(tab.child, 'a');
});

test('previous templates cannot supply undeclared static children', () => {
  const { declaration, references } = fixture('basic');
  const r = new Reconciler([], '1.0');
  r.render({ ...declaration, root: references });
  assert.throws(
    () =>
      r.render({
        ...declaration,
        root: { key: 'root', component: 'List', props: { children: ['s'] } },
      }),
    /undefined child reference/,
  );
  assert.deepEqual(r.render({ ...declaration, root: references }), []);
});

test('reject combined path and value depth before committing siblings', () => {
  const { declaration } = fixture('basic');
  const r = new Reconciler([], '1.0');
  r.render({ ...declaration, data: { z: 0 } });
  let deep: JsonValue = 0;
  for (let i = 0; i < 124; i++) deep = { child: deep };
  assert.throws(
    () => r.render({ ...declaration, data: { a: deep, z: 1 } }),
    /depth/,
  );
  assert.deepEqual(
    r
      .render({ ...declaration, data: { a: 1, z: 1 } })
      .map((m) => m.updateDataModel),
    [
      { surfaceId: 'main', path: '/a', value: 1 },
      { surfaceId: 'main', path: '/z', value: 1 },
    ],
  );
});

test('create and update admit a valid common-field control', () => {
  const tested = new Set<string>();
  for (const message of fixture('invalid').state) {
    const body = message.createSurface ?? message.updateComponents;
    const node = body?.components?.[1];
    if (node?.component !== 'TextField' || node.id !== 'bad') continue;
    const kind = message.createSurface ? 'create' : 'update';
    if (tested.has(kind)) continue;
    tested.add(kind);
    const snapshot = new A2uiSnapshot();
    snapshot.apply(fixture('snapshot').messages[0]);
    body.components[1] = {
      id: node.id,
      component: 'TextField',
      label: node.label,
      value: '',
      '@accessibility': { hidden: false },
      '@checks': [{ condition: { '@path': '/enabled' } }],
    };
    snapshot.apply(message);
  }
  assert.deepEqual(tested, new Set(['create', 'update']));
});

test('generated Action calls protect arguments after the editor closes', () => {
  const { declaration, customAction: action } = fixture('basic');
  declaration.catalogId = 'urn:test:form';
  const r = new Reconciler([], '1.0');
  const render = (root: Declaration['root'], data: Declaration['data']) =>
    r.render({ ...declaration, root, data }, [
      ['Form', 'value', 'expression'],
      ['Form', 'summary.functionCall', 'expression'],
      ['Form', 'summary.event.userMessage', 'expression'],
      ['Form', 'onSave', 'literal'],
      ['Form', 'onSave.functionCall', 'expression'],
      ['Form', 'onSave.event', 'literal'],
      ['Form', 'onSave.event.userMessage', 'expression'],
      ['Form', 'onSave.event.context', 'fields'],
    ]);
  render(action.editor, action.before);
  assert.throws(() => render(action.checkRead, action.rejected));
  assert.throws(() => render(action.labelRead, action.rejected));
  assert.throws(() => render(action.confirmMessage, action.rejected));
  assert.throws(() => render(action.confirm, action.rejected));
  assert.deepEqual(render(action.confirm, action.after), action.messages);
  assert.throws(() => render(action.confirm, action.rejected));
  render(action.display, action.rejected);
});

test('drafts survive loading screens and each intermediate row update', () => {
  const cases = fixture('draft-delivery');
  const independent = new Reconciler([], '1.0');
  const replay = new A2uiSnapshot();
  for (const [a, z] of [
    [50, 120],
    [120, 50],
  ] as const) {
    for (const message of independent.render({
      ...fixture('basic').declaration,
      root: cases.independentLists,
      data: {
        page: { query: '', a: Array(a).fill(null), z: Array(z).fill(null) },
      },
    }))
      replay.apply(message);
  }
  for (const { value, valid } of cases.rowIds) {
    const declaration = fixture('basic').declaration;
    declaration.data = { rows: [{ id: value }] };
    const render = () => new Reconciler([], '1.0').render(declaration);
    if (valid) render();
    else assert.throws(render, /integer row ID/);
  }
  const rejects = (reason: string) => (error: unknown) =>
    error instanceof DeclarationError && error.message === reason;
  const data = fixture('data-model');
  const source = (name: string) =>
    data.find((item: { name: string }) => item.name === name);
  const patches = (messages: ReturnType<Reconciler['render']>) =>
    messages.flatMap((m) => {
      const p = m.updateDataModel as
        { path: string; value: JsonValue } | undefined;
      return p ? [[p.path, p.value]] : [];
    });
  const input = cases.inputNamedId;
  const inputRuntime = new Reconciler([], '1.0');
  const form = { ...fixture('basic').declaration, data: input.before };
  inputRuntime.render(form);
  inputRuntime.syncData(form.surfaceId, input.client);
  assert.deepEqual(patches(inputRuntime.render(form)), input.patches);
  const maps = cases.mapIdChanges;
  const views = readFixture('draft-views');
  const prospective = new Reconciler([], '1.0');
  prospective.render({
    ...form,
    root: maps.prospectiveWriter,
    data: maps.prospectiveBefore,
  });
  const prospect = {
    ...form,
    root: maps.prospectiveRoot,
    data: maps.prospectiveAfter,
  };
  assert.ok(prospective.render(prospect).length);
  prospective.syncData(prospect.surfaceId, maps.prospectiveConfirmed);
  assert.deepEqual(patches(prospective.render(prospect)), [['/n', 0]]);
  const vacancies = cases.rowVacancies;
  const root = cases.views.absolute.root;
  for (const hidden of [false, true]) {
    const reconciler = new Reconciler([], '1.0');
    const before = { ...form, root, data: vacancies.named };
    reconciler.render(before);
    const target = hidden ? { ...before, root: views.loadingText } : before;
    if (hidden) reconciler.render(target);
    assert.deepEqual(
      patches(reconciler.render({ ...target, data: vacancies.namedFilled })),
      [
        ['/rows/A/id', 'A'],
        ['/rows/A/caption', 'note'],
      ],
    );
  }

  const standalone = new Reconciler([], '1.0');
  const oldField = {
    ...form,
    root: vacancies.standaloneWriter,
    data: vacancies.named,
  };
  standalone.render(oldField);
  assert.throws(
    () =>
      standalone.render({
        ...oldField,
        root: vacancies.namedWriter,
        data: vacancies.namedFilled,
      }),
    /edited row identity changed/,
  );
  assert.deepEqual(standalone.render(oldField), []);
  const history = vacancies.retainedMapHistory;
  const screen = ([root, data]: [string, string]) => ({
    ...form,
    root: vacancies[root],
    data: vacancies[data],
  });
  for (const step of history.history) standalone.render(screen(step));
  assert.throws(
    () => standalone.render(screen(history.next)),
    rejects(history.error),
  );
  assert.throws(
    () => standalone.render(screen(history.display)),
    rejects(history.error),
  );
  assert.throws(
    () => standalone.render(screen(history.label)),
    rejects(history.error),
  );
  assert.deepEqual(standalone.render(screen(history.history.at(-1))), []);
  standalone.render(screen(history.static));
  for (const unsafe of [true, false]) {
    const runtime = new Reconciler([], '1.0');
    const before = {
      ...form,
      root: cases.views.nested.root,
      data: unsafe
        ? vacancies.nestedNamedBefore
        : vacancies.nestedNamedSafeBefore,
    };
    const after = {
      ...before,
      data: unsafe
        ? vacancies.nestedNamedUnsafe
        : vacancies.nestedNamedSafeAfter,
    };
    runtime.render(before);
    if (unsafe) {
      assert.throws(
        () => runtime.render(after),
        /ambiguous intermediate array rows/,
      );
      assert.deepEqual(runtime.render(before), []);
    } else
      assert.deepEqual(patches(runtime.render(after)), [
        ['/rows/0/items/A/id', 'A'],
        ['/rows/0/items/A/caption', 'note'],
      ]);
  }

  for (const synchronized of [false, true]) {
    const reconciler = new Reconciler([], '1.0');
    const before = { ...form, root, data: vacancies.array };
    reconciler.render(before);
    const hidden = { ...before, root: views.loadingText };
    reconciler.render(hidden);
    const filled = { ...hidden, data: vacancies.arrayFilled };
    if (synchronized) reconciler.syncData(filled.surfaceId, filled.data);
    else reconciler.render(filled);
    assert.ok(
      reconciler.render({ ...filled, data: vacancies.arrayReplaced }).length,
    );
  }

  const switched = new Reconciler([], '1.0');
  const writer = {
    ...form,
    root: maps.prospectiveWriter,
    data: maps.prospectiveBefore,
  };
  switched.render(writer);
  assert.throws(
    () => switched.render({ ...prospect, data: vacancies.collectionChanged }),
    /integer row ID/,
  );
  assert.deepEqual(switched.render(writer), []);

  const parent = new Reconciler([], '1.0');
  const parentWriter = structuredClone(writer);
  parentWriter.data = vacancies.parentBefore;
  parentWriter.root.props.value.path = '/parent/rows/0/name';
  const parentView = structuredClone(prospect);
  parentView.data = parentWriter.data;
  parentView.root.slots[0].dataPath = '/parent/rows';
  parent.render(parentWriter);
  parent.render(parentView);
  parent.syncData(parentView.surfaceId, vacancies.parentConfirmed);
  assert.deepEqual(parent.render(parentView), []);

  const hiddenRuntime = new Reconciler([], '1.0');
  const mounted = { ...form, root: maps.readOnlyRoot, data: maps.hidden };
  hiddenRuntime.render(mounted);
  const hidden = { ...mounted, root: views.loadingText };
  hiddenRuntime.render(hidden);
  hiddenRuntime.syncData(hidden.surfaceId, maps.confirmed);
  assert.deepEqual(patches(hiddenRuntime.render(hidden)), [['/n', 0]]);

  const redirectRuntime = new Reconciler([], '1.0');
  const beforeRedirect = {
    ...form,
    root: views.mapWithName,
    data: maps.beforeRedirect,
  };
  redirectRuntime.render(beforeRedirect);
  const unsafe = {
    ...form,
    root: views.redirectMap,
    data: maps.unsafeRedirect,
  };
  assert.throws(() => redirectRuntime.render(unsafe), /integer row ID/);
  assert.deepEqual(redirectRuntime.render(beforeRedirect), []);
  const safe = { ...unsafe, data: maps.safeRedirect };
  assert.ok(redirectRuntime.render(safe).length);
  assert.deepEqual(redirectRuntime.render(safe), []);

  for (const c of cases.transitions) {
    const r = new Reconciler([], '1.0');
    const { root, afterRoot = root } =
      cases.views[c.source] ?? source(c.source);
    let previous = {
      ...fixture('basic').declaration,
      root,
      data: c.before,
      locals: c.locals ?? {},
    };
    r.render(previous);
    for (let i = 0; i < c.loading; i++) {
      const loading = {
        ...previous,
        root: c.viaRoot ?? {
          key: 'root',
          component: 'Text',
          props: { text: 'Loading ' + i },
        },
        data: c.via ?? c.before,
        locals: c.viaLocals ?? previous.locals,
      };
      if (c.unsafeVia) {
        assert.throws(
          () => r.render({ ...loading, data: c.unsafeVia }),
          rejects(c.error),
          c.source,
        );
        assert.deepEqual(r.render(previous), []);
      }
      previous = loading;
      const middle = patches(r.render(previous));
      if (c.loadingPatches) assert.deepEqual(middle, c.loadingPatches);
    }
    for (const step of c.steps ?? []) {
      previous = {
        ...previous,
        root: step.root,
        data: step.data ?? previous.data,
      };
      assert.deepEqual(patches(r.render(previous)), step.patches);
    }
    for (const data of c.syncs ?? []) {
      r.syncData('main', data);
      previous = { ...previous, data };
    }
    if (c.unsafe) {
      assert.throws(
        () =>
          r.render({
            ...previous,
            root: c.unsafeRoot ?? afterRoot,
            data: c.unsafe,
          }),
        rejects(c.error),
        c.source,
      );
      assert.deepEqual(r.render(previous), []);
    }
    assert.deepEqual(
      patches(r.render({ ...previous, root: afterRoot, data: c.retry })),
      c.patches,
      c.source,
    );
  }
  for (const c of cases.rows) {
    const r = new Reconciler([], '1.0');
    const render = (rows: JsonValue[]) =>
      r.render({
        ...fixture('basic').declaration,
        root: source('edit a sibling column').root,
        data: { rows },
      });
    render(c.before);
    if (c.patches === null) {
      assert.throws(() => render(c.after), rejects(c.error));
      assert.deepEqual(render(c.before), []);
    } else assert.deepEqual(patches(render(c.after)), c.patches);
  }
});
