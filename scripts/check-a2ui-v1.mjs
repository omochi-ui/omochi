import { validCheckPattern } from '../packages/core/src/validation-pattern.ts';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import Ajv from 'ajv/dist/2020.js';

import addFormats from 'ajv-formats';

import {
  isActionTimestamp,
  isCalendarDate,
  isClockTime,
  isDateTime,
} from '../packages/core/src/clock-format.ts';

const checkout = process.argv[2];
assert(checkout, 'pass the pinned upstream checkout as an argument');
function validator(dateTime) {
  const ajv = new Ajv({ strict: false, allErrors: true });
  addFormats(ajv);
  ajv.addFormat('date', isCalendarDate);
  ajv.addFormat('time', isClockTime);
  ajv.addFormat('date-time', dateTime);
  return ajv;
}
// Use the replay formats for Basic fields and the action timestamp format
// for inbound messages. Both schemas call the format date-time.
const ajv = validator(isDateTime);
const clientAjv = validator(isActionTimestamp);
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
  clientAjv.addSchema(schema);
}
const catalog = schemas.get('catalog.json');
const common = schemas.get('common_types.json');
// Only these argument sites coerce resolved text to a number. Leave the
// wire schemas unchanged so string literals still fail validation.
const numericTextSites = new Set([
  ...['numeric', 'formatNumber', 'formatCurrency', 'pluralize'].map(
    (name) => catalog.functions[name].properties.args.properties.value,
  ),
  common.$defs.IndexSystemFunction.properties.args.properties.offset,
]);
ajv.addSchema(common, new URL('common_types.json', catalog.$id).href);
const outbound = ajv.getSchema(schemas.get('agent_to_renderer.json').$id);
const inbound = clientAjv.getSchema(schemas.get('renderer_to_agent.json').$id);
const functionCall = ajv.getSchema(common.$id + '#/$defs/FunctionCall');
const dataBinding = ajv.getSchema(common.$id + '#/$defs/DataBinding');
// Close the combined object, so properties evaluated by either schema
// (including Checkable in allOf) are accepted without a separate name list.
const components = new Map(
  Object.keys(catalog.components).map((name) => [
    name,
    ajv.compile({
      allOf: [
        { $ref: common.$id + '#/$defs/ComponentCommon' },
        { $ref: catalog.$id + '#/components/' + name },
      ],
      unevaluatedProperties: false,
    }),
  ]),
);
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
for (const { before, path = '/groups', after, expected } of fixture(
  'template-owners',
)) {
  validateDraftUpdate({ path: '/groups', value: before });
  validateDraftUpdate({ path, value: after });
  assert(['initial', 'draft'].includes(expected));
}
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
const transitions = delivery.transitions.flatMap((item) => [
  item,
  ...(item.steps ?? []),
]);
for (const sample of [
  ...models,
  ...transitions,
  ...Object.values(delivery.views),
])
  for (const key of ['root', 'viaRoot', 'afterRoot', 'unsafeRoot'])
    if (typeof sample[key] === 'string') used.add(sample[key]);
assert.deepEqual(
  used,
  new Set(Object.keys(views)),
  'missing or unused draft view',
);
for (const { patches, loadingPatches } of [...transitions, ...delivery.rows])
  for (const [path, value] of [...(loadingPatches ?? []), ...(patches ?? [])])
    validateDraftUpdate({ path, value });
const basic = fixture('basic');
const snapshot = fixture('snapshot');
for (const message of [
  ...[
    basic.expectedReferences,
    basic.voidAction.expected,
    ...fixture('catalog').map(({ expected }) => expected),
  ].map((expected) => ({
    version: '1.0',
    updateComponents: { surfaceId: 'main', components: expected },
  })),
  ...JSON.parse(readFileSync('spec/fixtures/native-renderer-1.0.json', 'utf8'))
    .initial,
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
  const nodes =
    (message.createSurface ?? message.updateComponents)?.components ?? [];
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const ordinary = new Set(['root']);
  for (const id of ordinary) {
    const node = byId.get(id);
    if (!node) continue;
    for (const child of [
      node.child,
      node.content,
      node.trigger,
      ...(Array.isArray(node.children) ? node.children : []),
      ...(Array.isArray(node.tabs) ? node.tabs.map((tab) => tab?.child) : []),
    ])
      if (typeof child === 'string') ordinary.add(child);
  }
  for (const node of nodes) {
    if (Object.hasOwn(node, '@catalogId'))
      assert.equal(node['@catalogId'], catalog.$id);
    const validate = components.get(node.component);
    assert(validate, node.component);
    assert(validate(node), ajv.errorsText(validate.errors));
    visit(node, ordinary.has(node.id), common.$defs.ComponentCommon);
    visit(node, ordinary.has(node.id), catalog.components[node.component]);
  }
}
function validateBasicAction(message) {
  assert(inbound(message), clientAjv.errorsText(inbound.errors));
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
assert(inbound(rpc), clientAjv.errorsText(inbound.errors));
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
const invalid = fixture('invalid');
for (const message of invalid.schema) assert(!outbound(message));
for (const message of invalid.inbound) assert(!inbound(message));
for (const { value, valid } of invalid.timestamps) {
  const message = {
    ...actions[0],
    action: { ...actions[0].action, timestamp: value },
  };
  assert.equal(inbound(message), valid, value);
}
const dateInput = ajv.getSchema(catalog.$id + '#/components/DateTimeInput');
const input = {
  id: 'date',
  component: 'DateTimeInput',
  value: '',
  min: '2026-01-01',
  max: '2026-12-31T23:59:59Z',
};
assert(dateInput(input), ajv.errorsText(dateInput.errors));
for (const [min, valid] of [
  ['0000-01-01', false],
  ['2026-02-29', false],
  ['2028-02-29', true],
  ['2028-02-29 01:00:00Z', true],
  ['23:59:59Z', true],
  ['23:60:00+00:01', false],
  ['23:59:60Z', false],
  ['2026-01-01T23:60:00+00:01', false],
  ['2026-01-01T23:59:60Z', false],
  ['yesterday', false],
  ['13:00:00+09', false],
  ['13:00:00+0900', false],
  ['13:00:00+09:00', true],
  ['24:59:00+01:00', false],
  ['2026-01-01T13:00:00+09', false],
  ['2026-01-01T13:00:00+09:00', true],
  ['2026-01-01T24:59:00+01:00', false],
  ['2026-01-01T23:59:00+01:00', true],
])
  assert.equal(dateInput({ ...input, min }), valid, min);
// Bounds come from the model. The renderers check the validity of the edit.
for (const { mode, valid, ...model } of fixture('datetime-limits')) {
  assert(['date', 'time', 'datetime', 'omitted', 'disabled'].includes(mode));
  assert.equal(typeof valid, 'boolean');
  assert.equal(typeof model.value, 'string');
  validateDraftUpdate({ path: '/', value: model });
}
const ids = fixture('component-ids').map((test) => test.id);
assert.equal(new Set(ids).size, ids.length);
for (const id of ids) assert.match(id, /^[a-z][a-z0-9]*$/);
const dynamic = ajv.getSchema(common.$id + '#/$defs/DynamicValue');
// Follow the pinned schemas to the expression sites. In particular, keys
// inside extensions and the names of context arguments are ordinary data.
function visit(value, root, schema, activated = false) {
  if (!schema || !value || typeof value !== 'object') return;
  const ref = schema.$ref?.split('/').pop();
  if (ref?.startsWith('Dynamic') || ref === 'FunctionCall')
    return validateCalls(
      value,
      schema,
      activated,
      activated && ref === 'FunctionCall',
      root,
    );
  if (ref === 'CheckRule')
    return validateCalls(value.condition, schema, false, false, root);
  if (ref === 'Action') activated = true;
  if (ref) return visit(value, root, common.$defs[ref], activated);
  for (const part of schema.allOf ?? schema.oneOf ?? [])
    visit(value, root, part, activated);
  for (const [key, item] of Object.entries(value))
    visit(
      item,
      root,
      schema.items ?? schema.properties?.[key] ?? schema.additionalProperties,
      activated,
    );
}

function returnTypes(schema) {
  const ref = schema?.$ref?.split('/').pop();
  // CheckRule is strict. DynamicString and DynamicBoolean coerce the
  // resolved result, even in a function argument.
  if (ref === 'CheckRule') return ['boolean', 'validationResult'];
  if (numericTextSites.has(schema)) return ['number', 'string'];
  if (
    [
      'DynamicValue',
      'FunctionCall',
      'DynamicString',
      'DynamicBoolean',
    ].includes(ref)
  )
    return;
  const variants = (common.$defs[ref] ?? schema)?.oneOf;
  if (!variants) return;
  const types = variants.flatMap((part) => part.type ?? []);
  if (types.includes('boolean')) types.push('validationResult');
  return types;
}

function validateCalls(
  value,
  schema,
  activated = false,
  actionTarget = false,
  root = false,
) {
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
    assert(!root || name !== '@index', '@index outside a template');
    if (name === 'regex' && typeof value.args?.pattern === 'string')
      assert(validCheckPattern(value.args.pattern), 'invalid regex pattern');
    const definition = validate.schema;
    assert(
      activated || !definition.requiresUserActivation,
      name + ' requires user activation',
    );
    // Activation applies to all arguments, but only the action itself
    // may omit a return value.
    assert(
      actionTarget || definition.returnType !== 'void',
      'void call in value',
    );
    const types = returnTypes(schema);
    assert(
      !types || types.includes(definition.returnType),
      'invalid return type for ' + name,
    );
    const args = definition.properties.args.properties;
    for (const [key, argument] of Object.entries(value.args ?? {}))
      validateCalls(argument, args[key], activated, false, root);
  } else {
    for (const [key, item] of Object.entries(value)) {
      assert(!/^@(?!@)/.test(key), `unescaped literal key ${key}`);
      validateCalls(item, schema?.items, activated, false, root);
    }
  }
}
const create = structuredClone(basic.initialMessages[0]);
delete create.createSurface.catalogId;
assert.throws(() => validateBasicMessage(create));
const update = structuredClone(basic.initialMessages[1]);
const text = update.updateComponents.components[0];
for (const key of ['metadata', 'checks', 'accessibility', 'catalogId']) {
  text[key] = {};
  assert.throws(() => validateBasicMessage(update), /unevaluated properties/);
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
function checkComponent(node) {
  validateBasicMessage({
    version: '1.0',
    updateComponents: {
      surfaceId: 'main',
      components: [{ id: 'root', ...node }],
    },
  });
}
const enabled = { '@path': '/enabled' };
const field = { component: 'TextField', label: 'Name', value: 'abc' };
const checked = (condition) => ({ ...field, '@checks': [{ condition }] });
const button = (action) => ({ component: 'Button', child: 'label', action });
const nested = (temperature) =>
  button({ event: { name: 'test', context: { input: { temperature } } } });
const open = { '@call': 'openUrl', args: { url: 'https://example.org/' } };
const required = (value) => ({ '@call': 'required', args: { value } });
const negate = (value) => ({ '@call': 'not', args: { value } });
const box = (value) => ({ component: 'CheckBox', label: 'OK', value });
for (const invalidCall of [
  { ...call, returnType: 'string' },
  { ...call, catalogId: 'others' },
  { ...call, args: { value: { path: '/title' } } },
]) {
  assert.throws(() => checkComponent(nested(invalidCall)));
  assert.throws(() => checkComponent({ component: 'Text', text: invalidCall }));
  checkComponent({
    ...field,
    '@metadata': { extensions: { example: invalidCall } },
  });
}
checkComponent(nested({ ...call, catalogId: catalog.$id }));
checkComponent(button({ functionCall: open }));
checkComponent(button({ functionCall: required(call) }));
for (const node of [nested(open), button({ functionCall: required(open) })])
  assert.throws(() => checkComponent(node), /void/);
checkComponent(checked(enabled));
const digits = { ...call, args: { value: '42' } };
checkComponent(
  checked({ '@call': 'numeric', args: { value: digits, min: 1 } }),
);
for (const name of ['formatNumber', 'formatCurrency']) {
  const args = {
    value: digits,
    ...(name === 'formatCurrency' && { currency: 'JPY' }),
  };
  checkComponent(checked(required({ '@call': name, args })));
  assert.throws(
    () =>
      checkComponent(
        checked(
          required({ '@call': name, args: { ...args, decimals: digits } }),
        ),
      ),
    /invalid return type for formatString/,
  );
}
checkComponent(checked(negate(required(call))));
checkComponent(box(negate(enabled)));
for (const node of [
  { ...field, validationRegexp: '^a+$' },
  { ...field, '@check': [{ condition: enabled }] },
  { component: 'List', children: ['label'], listStyle: 'ordered' },
  { component: 'Text', text: 'T', '@checks': [{ condition: enabled }] },
])
  assert.throws(() => checkComponent(node), /unevaluated properties/);
assert.throws(() => checkComponent(checked(call)), /invalid return type/);
const indexed = { component: 'Text', text: { '@call': '@index' } };
assert.throws(() => checkComponent(indexed), /outside a template/);
validateBasicMessage({
  version: '1.0',
  updateComponents: {
    surfaceId: 'main',
    components: [
      {
        id: 'root',
        component: 'List',
        children: { componentId: 'item', path: '/items' },
      },
      { id: 'item', ...indexed },
    ],
  },
});
const regex = (n) =>
  checked({ '@call': 'regex', args: { value: 'a', pattern: '🌸'.repeat(n) } });
checkComponent(regex(256));
assert.throws(() => checkComponent(regex(257)), /invalid regex pattern/);
for (const pattern of ['[', '(?<word>foo)'])
  assert.throws(
    () =>
      checkComponent(
        checked({ '@call': 'regex', args: { value: 'foo', pattern } }),
      ),
    /invalid regex pattern/,
  );
assert.throws(
  () =>
    validateBasicMessage({
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: [
          { id: 'root', component: 'Column', children: ['item'] },
          { id: 'item', ...indexed },
        ],
      },
    }),
  /outside a template/,
);
for (const node of [
  { component: 'Text', text: negate(false) },
  checked(negate(call)),
  box(call),
  checked({ '@call': 'and', args: { values: [true, call] } }),
])
  checkComponent(node);
assert.throws(
  () => checkComponent({ component: 'Slider', value: call, max: 10 }),
  /invalid return type/,
);
assert.throws(
  () => checkComponent(checked(required(open))),
  /requires user activation/,
);
for (const { expected } of fixture('expressions')) {
  validateCalls(expected);
  assert(dynamic(expected), ajv.errorsText(dynamic.errors));
}
assert.deepEqual([...remaining], []);
