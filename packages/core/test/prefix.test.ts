import assert from 'node:assert/strict';
import { test } from '../src/testing.js';

import {
  isValidServiceId,
  isValidChannelId,
  isValidNodeId,
  joinRouteId,
  joinSurfaceId,
  prefixClientMessage,
  prefixServerMessage,
  readdressServerMessage,
  routeClientMessage,
  splitRouteId,
  splitSurfaceId,
} from '../src/index.js';

const NODE_A = 'a'.repeat(64);
const NODE_B = 'b'.repeat(64);

test('v4 channel validators accept exact EndpointIds and reject legacy or ambiguous routes', () => {
  assert.equal(isValidNodeId(NODE_A), true);
  for (const id of [
    'a'.repeat(16),
    'A'.repeat(64),
    'g'.repeat(64),
    'a'.repeat(63),
    'a'.repeat(65),
  ]) {
    assert.equal(isValidNodeId(id), false);
    assert.equal(isValidChannelId(`${id}~app`), false);
  }
  assert.equal(isValidChannelId(`${NODE_A}~${'s'.repeat(64)}`), true);
  for (const channel of [
    '.',
    '..',
    `${NODE_A}~.`,
    `${NODE_A}~..`,
    'a~b',
    '~app',
    `${NODE_A}~~app`,
  ])
    assert.equal(isValidChannelId(channel), false);
  assert.equal(splitSurfaceId('app/ '), null);
  assert.equal(splitSurfaceId(`app/${'x'.repeat(4097)}`), null);
});

test('rejects service ids that would escape or collapse the service directory', () => {
  assert.equal(isValidServiceId('mic'), true);
  assert.equal(isValidServiceId('a.b_c-1'), true);
  assert.equal(isValidServiceId('.'), false);
  assert.equal(isValidServiceId('..'), false);
  assert.equal(isValidServiceId(''), false);
  assert.equal(isValidServiceId('a/b'), false);
  assert.equal(isValidServiceId('a b'), false);
  // A `~` in a service id would make the node/service split ambiguous.
  assert.equal(isValidServiceId('a~b'), false);
  assert.equal(isValidServiceId('x'.repeat(65)), false);
});

test('splits on the first separator so backend surface ids may contain slashes', () => {
  assert.deepEqual(splitSurfaceId('mic/main'), {
    channelId: 'mic',
    surfaceId: 'main',
  });
  assert.deepEqual(splitSurfaceId('mic/a/b'), {
    channelId: 'mic',
    surfaceId: 'a/b',
  });
  assert.deepEqual(splitSurfaceId(`${NODE_A}~mic/a/b`), {
    channelId: `${NODE_A}~mic`,
    surfaceId: 'a/b',
  });
  assert.equal(
    joinSurfaceId(joinRouteId(NODE_A, 'mic'), 'a/b'),
    `${NODE_A}~mic/a/b`,
  );
  assert.equal(splitSurfaceId('main'), null);
  assert.equal(splitSurfaceId('/main'), null);
  assert.equal(splitSurfaceId('mic/'), null);
  assert.equal(splitSurfaceId('../main'), null);
  assert.equal(joinSurfaceId('mic', 'a/b'), 'mic/a/b');
});

test('prefixes every server surface id and leaves surface-local fields alone', () => {
  assert.deepEqual(
    prefixServerMessage('mic', {
      version: '1.0',
      createSurface: {
        surfaceId: 'main',
        catalogId: 'test',
        sendDataModel: true,
      },
    }),
    {
      version: '1.0',
      createSurface: {
        surfaceId: 'mic/main',
        catalogId: 'test',
        sendDataModel: true,
      },
    },
  );
  assert.deepEqual(
    prefixServerMessage('mic', {
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: [{ id: 'root', component: 'Text' }],
      },
    }),
    {
      version: '1.0',
      updateComponents: {
        surfaceId: 'mic/main',
        components: [{ id: 'root', component: 'Text' }],
      },
    },
  );
  assert.deepEqual(
    prefixServerMessage('mic', {
      version: '1.0',
      updateDataModel: {
        surfaceId: 'main',
        path: '/$local/form/temperature',
        value: 20,
      },
    }),
    {
      version: '1.0',
      updateDataModel: {
        surfaceId: 'mic/main',
        path: '/$local/form/temperature',
        value: 20,
      },
    },
  );
  assert.deepEqual(
    prefixServerMessage(joinRouteId(NODE_A, 'mic'), {
      version: '1.0',
      deleteSurface: { surfaceId: 'main' },
    }),
    { version: '1.0', deleteSurface: { surfaceId: `${NODE_A}~mic/main` } },
  );
});

const event = (surfaceId: string) => ({
  version: '1.0',
  action: {
    surfaceId,
    name: 'run',
    timestamp: '2026-08-12T00:00:00.000Z',
    sourceComponentId: 'root',
    context: { input: 1 },
  },
});
test('routes only an explicit action context', () => {
  assert.deepEqual(routeClientMessage(event('beta/main')), {
    channelId: 'beta',
    message: event('main'),
  });
  assert.equal(
    routeClientMessage({ ...event('beta/main'), version: 'v0.9' }),
    null,
  );
});
test('routes client error messages, which also carry a surface id', () => {
  assert.deepEqual(
    routeClientMessage({
      version: '1.0',
      error: {
        code: 'VALIDATION_FAILED',
        surfaceId: 'mic/main',
        path: '/x',
        message: 'bad',
      },
    }),
    {
      channelId: 'mic',
      message: {
        version: '1.0',
        error: {
          code: 'VALIDATION_FAILED',
          surfaceId: 'main',
          path: '/x',
          message: 'bad',
        },
      },
    },
  );
});

test('refuses messages that carry no routable surface id', () => {
  assert.equal(
    routeClientMessage({
      version: '1.0',
      action: {
        name: 'run',
        surfaceId: 'main',
        sourceComponentId: 'root',
        timestamp: '',
        context: {},
      },
    }),
    null,
  );
  assert.equal(routeClientMessage({ version: '1.0' }), null);
  assert.equal(routeClientMessage('nope'), null);
});

test('rejects model metadata across nodes running the same service', () => {
  const frame = {
    ...event(`${NODE_B}~mic/main`),
    metadata: {
      a2uiClientDataModel: {
        surfaces: { [`${NODE_A}~mic/main`]: { draft: 'private' } },
      },
    },
  };
  assert.equal(routeClientMessage(frame), null);
  assert.throws(() => prefixClientMessage('mic', frame));
});
test('joins and splits route ids', () => {
  assert.equal(joinRouteId(NODE_A, 'mic'), `${NODE_A}~mic`);
  assert.deepEqual(splitRouteId(`${NODE_A}~mic`), {
    nodeId: NODE_A,
    serviceId: 'mic',
  });
  assert.deepEqual(splitRouteId(`${NODE_A}~a.b_c-1`), {
    nodeId: NODE_A,
    serviceId: 'a.b_c-1',
  });
  // A bare service id is how a caller tells a gateway channel from a hub channel.
  assert.equal(splitRouteId('mic'), null);
  assert.equal(
    splitRouteId('aaaaaaaaaaaaaaa~mic'),
    null,
    'a 15-character node id is not a node id',
  );
  assert.equal(splitRouteId(`${NODE_A}~`), null);
  assert.equal(splitRouteId(`~mic`), null);
  // `~` cannot appear in a service id, so the first separator is the only one.
  assert.equal(splitRouteId(`${NODE_A}~a~b`), null);
});

test('re-addresses a gateway stream into the hub namespace', () => {
  assert.deepEqual(
    readdressServerMessage(NODE_A, {
      version: '1.0',
      createSurface: { surfaceId: 'mic/main', catalogId: 'test' },
    }),
    {
      version: '1.0',
      createSurface: { surfaceId: `${NODE_A}~mic/main`, catalogId: 'test' },
    },
  );
  assert.deepEqual(
    readdressServerMessage(NODE_A, {
      version: '1.0',
      updateComponents: { surfaceId: 'mic/a/b', components: [] },
    }),
    {
      version: '1.0',
      updateComponents: { surfaceId: `${NODE_A}~mic/a/b`, components: [] },
    },
  );
  // A gateway that failed to namespace would let two nodes' surfaces collide.
  assert.equal(
    readdressServerMessage(NODE_A, {
      version: '1.0',
      deleteSurface: { surfaceId: 'main' },
    }),
    null,
  );
  // A message with no surface id at all passes through untouched.
  assert.deepEqual(readdressServerMessage(NODE_A, { version: '1.0' }), {
    version: '1.0',
  });
});

test('re-prefixes only the target surface, including literal prototype keys', () => {
  for (const id of ['main', '__proto__', 'nested/main']) {
    const routed = routeClientMessage(event(`${NODE_A}~mic/${id}`))!;
    const split = splitRouteId(routed.channelId)!;
    assert.deepEqual(
      prefixClientMessage(split.serviceId, routed.message),
      event('mic/' + id),
    );
  }
});
