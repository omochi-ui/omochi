import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from '@omochi-ui/core/testing';
import { ComponentContext, GenericBinder } from '@a2ui/web_core/v1_0';
import { ButtonApi } from '@a2ui/web_core/catalogs/basic/v1';
import { A2uiWebSocketClient, type Processor } from '../src/renderer/client.js';

function fixture(name: string) {
  return JSON.parse(
    readFileSync(
      new URL(
        '../../../spec/fixtures/a2ui-v1/' + name + '.json',
        import.meta.url,
      ),
      'utf8',
    ),
  );
}

test('mixed renderer dispatches a 1.0 form and replays inline data without losing siblings', async (t) => {
  const sockets: Socket[] = [];
  const sent: string[] = [];
  class Socket {
    static OPEN = 1;
    readyState = 1;
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    constructor() {
      sockets.push(this);
    }
    send(text: string) {
      sent.push(text);
    }
    push(message: unknown) {
      this.onmessage!({ data: JSON.stringify(message) });
    }
    close() {}
  }
  const old = globalThis.WebSocket;
  globalThis.WebSocket = Socket as unknown as typeof WebSocket;
  t.after(() => {
    globalThis.WebSocket = old;
  });
  const state: { processor: Processor | null; errors: string[] } = {
    processor: null,
    errors: [],
  };
  const client = new A2uiWebSocketClient('ws://localhost/ws', {
    onProcessor(value) {
      state.processor = value;
    },
    onStatus() {},
    onError(value) {
      if (value) state.errors.push(value);
    },
  });
  t.after(() => client.close());
  client.connect();
  const socket = sockets[0]!;
  socket.onopen!();
  socket.push({
    version: 'v0.9',
    createSurface: {
      surfaceId: 'legacy',
      sendDataModel: true,
      catalogId:
        'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json',
    },
  });
  const basic = fixture('basic');
  for (const message of basic.initialMessages) socket.push(message);
  assert.deepEqual(state.errors, []);
  const model = state.processor!.model;
  const surface = model.surfacesMap.get('main')!;
  assert.equal(surface.protocolVersion, '1.0');
  assert.equal(model.surfacesMap.get('legacy')?.protocolVersion, 'v0.9');
  const [expected] = fixture('actions');
  const binder = new GenericBinder<{ action: () => void }>(
    new ComponentContext(surface, expected.action.sourceComponentId),
    ButtonApi.schema,
  );
  surface.dataModel.set('/$local/form/secret', 'private');
  surface.dataModel.set('/$local/form/temperature', 75);
  binder.snapshot.action();
  await Promise.resolve();
  assert.deepEqual(state.errors, []);
  assert.equal(sent.length, 1);
  const action = JSON.parse(sent[0]!);
  expected.action.timestamp = action.action.timestamp;
  assert.deepEqual(action, expected);
  binder.dispose();
  const legacy = model.surfacesMap.get('legacy')!;
  legacy.dataModel.set('/', { draft: 'old' });
  await legacy.dispatchAction({ event: { name: 'save', context: {} } }, 'root');
  const legacyFrame = JSON.parse(sent[1]!);
  assert.deepEqual(legacyFrame.metadata.a2uiClientDataModel, {
    version: 'v0.9',
    surfaces: { legacy: { draft: 'old' } },
  });
  socket.push({ version: '1.0', deleteSurface: { surfaceId: 'main' } });
  const replay = fixture('snapshot');
  for (const message of replay.messages.slice(0, -1)) socket.push(message);
  const { path, value } = replay.clientEdit;
  const drafts = model.surfacesMap.get('main')!.dataModel;
  assert.notEqual(drafts.get(path), value);
  drafts.set(path, value);
  socket.push(replay.messages.at(-1));
  const expectedLive = {
    ...replay.expectedData,
    $local: { ...replay.expectedData.$local, draft: value },
  };
  assert.deepEqual(state.errors, []);
  assert.deepEqual(
    model.surfacesMap.get('main')!.dataModel.get('/'),
    expectedLive,
  );
  const live = model.surfacesMap.get('main')!;
  for (const invalid of [...fixture('invalid').state, replay.messages[0]]) {
    socket.push(invalid);
    assert.equal(model.surfacesMap.get('main'), live);
    assert.deepEqual(live.dataModel.get('/'), expectedLive);
  }
  socket.push({
    version: '1.0',
    updateDataModel: { surfaceId: 'main', path: '/rows/2', value: 3 },
  });
  assert.deepEqual(live.dataModel.get('/rows'), [null, null, 3]);
  assert(model.surfacesMap.has('legacy'));

  // A per-surface expansion refusal must not retract this service's leases.
  socket.push({
    version: '1.0',
    createSurface: {
      surfaceId: 'oversized',
      catalogId: basic.initialMessages[0].createSurface.catalogId,
      components: [
        {
          id: 'root',
          component: 'Column',
          children: { path: '/items', componentId: 'child' },
        },
        { id: 'child', component: 'Text', text: 'Item' },
      ],
    },
  });
  const tooLarge = model.getSurface('oversized')!;
  live.dataModel.set('/unsent', 'draft');
  socket.push({
    version: '1.0',
    updateDataModel: {
      surfaceId: 'oversized',
      path: '/items',
      value: Array(10000).fill(1),
    },
  });
  socket.push({
    version: '1.0',
    updateDataModel: {
      surfaceId: 'main',
      path: '/next',
      value: 42,
    },
  });
  assert.equal(tooLarge.dataModel.get('/items'), undefined);
  assert.equal(model.getSurface('main'), live);
  assert.equal(live.dataModel.get('/next'), 42);
  assert.equal(live.dataModel.get('/unsent'), 'draft');

  // Scoped delivery must distinguish a refusal from a successful ACK.
  const scoped = new A2uiWebSocketClient('ws://localhost/ws', {
    onProcessor(value) {
      state.processor = value;
    },
    onStatus() {},
    onError() {},
  });
  t.after(() => scoped.close());
  scoped.connect();
  const stream = sockets[1]!;
  stream.onopen!();
  stream.push({ omochi: 'images/1', kind: 'hello' });
  let sequence = 0;
  const deliver = (handle: string, body: object) =>
    stream.push({
      omochi: 'images/1',
      kind: 'update',
      sequence: ++sequence,
      handle,
      message: { version: '1.0', ...body },
    });
  const create = (surfaceId: string) =>
    deliver(surfaceId, {
      createSurface: {
        surfaceId,
        catalogId: basic.initialMessages[0].createSurface.catalogId,
        components: [
          {
            id: 'root',
            component: 'Column',
            children: { path: '/items', componentId: 'child' },
          },
          { id: 'child', component: 'Text', text: 'Item' },
        ],
      },
    });
  sent.length = 0;
  create('b');
  const views = state.processor!.model;
  const sibling = views.getSurface('b')!;
  sibling.dataModel.set('/unsent', 'draft');
  deliver('unsupported', {
    createSurface: {
      surfaceId: 'unsupported',
      catalogId: 'https://example.org/unsupported',
      components: [{ id: 'root', component: 'Badge' }],
    },
  });
  deliver('b', {
    updateDataModel: { surfaceId: 'b', path: '/hello', value: 'world' },
  });
  assert.deepEqual(
    sent.map((frame) => JSON.parse(frame)),
    [
      { omochi: 'images/1', kind: 'ack', sequence: 1 },
      { omochi: 'images/1', kind: 'reject', sequence: 2 },
      { omochi: 'images/1', kind: 'ack', sequence: 3 },
    ],
  );
  assert.equal(views.getSurface('unsupported'), undefined);
  assert.equal(views.getSurface('b'), sibling);
  assert.equal(sibling.dataModel.get('/unsent'), 'draft');
  assert.equal(sibling.dataModel.get('/hello'), 'world');

  create('a');
  sent.length = 0;
  deliver('a', {
    updateDataModel: {
      surfaceId: 'a',
      path: '/items',
      value: Array(10000).fill(1),
    },
  });
  deliver('b', {
    updateDataModel: { surfaceId: 'b', path: '/items', value: [7] },
  });
  assert.deepEqual(
    sent.map((frame) => JSON.parse(frame)),
    [
      { omochi: 'images/1', kind: 'reject', sequence: 5 },
      { omochi: 'images/1', kind: 'ack', sequence: 6 },
    ],
  );
  assert.equal(views.getSurface('a'), undefined);
  assert.equal(views.getSurface('b'), sibling);
  assert.equal(sibling.dataModel.get('/unsent'), 'draft');
  assert.deepEqual(sibling.dataModel.get('/items'), [7]);
  await sibling.dispatchAction({ event: { name: 'stillLive' } }, 'root');
  assert.equal(JSON.parse(sent.at(-1)!).action.name, 'stillLive');

  // A native Hub can replay literal keys that are forbidden as path segments.
  sent.length = 0;
  const surfaceId = 'car';
  const vehicle = { constructor: 'Acme' };
  const dataModel = { vehicle, draft: 'initial' };
  deliver(surfaceId, {
    createSurface: {
      surfaceId,
      catalogId: basic.initialMessages[0].createSurface.catalogId,
      dataModel,
    },
  });
  const car = views.getSurface(surfaceId)!;
  car.dataModel.set('/draft', 'edited');
  deliver(surfaceId, {
    updateDataModel: { surfaceId, path: '/count', value: 1 },
  });
  assert.equal(views.getSurface(surfaceId), car);
  assert.deepEqual(car.dataModel.get('/'), {
    vehicle,
    draft: 'edited',
    count: 1,
  });
  deliver(surfaceId, {
    updateDataModel: { surfaceId, path: '/', value: dataModel },
  });
  assert.deepEqual(car.dataModel.get('/'), dataModel);
  deliver(surfaceId, {
    updateDataModel: { surfaceId, path: '/vehicle/constructor', value: 'Ford' },
  });
  assert.deepEqual(
    sent.map((frame) => JSON.parse(frame).kind),
    ['ack', 'ack', 'ack', 'reject'],
  );
  assert.equal(views.getSurface(surfaceId), undefined);

  sent.length = 0;
  const legacyId = 'legacyA';
  const sendLegacy = (handle: string, body: object) =>
    deliver(handle, { version: 'v0.9', ...body });
  sendLegacy(legacyId, {
    createSurface: {
      surfaceId: legacyId,
      catalogId:
        'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json',
    },
  });
  const editor = views.getSurface(legacyId)!;
  editor.dataModel.set('/draft', 'typing');
  sendLegacy('legacyB', {
    createSurface: { surfaceId: 'legacyB', catalogId: 'urn:unsupported' },
  });
  sendLegacy(legacyId, {
    updateDataModel: { surfaceId: legacyId, path: '/count', value: 1 },
  });
  assert.deepEqual(
    sent.map((frame) => JSON.parse(frame).kind),
    ['ack', 'reject', 'ack'],
  );
  assert.equal(views.getSurface(legacyId), editor);
  assert.deepEqual(editor.dataModel.get('/'), { draft: 'typing', count: 1 });
  assert.equal(views.getSurface('legacyB'), undefined);
});
