import { A2uiButton as ButtonApi } from '@a2ui/web_core/catalogs/basic/v1';
import { jest } from 'bun:test';
import assert from 'node:assert/strict';
import { test } from '@omochi-ui/core/testing';

import {
  createActionMessage,
  isA2uiMessage,
  A2uiWebSocketClient,
  type Processor,
} from '../src/renderer/client.js';
test('creates a raw A2UI action message without client model metadata', () => {
  const action = {
    name: 'run',
    surfaceId: 'main',
    sourceComponentId: 'button',
    context: {},
    timestamp: '2026-08-12T00:00:00.000Z',
  };
  assert.deepEqual(createActionMessage(action), { version: '1.0', action });
});

test('sessions accept surface updates, recover after disconnect, and stop retrying on disposal', (t) => {
  jest.useFakeTimers();
  t.after(() => {
    jest.useRealTimers();
  });
  const sockets: FakeSocket[] = [];
  class FakeSocket {
    static OPEN = 1;
    readyState = 1;
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    onerror: (() => void) | null = null;
    onclose: ((event: { reason: string }) => void) | null = null;
    closed = false;
    constructor() {
      sockets.push(this);
    }
    close() {
      this.closed = true;
    }
    send() {}
    push(value: unknown) {
      this.onmessage?.({ data: JSON.stringify(value) });
    }
  }
  const original = globalThis.WebSocket;
  globalThis.WebSocket = FakeSocket as unknown as typeof WebSocket;
  t.after(() => {
    globalThis.WebSocket = original;
  });
  const state: {
    processor: Processor | null;
    error: string | null;
    status: string;
  } = { processor: null, error: null, status: '' };
  const client = new A2uiWebSocketClient('ws://localhost/ws', {
    onProcessor: (processor) => {
      state.processor = processor;
    },
    onError: (error) => {
      state.error = error;
    },
    onStatus: (status) => {
      state.status = status;
    },
  });
  const create = (id: string) => ({
    version: '1.0',
    createSurface: {
      surfaceId: id,
      catalogId:
        'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json',
    },
  });
  client.connect();
  client.connect();
  assert.equal(sockets.length, 1);
  sockets[0]!.onopen!();
  sockets[0]!.push(create('one'));
  sockets[0]!.push({ invalid: true });
  assert.match(state.error!, /expected one A2UI/);
  sockets[0]!.push(create('two'));
  assert.deepEqual(
    [...state.processor!.model.surfacesMap.keys()],
    ['one', 'two'],
  );
  sockets[0]!.push({ version: '1.0', deleteSurface: { surfaceId: 'one' } });
  assert.deepEqual([...state.processor!.model.surfacesMap.keys()], ['two']);
  assert.equal(isA2uiMessage(create('valid')), true);
  sockets[0]!.onclose!({ reason: 'restart' });
  assert.equal(state.processor, null);
  assert.match(state.status, /Disconnected/);
  jest.advanceTimersByTime(1000);
  assert.equal(sockets.length, 2);
  sockets[1]!.onopen!();
  assert.equal(state.error, null);
  assert.equal(state.processor!.model.surfacesMap.size, 0);
  sockets[1]!.onclose!({ reason: 'again' });
  client.close();
  jest.advanceTimersByTime(1000);
  assert.equal(sockets.length, 2);
});

test('an unresolved action is reported and never sent to the socket', async (t) => {
  const { resourceCatalog } = await import('@omochi-ui/renderer');
  const { ComponentContext, GenericBinder } = await import('@a2ui/web_core');
  const errors: (string | null)[] = [];
  const sent: string[] = [];
  let processor: Processor | null = null;
  const sockets: FakeSocket[] = [];
  class FakeSocket {
    static OPEN = 1;
    readyState = 1;
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    onerror: (() => void) | null = null;
    onclose: ((event: { reason: string }) => void) | null = null;
    constructor() {
      sockets.push(this);
    }
    close() {}
    send(value: string) {
      sent.push(value);
    }
  }
  const old = globalThis.WebSocket;
  globalThis.WebSocket = FakeSocket as unknown as typeof WebSocket;
  t.after(() => {
    globalThis.WebSocket = old;
  });
  const client = new A2uiWebSocketClient('ws://localhost', {
    onProcessor: (value) => {
      processor = value;
    },
    onStatus() {},
    onError: (value) => {
      errors.push(value);
    },
  });
  t.after(() => client.close());
  client.connect();
  sockets[0]!.onopen!();
  for (const message of [
    {
      version: '1.0',
      createSurface: { surfaceId: 'main', catalogId: resourceCatalog.id },
    },
    {
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: [
          {
            id: 'button',
            component: 'Button',
            child: 'label',
            action: {
              event: {
                name: 'run',
                context: {
                  input: {
                    '@call': 'omochiMergeObjects',
                    args: { objects: [{ '@path': '/value' }] },
                  },
                },
              },
            },
          },
          { id: 'label', component: 'Text', text: 'Run' },
        ],
      },
    },
  ])
    sockets[0]!.onmessage!({ data: JSON.stringify(message) });
  const surface = processor!.model.surfacesMap.get('main')!;
  const binder = new GenericBinder<{ action: () => void }>(
    new ComponentContext(surface, 'button'),
    ButtonApi.schema,
  );
  t.after(() => {
    binder.dispose();
    surface.dispose();
  });
  binder.snapshot.action();
  await Promise.resolve();
  assert.equal(sent.length, 0);
  assert.ok(
    errors.some((error) =>
      error?.includes('mergeObjects expects JSON objects'),
    ),
  );
  surface.dataModel.set('/value', { count: 3 });
  binder.snapshot.action();
  await Promise.resolve();
  assert.deepEqual(JSON.parse(sent[0]!).action.context.input, { count: 3 });
});
