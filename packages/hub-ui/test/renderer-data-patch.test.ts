import type { A2uiMessage } from '@omochi-ui/core/browser';
import assert from 'node:assert/strict';
import {
  Catalog,
  ComponentContext,
  GenericBinder,
  MessageProcessor,
  getValue,
} from '@a2ui/web_core';
import { A2uiTextField, ButtonApi } from '@a2ui/web_core/catalogs/basic/v1';
import { test } from '@omochi-ui/core/testing';
import {
  BASIC_CATALOG_ID,
  SessionFault,
  jsonBytes,
  planDataPatch,
  routeClientMessage,
  type RenderBudget,
  type LiveSession,
  type LiveEvent,
  type RenderEvent,
  type ApplyResult,
  type ClientMessage,
} from '@omochi-ui/core/browser';
import { resourceCatalog } from '@omochi-ui/renderer';
import { applyDirectCreate, applyDirectDataPatch } from '@omochi-ui/renderer';
import { createActionMessage, type Processor } from '../src/renderer/client.js';
import { createA2uiSession } from '../src/renderer/session.js';

const surfaceId = `${'a'.repeat(64)}~app/main`;
const create: A2uiMessage = {
  version: '1.0',
  createSurface: {
    surfaceId,
    catalogId: BASIC_CATALOG_ID,
    sendDataModel: true,
  },
};
const update = (path: string, value?: unknown): A2uiMessage => ({
  version: '1.0',
  updateDataModel: {
    surfaceId,
    path,
    value: value ?? null,
  },
});
function accounting(capacity = 16 * 1024 * 1024) {
  let used = 0;
  let peak = 0;
  const budget: RenderBudget = {
    reserve(bytes) {
      if (used + bytes > capacity) throw new SessionFault('CapacityExceeded');
      used += bytes;
      peak = Math.max(peak, used);
      let live = true;
      return () => {
        if (live) {
          live = false;
          used -= bytes;
        }
      };
    },
  };
  return {
    budget,
    get used() {
      return used;
    },
    get peak() {
      return peak;
    },
  };
}

test('installed processor gets missing direct roots and shared pointer semantics on incremental/replay paths', (t) => {
  const processor = new MessageProcessor([resourceCatalog]);
  t.after(() => processor.model.dispose());
  const charge = accounting();
  const fixtures: [unknown, string, unknown?][] = [
    [undefined, '/0', 'first'],
    [undefined, '/a/b', 1],
    [undefined, '/a/b'],
    [{ rows: [1, 2] }, '/rows/1', 5],
    [{ x: 1 }, '/x'],
    [{ x: 1 }, '/', {}],
  ];
  for (const [root, path, value] of fixtures) {
    if (processor.model.getSurface(surfaceId))
      processor.model.deleteSurface(surfaceId);
    applyDirectCreate(processor, create, charge.budget);
    assert.deepEqual(
      processor.model.getSurface(surfaceId)!.dataModel.get('/'),
      {},
    );
    if (root !== undefined)
      applyDirectDataPatch(processor, update('/', root), charge.budget);
    applyDirectDataPatch(processor, update(path, value), charge.budget);
    const expected = planDataPatch(
      root,
      path,
      value !== undefined,
      value,
    ).materialize();
    assert.deepEqual(
      processor.model.getSurface(surfaceId)!.dataModel.get('/'),
      expected,
    );
    assert.equal(charge.used, 0);
  }
});

test('the public create API rejects invalid frames before reservation or publication', (t) => {
  const legacy = new Catalog('urn:legacy', 'v0.9', [], []);
  const processor = new MessageProcessor([resourceCatalog, legacy]);
  t.after(() => processor.dispose());
  const charge = accounting();
  const published: string[] = [];
  processor.onSurfaceCreated((surface) => published.push(surface.id));
  const model = JSON.parse('{"a":'.repeat(125) + '5' + '}'.repeat(125));
  for (const invalid of [
    { version: 'v0.9', createSurface: { surfaceId, catalogId: legacy.id } },
    {
      ...create,
      createSurface: { ...create.createSurface, dataModel: [1, 2, 3] },
    },
    { ...create, createSurface: { ...create.createSurface, dataModel: model } },
    { ...create, createSurface: { ...create.createSurface, surfaceId: '' } },
    { ...create, extra: true },
  ]) {
    const frame = JSON.parse(JSON.stringify(invalid));
    assert.throws(() => applyDirectCreate(processor, frame, charge.budget));
    assert.equal(
      processor.model.getSurface(frame.createSurface.surfaceId),
      undefined,
    );
    assert.equal(charge.peak, 0);
  }
  assert.deepEqual(published, []);
  applyDirectCreate(processor, create, charge.budget);
  assert.deepEqual(published, [surfaceId]);
});

test('the public patch API rejects malformed frames and mismatched surface versions before mutating data', (t) => {
  const processor = new MessageProcessor([resourceCatalog]);
  t.after(() => processor.dispose());
  applyDirectCreate(processor, create);
  const model = processor.model.getSurface(surfaceId)!.dataModel;
  model.set('/draft', 'A');
  const charge = accounting();
  for (const invalid of [
    { ...update('/draft'), version: 'v0.9' },
    { ...update('/draft'), extra: true },
    { version: '1.0', updateDataModel: { surfaceId, path: '/draft' } },
  ]) {
    const frame = JSON.parse(JSON.stringify(invalid));
    assert.throws(() => applyDirectDataPatch(processor, frame, charge.budget));
    assert.equal(model.get('/draft'), 'A');
  }
  const oldCatalog = new Catalog('urn:legacy', 'v0.9', [], []);
  const old = new MessageProcessor([oldCatalog]);
  t.after(() => old.dispose());
  old.processMessages([
    { version: 'v0.9', createSurface: { surfaceId, catalogId: oldCatalog.id } },
  ]);
  const legacy = old.model.getSurface(surfaceId)!.dataModel;
  legacy.set('/draft', 'A');
  assert.throws(() =>
    applyDirectDataPatch(old, update('/draft'), charge.budget),
  );
  assert.equal(legacy.get('/draft'), 'A');
  assert.equal(charge.peak, 0);
});

test('partial server patches preserve bound form drafts/signals and action metadata; root replacement clears drafts', (t) => {
  const processor = new MessageProcessor([resourceCatalog]);
  t.after(() => processor.model.dispose());
  const charge = accounting();
  applyDirectCreate(processor, create, charge.budget);
  applyDirectDataPatch(
    processor,
    update('/', { draft: 'server', remote: 0 }),
    charge.budget,
  );
  processor.processMessages([
    {
      version: '1.0',
      updateComponents: {
        surfaceId,
        components: [
          {
            id: 'root',
            component: 'TextField',
            value: { '@path': '/draft' },
            label: 'Name',
          },
        ],
      },
    },
  ]);
  const surface = processor.model.getSurface(surfaceId)!;
  const signal = surface.dataModel.getSignal('/draft');
  const field = new GenericBinder<{
    value?: string;
    setValue(text: string): void;
  }>(new ComponentContext(surface, 'root'), A2uiTextField.schema);
  t.after(() => field.dispose());
  field.subscribe(() => {});
  assert.equal(field.snapshot.value, 'server');
  field.snapshot.setValue('typing unfinished');
  applyDirectDataPatch(processor, update('/remote', 1), charge.budget);
  assert.equal(field.snapshot.value, 'typing unfinished');
  assert.equal(getValue(signal), 'typing unfinished');
  const raw = createActionMessage({
    name: 'save',
    surfaceId,
    sourceComponentId: 'root',
    context: {},
    timestamp: '2026-11-03T00:00:00Z',
  });
  assert.equal(routeClientMessage(raw)?.message.metadata, undefined);
  applyDirectDataPatch(processor, update('/', { remote: 2 }), charge.budget);
  assert.equal(getValue(signal), undefined);
  assert.equal(charge.used, 0);
});

test('scratch admission is exact, occurs before processor mutation and releases on processor errors', (t) => {
  const processor = new MessageProcessor([resourceCatalog]);
  t.after(() => processor.model.dispose());
  const bytes = jsonBytes(create);
  const insufficient = accounting(bytes - 1);
  assert.throws(
    () => applyDirectCreate(processor, create, insufficient.budget),
    { code: 'CapacityExceeded' },
  );
  assert.equal(processor.model.surfacesMap.size, 0);
  const exact = accounting(bytes);
  applyDirectCreate(processor, create, exact.budget);
  assert.equal(exact.peak, bytes);
  assert.equal(exact.used, 0);
  assert.throws(() => applyDirectCreate(processor, create, exact.budget));
  assert.equal(exact.used, 0);
  const denied = accounting(0);
  assert.throws(
    () => applyDirectDataPatch(processor, update('/10000', 1), denied.budget),
    { code: 'CapacityExceeded' },
  );
  assert.deepEqual(
    processor.model.getSurface(surfaceId)!.dataModel.get('/'),
    {},
  );
  const normal = accounting();
  const original = processor.processMessages;
  processor.processMessages = () => {
    throw new Error('injected processor failure');
  };
  assert.throws(
    () => applyDirectDataPatch(processor, update('/', { x: 1 }), normal.budget),
    /injected/,
  );
  assert.equal(normal.used, 0);
  processor.processMessages = original;
});

test('native processor bypass retains its existing default root and sparse-delete behavior', (t) => {
  const processor: Processor = new MessageProcessor([resourceCatalog]);
  t.after(() => processor.model.dispose());
  processor.processMessages([create]);
  assert.deepEqual(
    processor.model.getSurface(surfaceId)!.dataModel.get('/'),
    {},
  );
  processor.processMessages([update('/', [1, 2, 3]), update('/1')]);
  const root = processor.model.getSurface(surfaceId)!.dataModel.get('/');
  assert.equal(root.length, 3);
  assert.equal(root[2], 3);
});

class DirectSource implements LiveSession {
  constructor(readonly imagePolicy: LiveSession['imagePolicy'] = 'sdk-png') {}
  apply!: (event: RenderEvent) => ApplyResult;
  attached = false;
  listener!: (event: LiveEvent) => void;
  actions: ClientMessage[] = [];
  startCalls = 0;
  stopCalls = 0;
  stopGate: Promise<void> = Promise.resolve();
  stopped = false;
  subscribe(listener: (event: LiveEvent) => void) {
    this.listener = listener;
    listener({ kind: 'images', enabled: true });
    listener({ kind: 'services', services: [] });
    listener({ kind: 'status', sourceId: 'A', state: 'connecting' });
    listener({ kind: 'status', sourceId: 'B', state: 'online' });
    return () => {
      this.stopped = true;
    };
  }
  attachRenderer(apply: (event: RenderEvent) => ApplyResult) {
    if (this.attached) throw new SessionFault('InvalidState');
    this.attached = true;
    this.apply = apply;
  }
  async start() {
    this.startCalls++;
  }
  setServices() {}
  async retry() {}
  async action(_id: string, message: ClientMessage) {
    this.actions.push(message);
  }
  async image(): Promise<Response> {
    throw new SessionFault('UnsupportedMedia');
  }
  async stop() {
    this.stopCalls++;
    await this.stopGate;
    this.apply({ kind: 'remove', service: 'A', epoch: 1, reason: 'stop' });
    this.apply({ kind: 'remove', service: 'B', epoch: 1, reason: 'stop' });
  }
}
const commitCreate = (id: string): A2uiMessage[] => [
  {
    version: '1.0',
    createSurface: {
      surfaceId: id,
      catalogId: BASIC_CATALOG_ID,
      sendDataModel: true,
    },
  },
];

for (const [name, root, hasData] of [
  ['create-only', {}, false],
  ['nullable field', { saved: null }, true],
  ['object', { saved: 1 }, true],
] as const) {
  test(`direct ${name} snapshot roots survive commit, incremental updates and reconnect`, async (t) => {
    const source = new DirectSource();
    const session = createA2uiSession(source);
    t.after(() => session.close());
    const processor = session.getSnapshot().processor!;
    const published: unknown[] = [];
    session.subscribe(() =>
      published.push(
        structuredClone(
          processor.model.getSurface(surfaceId)?.dataModel.get('/'),
        ),
      ),
    );
    const messages = [
      ...commitCreate(surfaceId),
      ...(hasData ? [update('/', root)] : []),
    ];
    const commit = (epoch: number) =>
      source.apply({
        kind: 'commit',
        service: 'A',
        epoch,
        messages,
        leases: [],
      });
    assert.deepEqual(commit(1), { ok: true });
    assert.deepEqual(
      published,
      [root],
      'only the completed snapshot is published',
    );
    const initial = processor.model.getSurface(surfaceId)!;
    assert.deepEqual(initial.dataModel.get('/'), root);
    assert.deepEqual(getValue(initial.dataModel.getSignal('/')), root);
    const charge = accounting();
    assert.deepEqual(
      source.apply({
        kind: 'update',
        service: 'A',
        epoch: 1,
        message: update('/0', 'first'),
        budget: charge.budget,
      }),
      { ok: true },
    );
    const expected = planDataPatch(root, '/0', true, 'first').materialize();
    assert.deepEqual(initial.dataModel.get('/'), expected);
    assert.equal(charge.used, 0);
    assert.deepEqual(commit(2), { ok: true });
    const reconnected = processor.model.getSurface(surfaceId)!;
    assert.notEqual(reconnected, initial);
    assert.deepEqual(reconnected.dataModel.get('/'), root);
    assert.deepEqual(published, [root, expected, root]);
    assert.deepEqual(
      source.apply({
        kind: 'update',
        service: 'A',
        epoch: 2,
        message: update('/0', 'first'),
        budget: charge.budget,
      }),
      { ok: true },
    );
    assert.deepEqual(reconnected.dataModel.get('/'), expected);
    assert.equal(charge.used, 0);
  });
}

for (const policy of ['native', 'hub'] as const) {
  test(`${policy} snapshot commits keep the upstream root behavior`, async (t) => {
    const source = new DirectSource(policy);
    const session = createA2uiSession(source);
    t.after(() => session.close());
    for (const messages of [
      [create],
      commitCreate(surfaceId),
      [...commitCreate(surfaceId), update('/', {})],
    ]) {
      assert.deepEqual(
        source.apply({
          kind: 'commit',
          service: 'A',
          epoch: 1,
          messages,
          leases: [],
        }),
        { ok: true },
      );
      assert.deepEqual(
        session
          .getSnapshot()
          .processor!.model.getSurface(surfaceId)!
          .dataModel.get('/'),
        {},
      );
    }
  });
}

test('authoritative renderer batches commits, preserves B, and removes the union after a partial A commit fails', async () => {
  const source = new DirectSource();
  const session = createA2uiSession(source);
  assert.equal(source.startCalls, 1);
  assert.equal(session.getSnapshot(), session.getSnapshot());
  assert.equal(session.getSnapshot().endpoint, 'browser:gateway');
  assert.equal(session.getSnapshot().status, 'Connected');
  assert(session.getSnapshot().images);
  let changes = 0;
  const unsubscribe = session.subscribe(() => changes++);
  source.apply({
    kind: 'commit',
    service: 'B',
    epoch: 1,
    messages: commitCreate('b/main'),
    leases: [],
  });
  source.apply({
    kind: 'commit',
    service: 'A',
    epoch: 1,
    messages: [...commitCreate('a/old'), ...commitCreate('a/another')],
    leases: [],
  });
  assert.equal(changes, 2);
  const before = session.getSnapshot();
  const failed = source.apply({
    kind: 'commit',
    service: 'A',
    epoch: 2,
    messages: [
      ...commitCreate('a/new'),
      {
        version: '1.0',
        updateComponents: {
          surfaceId: 'missing',
          components: [{ id: 'root', component: 'Text', text: 'bad' }],
        },
      },
    ],
    leases: [],
  });
  assert.deepEqual(failed, { ok: false, code: 'RenderError' });
  assert.equal(
    session.getSnapshot(),
    before,
    'partial processor state is never published',
  );
  assert.equal(changes, 2);
  // Even a throwing disposal callback must not prevent cleanup of this service.
  session.getSnapshot().processor!.model.getSurface('a/new')!.dispose = () => {
    throw new Error('injected disposal');
  };
  assert.deepEqual(
    source.apply({ kind: 'remove', service: 'A', epoch: 2, reason: 'failure' }),
    { ok: true },
  );
  assert.deepEqual(session.getSnapshot().surfaceIds, ['b/main']);
  assert.equal(changes, 3);
  source.apply({ kind: 'remove', service: 'A', epoch: 2, reason: 'repeat' });
  assert.deepEqual(session.getSnapshot().surfaceIds, ['b/main']);
  unsubscribe();
  await session.close();
  assert.equal(session.getSnapshot().processor, null);
  assert.equal(source.stopped, true);
});

test('live-source updates normalize current drafts, return capacity errors and close through final remove callbacks', async () => {
  const source = new DirectSource();
  const session = createA2uiSession(source);
  const controller = new AbortController();
  const lease = Object.freeze({
    id: 'local-lease',
    surfaceId,
    signal: controller.signal,
  });
  const charge = accounting();
  assert.deepEqual(
    source.apply({
      kind: 'update',
      service: 'A',
      epoch: 1,
      message: create,
      lease,
      budget: charge.budget,
    }),
    { ok: true },
  );
  assert.deepEqual(
    session
      .getSnapshot()
      .processor!.model.getSurface(surfaceId)!
      .dataModel.get('/'),
    {},
  );
  source.apply({
    kind: 'update',
    service: 'A',
    epoch: 1,
    message: update('/', { draft: 'server', remote: 1 }),
    budget: charge.budget,
  });
  const model = session.getSnapshot().processor!.model.getSurface(surfaceId)!;
  model.dataModel.set('/draft', 'editing');
  source.apply({
    kind: 'update',
    service: 'A',
    epoch: 1,
    message: update('/remote', 2),
    budget: charge.budget,
  });
  assert.deepEqual(model.dataModel.get('/'), { draft: 'editing', remote: 2 });
  await model.dispatchAction({ event: { name: 'save', context: {} } }, 'root');
  assert.equal(source.actions.length, 1);
  assert.ok(!('metadata' in source.actions[0]!));
  const denied = source.apply({
    kind: 'update',
    service: 'A',
    epoch: 1,
    message: update('/10000', 1),
    budget: accounting(0).budget,
  });
  assert.deepEqual(denied, { ok: false, code: 'CapacityExceeded' });
  assert.deepEqual(model.dataModel.get('/'), { draft: 'editing', remote: 2 });
  let finish!: () => void;
  source.stopGate = new Promise((resolve) => {
    finish = resolve;
  });
  const closing = session.close();
  assert.equal(session.close(), closing);
  assert.equal(
    source.stopped,
    false,
    'sink/subscription stay attached until stop finishes',
  );
  await model.dispatchAction({ event: { name: 'save', context: {} } }, 'root');
  assert.equal(
    source.actions.length,
    1,
    'no new action is dispatched during close',
  );
  controller.abort();
  finish();
  await closing;
  assert.equal(source.stopCalls, 1);
  assert.equal(source.stopped, true);
  assert.equal(charge.used, 0);
  assert.deepEqual(session.getSnapshot().surfaceIds, []);
});

test('an unknown direct catalog component fails the authoritative apply without exposing another service', async () => {
  const source = new DirectSource();
  const session = createA2uiSession(source);
  source.apply({
    kind: 'commit',
    service: 'B',
    epoch: 1,
    messages: commitCreate('b/main'),
    leases: [],
  });
  const result = source.apply({
    kind: 'commit',
    service: 'A',
    epoch: 1,
    messages: [
      ...commitCreate('a/main'),
      {
        version: '1.0',
        updateComponents: {
          surfaceId: 'a/main',
          components: [{ id: 'root', component: 'UnregisteredComponent' }],
        },
      },
    ],
    leases: [],
  });
  assert.deepEqual(result, { ok: false, code: 'RenderError' });
  source.apply({
    kind: 'remove',
    service: 'A',
    epoch: 1,
    reason: 'catalog error',
  });
  assert.deepEqual(session.getSnapshot().surfaceIds, ['b/main']);
  await session.close();
});

test('a leased 1.0 Surface submits only the current record after a partial update', async (t) => {
  const source = new DirectSource();
  const session = createA2uiSession(source);
  t.after(() => session.close());
  const lease = {
    id: 'draft',
    surfaceId,
    signal: new AbortController().signal,
  };
  const charge = accounting();
  const frame = {
    kind: 'update',
    service: 'A',
    epoch: 1,
    budget: charge.budget,
  } as const;
  const catalogId =
    'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
  const dataModel = { items: [{ id: 'A', choices: ['a', 'b'] }] };
  const components = [
    {
      id: 'root',
      component: 'Button',
      child: 'label',
      action: {
        event: { name: 'save', context: { input: { '@path': '/items/0' } } },
      },
    },
    { id: 'label', component: 'Text', text: 'Save' },
  ];
  assert.deepEqual(
    source.apply({
      ...frame,
      lease,
      message: {
        version: '1.0',
        createSurface: { surfaceId, catalogId, dataModel, components },
      },
    }),
    { ok: true },
  );
  const surface = session.getSnapshot().processor!.model.getSurface(surfaceId)!;
  const binder = new GenericBinder<{ action: () => Promise<void> }>(
    new ComponentContext(surface, 'root'),
    ButtonApi.schema,
  );
  t.after(() => binder.dispose());
  surface.dataModel.set('/items/0/choices', ['a', 'c']);
  for (const [path, value, id, choices] of [
    ['/items/0/choices/0', 'd', 'A', ['d', 'c']],
    ['/items/0/id', 'B', 'B', ['d', 'b']],
  ] as const) {
    assert.deepEqual(
      source.apply({
        ...frame,
        message: {
          version: '1.0',
          updateDataModel: { surfaceId, path, value },
        },
      }),
      { ok: true },
    );
    assert.deepEqual(surface.dataModel.get('/items/0'), { id, choices });
    await binder.snapshot.action();
    assert.equal(source.actions.length, 1);
    const sent = source.actions.pop()!;
    assert('action' in sent);
    assert.deepEqual(sent.action.context, {
      input: { id, choices },
    });
    assert.equal(charge.used, 0);
  }
  assert.deepEqual(dataModel.items[0]!.choices, ['a', 'b']);
});
