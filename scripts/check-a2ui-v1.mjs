import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import Ajv from 'ajv/dist/2020.js';

import addFormats from 'ajv-formats';

const checkout = process.argv[2];
assert(checkout, 'pass the pinned upstream checkout as an argument');
const ajv = new Ajv({ strict: false, allErrors: true });
addFormats(ajv);
const schemas = new Map();
for (const entry of readFileSync('spec/a2ui-v1.sha256', 'utf8')
  .trim()
  .split('\n')) {
  const [digest, path] = entry.split('  ');
  const bytes = readFileSync(join(checkout, path));
  assert.equal(createHash('sha256').update(bytes).digest('hex'), digest, path);
  const schema = JSON.parse(bytes);
  schemas.set(path.split('/').pop(), schema);
  ajv.addSchema(schema);
}
const catalog = schemas.get('catalog.json');
const common = schemas.get('common_types.json');
ajv.addSchema(common, new URL('common_types.json', catalog.$id).href);
const outbound = ajv.getSchema(schemas.get('agent_to_renderer.json').$id);
const inbound = ajv.getSchema(schemas.get('renderer_to_agent.json').$id);
const functionCall = ajv.getSchema(common.$id + '#/$defs/FunctionCall');
const dataBinding = ajv.getSchema(common.$id + '#/$defs/DataBinding');
const dir = 'spec/fixtures/a2ui-v1';
const remaining = new Set(readdirSync(dir));
function fixture(name) {
  const file = name + '.json';
  assert(remaining.delete(file), file);
  return JSON.parse(readFileSync(join(dir, file)));
}
// Only server steps describe wire updates. Entries named edit are renderer operations.
function validateDraftUpdate(server) {
  validateBasicMessage({
    version: '1.0',
    updateDataModel: { surfaceId: 'main', ...server },
  });
}
for (const { steps } of fixture('draft-state'))
  for (const { server } of steps) if (server) validateDraftUpdate(server);
const ownership = fixture('draft-ownership');
validateBasicMessage({
  version: '1.0',
  createSurface: {
    surfaceId: 'main',
    catalogId: catalog.$id,
    ...ownership.surface,
  },
});
for (const { server } of ownership.cases) validateDraftUpdate(server);
const delivery = fixture('draft-delivery');
const models = fixture('data-model');
const views = fixture('draft-views');
const used = new Set();
for (const sample of [
  ...models,
  ...delivery.transitions,
  ...Object.values(delivery.views),
])
  for (const key of ['root', 'viaRoot', 'afterRoot', 'unsafeRoot'])
    if (typeof sample[key] === 'string') used.add(sample[key]);
assert.deepEqual(
  used,
  new Set(Object.keys(views)),
  'missing or unused draft view',
);
for (const { patches, loadingPatches } of [
  ...delivery.transitions,
  ...delivery.rows,
])
  for (const [path, value] of [...(loadingPatches ?? []), ...(patches ?? [])])
    validateDraftUpdate({ path, value });
const basic = fixture('basic');
const snapshot = fixture('snapshot');
for (const message of [
  ...fixture('catalog').map(({ expected }) => ({
    version: '1.0',
    updateComponents: { surfaceId: 'main', components: expected },
  })),
  ...basic.initialMessages,
  ...basic.afterActionMessages,
  ...snapshot.messages,
  snapshot.contextMap,
  ...snapshot.generations.messages,
  ...snapshot.generations.replay,
  ...models.flatMap((test) => [
    ...(test.initialMessages ?? []),
    ...test.messages,
  ]),
])
  validateBasicMessage(message);
function validateBasicMessage(message) {
  assert(outbound(message), ajv.errorsText(outbound.errors));
  assert(
    message.createSurface ||
      message.updateComponents ||
      message.updateDataModel ||
      message.deleteSurface,
    'expected a Surface message',
  );
  if (message.createSurface)
    assert.equal(message.createSurface.catalogId, catalog.$id);
  for (const node of (message.createSurface ?? message.updateComponents)
    ?.components ?? []) {
    for (const key of ['metadata', 'checks', 'accessibility', 'catalogId'])
      assert(!Object.hasOwn(node, key), `legacy Basic attribute ${key}`);
    if (node.component === 'TextField')
      assert(
        !Object.hasOwn(node, 'validationRegexp'),
        'legacy TextField validationRegexp',
      );
    if (node.component === 'List')
      assert(!Object.hasOwn(node, 'listStyle'), 'legacy List listStyle');
    if (Object.hasOwn(node, '@catalogId'))
      assert.equal(node['@catalogId'], catalog.$id);
    const validate = ajv.getSchema(
      catalog.$id + '#/components/' + node.component,
    );
    assert(validate(node), ajv.errorsText(validate.errors));
    validateComponentCalls(node);
  }
}
function validateBasicAction(message) {
  assert(inbound(message), ajv.errorsText(inbound.errors));
  assert(message.action, 'expected a Basic action');
  if (Object.hasOwn(message.action, 'catalogId'))
    assert.equal(message.action.catalogId, catalog.$id);
}
const actions = fixture('actions');
for (const message of actions) validateBasicAction(message);
const sample = structuredClone(actions[0]);
sample.action.catalogId = catalog.$id;
validateBasicAction(sample);
sample.action.catalogId = 'other';
assert.throws(() => validateBasicAction(sample));
const rpc = {
  version: '1.0',
  callAgentFunction: {
    surfaceId: 'main',
    functionCallId: 'test',
    callFunction: { '@call': 'example', catalogId: catalog.$id, args: {} },
  },
};
assert(inbound(rpc), ajv.errorsText(inbound.errors));
assert.throws(() => validateBasicAction(rpc), /expected a Basic action/);
for (const payload of [
  { agentFunctionResponse: { functionCallId: 'test', value: 1 } },
  { callRendererFunction: rpc.callAgentFunction },
]) {
  const message = { version: '1.0', ...payload };
  assert(outbound(message), ajv.errorsText(outbound.errors));
  assert.throws(
    () => validateBasicMessage(message),
    /expected a Surface message/,
  );
}
for (const node of [
  {
    component: 'TextField',
    label: 'T',
    value: 'abc',
    validationRegexp: '^a+$',
  },
  { component: 'List', children: ['label'], listStyle: 'ordered' },
]) {
  const message = {
    version: '1.0',
    updateComponents: {
      surfaceId: 'main',
      components: [{ id: 'root', ...node }],
    },
  };
  assert.throws(() => validateBasicMessage(message), /legacy (TextField|List)/);
}
const invalid = fixture('invalid');
for (const message of invalid.schema) assert(!outbound(message));
for (const message of invalid.inbound) assert(!inbound(message));
const dateInput = ajv.getSchema(catalog.$id + '#/components/DateTimeInput');
const input = {
  id: 'date',
  component: 'DateTimeInput',
  value: '',
  min: '2026-01-01',
  max: '2026-12-31T23:59:59Z',
};
assert(dateInput(input), ajv.errorsText(dateInput.errors));
assert(!dateInput({ ...input, min: 'yesterday' }));
const ids = fixture('component-ids').map((test) => test.id);
assert.equal(new Set(ids).size, ids.length);
for (const id of ids) assert.match(id, /^[a-z][a-z0-9]*$/);
const dynamic = ajv.getSchema(common.$id + '#/$defs/DynamicValue');
function validateCalls(value) {
  if (!value || typeof value !== 'object') return;
  if (Object.hasOwn(value, '@path')) {
    assert(dataBinding(value), ajv.errorsText(dataBinding.errors));
  } else if (Object.hasOwn(value, '@call')) {
    assert(functionCall(value), ajv.errorsText(functionCall.errors));
    if (Object.hasOwn(value, 'catalogId'))
      assert.equal(value.catalogId, catalog.$id);
    const name = value['@call'];
    const validate =
      name === '@index'
        ? ajv.getSchema(common.$id + '#/$defs/IndexSystemFunction')
        : Object.hasOwn(catalog.functions, name) &&
          ajv.getSchema(catalog.$id + '#/functions/' + name);
    assert(validate, name);
    assert(validate(value), ajv.errorsText(validate.errors));
    for (const argument of Object.values(value.args ?? {}))
      validateCalls(argument);
  } else {
    for (const [key, item] of Object.entries(value)) {
      assert(!/^@(?!@)/.test(key), `unescaped literal key ${key}`);
      validateCalls(item);
    }
  }
}
// Visit only Basic expression sites. Metadata and static properties are data.
function validateComponentCalls(node) {
  for (const field of [
    '@accessibility',
    'text',
    'url',
    'description',
    'posterUrl',
    'name',
    'label',
    'value',
    'placeholder',
    'min',
    'max',
  ])
    validateCalls(node[field]);
  if (Object.hasOwn(node, '@checks')) {
    assert(
      catalog.components[node.component]?.allOf?.some(
        (base) => base.$ref === 'common_types.json#/$defs/Checkable',
      ),
      'component does not support checks',
    );
    for (const { condition } of node['@checks']) {
      validateCalls(condition);
      if (Object.hasOwn(condition, '@call'))
        assert(
          ['boolean', 'validationResult'].includes(
            catalog.functions[condition['@call']]?.returnType,
          ),
          'invalid check return type',
        );
    }
  }
  for (const option of node.options ?? []) validateCalls(option.label);
  for (const tab of node.tabs ?? []) validateCalls(tab.title);
  validateCalls(node.action?.event?.userMessage);
  validateCalls(node.action?.functionCall);
  for (const argument of Object.values(node.action?.event?.context ?? {}))
    validateCalls(argument);
}
const create = structuredClone(basic.initialMessages[0]);
delete create.createSurface.catalogId;
assert.throws(() => validateBasicMessage(create));
const update = structuredClone(basic.initialMessages[1]);
const text = update.updateComponents.components[0];
for (const key of ['metadata', 'checks', 'accessibility', 'catalogId']) {
  text[key] = {};
  assert.throws(() => validateBasicMessage(update), /legacy Basic attribute/);
  delete text[key];
}
text['@catalogId'] = 'other';
assert.throws(() => validateBasicMessage(update));
text['@catalogId'] = catalog.$id;
text['@metadata'] = { extensions: { example: { '@path': 123 } } };
const context = update.updateComponents.components.find(
  (node) => node.component === 'Button',
).action.event.context;
context.input = { temperature: { '@path': 123 } };
assert.throws(() => validateBasicMessage(update));
context.input = { temperature: { '@type': 'hot' } };
assert.throws(() => validateBasicMessage(update), /unescaped literal key/);
context['@type'] = 'context field';
context.input = { temperature: { '@@path': 123, '@@type': 'hot' } };
validateBasicMessage(update);
create.createSurface.catalogId = catalog.$id;
create.createSurface.dataModel = { temperature: { '@path': 123 } };
validateBasicMessage(create);

const call = { '@call': 'formatString', args: { value: 'hi' } };
const nestedCall = (temperature) => ({
  action: { event: { context: { input: { temperature } } } },
});
for (const invalidCall of [
  { ...call, returnType: 'string' },
  { ...call, catalogId: 'others' },
]) {
  assert.throws(() => validateComponentCalls(nestedCall(invalidCall)));
  assert.throws(() => validateComponentCalls({ text: invalidCall }));
  validateComponentCalls({ '@metadata': invalidCall });
}
validateComponentCalls(nestedCall({ ...call, catalogId: catalog.$id }));
const legacy = { '@call': 'formatString', args: { value: { path: '/title' } } };
assert.throws(() => validateComponentCalls({ text: legacy }));
validateComponentCalls({ '@metadata': legacy, value: { '@call': '@index' } });
function checkedMessage(node, condition) {
  return {
    version: '1.0',
    updateComponents: {
      surfaceId: 'main',
      components: [{ id: 'root', ...node, '@checks': [{ condition }] }],
    },
  };
}
const enabled = { '@path': '/enabled' };
const field = { component: 'TextField', label: 'Name', value: 'abc' };
validateBasicMessage(checkedMessage(field, enabled));
assert.throws(
  () =>
    validateBasicMessage(
      checkedMessage({ component: 'Text', text: 'T' }, enabled),
    ),
  /does not support checks/,
);
assert.throws(
  () => validateBasicMessage(checkedMessage(field, call)),
  /invalid check return type/,
);
for (const { expected } of fixture('expressions')) {
  validateCalls(expected);
  assert(dynamic(expected), ajv.errorsText(dynamic.errors));
}
assert.deepEqual([...remaining], []);
