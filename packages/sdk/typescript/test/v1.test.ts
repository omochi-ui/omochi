import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from '@omochi-ui/core/testing';
import { UI, BASIC_CATALOG } from '../src/index.js';
import { Reconciler } from '../src/reconcile.js';
import { componentId, expression } from '../src/v1.js';
import type { Declaration, JsonValue } from '../src/types.js';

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
  const messages = new Reconciler([], '1.0').render(declaration, [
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
  ]);
  const update = messages[1]!.updateComponents as { components: JsonValue[] };
  assert.deepEqual(update.components[1], custom.expected);
});

test('custom templates keep @index in arguments and void calls in actions', () => {
  const { declaration, customTemplate } = fixture('basic');
  declaration.catalogId = 'urn:test:catalog';
  declaration.root = customTemplate.root;
  const reconciler = new Reconciler([], '1.0');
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
  const r = new Reconciler([], '1.0');
  assert.deepEqual(r.render(declaration), initialMessages);
  for (const patch of fixture('invalid').declarations) {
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
  for (const { root, expected } of [
    ...fixture('catalog'),
    fixture('basic').voidAction,
  ]) {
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
