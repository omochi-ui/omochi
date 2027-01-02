import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from '@omochi-ui/core/testing';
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
  const r = new Reconciler([], '1.0');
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
