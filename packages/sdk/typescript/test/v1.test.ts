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

function fixture(name: string) {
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
      ['Badge', 'panels.*.child', 'child'],
      ['Badge', 'panels.*.title', 'expression'],
      ['Badge', 'action.event.context', 'fields'],
      ['Badge', 'children', 'children'],
      ['Badge', 'dynamic', 'expression'],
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
