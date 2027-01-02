import assert from 'node:assert/strict';
import { test } from '@omochi-ui/core/testing';
import {
  jsonBytes,
  parseSurfaceMessage,
  SessionFault,
  type A2uiMessage,
  type ParsedSurfaceMessage,
  type V1Message,
} from '@omochi-ui/core/browser';
import { A2uiSnapshot } from '../../../../packages/core/src/a2ui-snapshot.js';
import { BoundedSnapshot } from '../src/snapshot.js';
import { BytePool, RenderDeliveryPool, LIMITS } from '../src/budget.js';

const prefix = `${'a'.repeat(64)}~app/`;
const create = (surfaceId = 'main'): A2uiMessage => ({
  version: '1.0',
  createSurface: { surfaceId, catalogId: 'test' },
});
const update = (path: string, value?: unknown): A2uiMessage => ({
  version: '1.0',
  updateDataModel: {
    surfaceId: 'main',
    path,
    value: value ?? null,
  },
});
// Build test messages as if they came from the stream boundary. Some snapshot
// parity cases use catalog IDs outside the browser transport allowlist.
class TestSnapshot extends BoundedSnapshot {
  override apply(message: A2uiMessage | V1Message): void {
    let parsed: ParsedSurfaceMessage;
    try {
      parsed = parseSurfaceMessage(message);
    } catch {
      throw new SessionFault('ProtocolError');
    }
    super.apply(parsed);
  }
}

function setup(
  capacity = LIMITS.snapshots,
  deliveryCapacity = LIMITS.delivery,
) {
  const snapshots = new BytePool(capacity);
  const delivery = new RenderDeliveryPool(deliveryCapacity);
  return {
    snapshots,
    delivery,
    state: new TestSnapshot({ snapshots, delivery }),
  };
}

test('bounded replay matches native snapshot, with detached renderer root initialization', () => {
  const { state, snapshots, delivery } = setup();
  const native = new A2uiSnapshot();
  const messages: A2uiMessage[] = [
    create(),
    {
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: [
          { id: 'a', component: 'Text', text: 'old' },
          { id: 'b', component: 'Text', text: 'second' },
        ],
      },
    },
    {
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: [
          { id: 'a', component: 'Text', text: 'replaced' },
          { id: 'c', component: 'Text', text: 'third' },
        ],
      },
    },
    update('/0', 'first'),
    update('/rows', [null, null, { x: 'last' }]),
    update('/0'),
    { version: '1.0', deleteSurface: { surfaceId: 'unknown' } },
  ];
  for (const message of messages) {
    state.apply(message);
    native.apply(message);
  }
  assert.equal(
    state.byteSize,
    native.messages().reduce((sum, message) => sum + jsonBytes(message), 0),
  );
  const payload = state.renderPayload(prefix);
  assert.equal(
    delivery.usedBytes,
    payload.messages.reduce((sum, message) => sum + jsonBytes(message), 0),
  );
  const unprefixed = payload.messages.map((message) => {
    const copy = structuredClone(message);
    const body = Object.values(copy)[1] as { surfaceId: string };
    body.surfaceId = body.surfaceId.slice(prefix.length);
    return copy;
  });
  assert.deepEqual(unprefixed, JSON.parse(JSON.stringify(native.messages())));
  assert.throws(() => state.renderPayload(prefix), {
    code: 'CapacityExceeded',
  });
  const last = payload.messages.at(-1)!;
  assert.ok('updateDataModel' in last);
  (last.updateDataModel.value as { rows: unknown[] }).rows[0] = 'client edit';
  payload.release();
  payload.release();
  const next = state.renderPayload(prefix);
  assert.notEqual(JSON.stringify(next.messages), JSON.stringify([last]));
  assert.deepEqual(
    (next.messages.at(-1) as typeof last).updateDataModel.value,
    { rows: [null, null, { x: 'last' }] },
  );
  next.release();
  state.dispose();
  state.dispose();
  assert.equal(snapshots.usedBytes, 0);
  assert.equal(delivery.usedBytes, 0);
  assert.throws(() => state.apply(create()), { code: 'InvalidState' });
});

test('duplicate create, unknown update and delete/recreate retain ordering and missing-root semantics', () => {
  const { state, snapshots } = setup();
  state.apply(create());
  const size = state.byteSize;
  assert.throws(() => state.apply(create()), { code: 'ProtocolError' });
  assert.equal(state.byteSize, size);
  state.apply({ version: '1.0', deleteSurface: { surfaceId: 'main' } });
  assert.equal(state.byteSize, 0);
  assert.throws(() => state.apply(update('/x', 1)), { code: 'ProtocolError' });
  state.apply(create());
  const initial = state.renderPayload(prefix);
  assert.equal(initial.messages.length, 1);
  initial.release();
  state.apply(update('/a/b'));
  const payload = state.renderPayload(prefix);
  assert.deepEqual(payload.messages.at(-1), {
    version: '1.0',
    updateDataModel: {
      surfaceId: prefix + 'main',
      path: '/',
      value: {},
    },
  });
  payload.release();
  state.dispose();
  assert.equal(snapshots.usedBytes, 0);
});

test('deleting through a scalar is a no-op, while writing is rejected', () => {
  const { state, snapshots } = setup();
  state.apply(create());
  state.apply(update('/', { a: 1 }));
  const before = state.byteSize;
  state.apply(update('/a/b', null));
  assert.throws(() => state.apply(update('/a/b', 42)), {
    code: 'ProtocolError',
  });
  assert.equal(state.byteSize, before);
  assert.equal(snapshots.usedBytes, before);
  const payload = state.renderPayload(prefix);
  assert.deepEqual(payload.messages.at(-1), {
    version: '1.0',
    updateDataModel: { surfaceId: prefix + 'main', path: '/', value: { a: 1 } },
  });
  payload.release();
  state.dispose();
});

test('old+candidate reservation rejects before materialization and preserves old state/charge', () => {
  let reserveCalls = 0;
  const backing = new BytePool(LIMITS.snapshots);
  const snapshots = {
    get availableBytes() {
      return backing.availableBytes;
    },
    reserve(bytes: number) {
      reserveCalls++;
      if (reserveCalls === 2) throw new Error('injected reservation failure');
      return backing.reserve(bytes);
    },
  };
  const state = new TestSnapshot({
    snapshots,
    delivery: new RenderDeliveryPool(),
  });
  state.apply(create());
  const before = backing.usedBytes;
  assert.throws(
    () => state.apply(update('/10000', 'huge sparse candidate')),
    /injected/,
  );
  assert.equal(backing.usedBytes, before);
  assert.equal(state.byteSize, before);
  const payload = state.renderPayload(prefix);
  assert.equal(payload.messages.length, 1);
  payload.release();
  state.dispose();
  assert.equal(backing.usedBytes, 0);

  const small = setup(jsonBytes(create()) * 2 - 1);
  small.state.apply(create());
  assert.throws(() => small.state.apply(update('/', { x: 1 })), {
    code: 'CapacityExceeded',
  });
  assert.equal(small.snapshots.usedBytes, jsonBytes(create()));
  small.state.dispose();
  assert.equal(small.snapshots.usedBytes, 0);
});

test('profile pool exact/+1 admission, one delivery slot and synchronous scratch charges', () => {
  const pool = new BytePool(LIMITS.snapshots);
  const reservation = pool.reserve(LIMITS.snapshots);
  assert.throws(() => pool.reserve(1), { code: 'CapacityExceeded' });
  reservation.release();
  reservation.release();
  assert.equal(pool.availableBytes, LIMITS.snapshots);
  const delivery = new RenderDeliveryPool(100);
  const payload = delivery.acquire(40);
  const scratch = delivery.reserve(60);
  assert.throws(() => delivery.reserve(1), { code: 'CapacityExceeded' });
  assert.throws(() => delivery.acquire(0), { code: 'CapacityExceeded' });
  scratch();
  scratch();
  payload.release();
  assert.equal(delivery.usedBytes, 0);
});

test('many wire-sized patches reach exact 16 MiB; +1 and prefix-induced overflow roll back', () => {
  const { state, snapshots, delivery } = setup();
  state.apply(create());
  for (let i = 0; i < 15; i++)
    state.apply(update(`/p${i}`, 'x'.repeat(1024 * 1024)));
  // Derive the exact remaining room including the final key and all replay wrappers.
  state.apply(update('/last', ''));
  const remaining = LIMITS.snapshot - state.byteSize;
  state.apply(update('/last', 'x'.repeat(remaining)));
  assert.equal(state.byteSize, LIMITS.snapshot);
  assert.equal(snapshots.usedBytes, LIMITS.snapshot);
  assert.throws(() => state.apply(update('/last', 'x'.repeat(remaining + 1))), {
    code: 'CapacityExceeded',
  });
  assert.equal(state.byteSize, LIMITS.snapshot);
  assert.throws(() => state.renderPayload(prefix), {
    code: 'CapacityExceeded',
  });
  assert.equal(delivery.usedBytes, 0);
  state.dispose();
  assert.equal(snapshots.usedBytes, 0);
});

test('delivery exact/+1 counts route escaping and synthetic initialization', () => {
  const first = setup();
  first.state.apply(create('a"b'));
  const payload = first.state.renderPayload(prefix);
  const bytes = payload.messages.reduce(
    (sum, message) => sum + jsonBytes(message),
    0,
  );
  payload.release();
  first.state.dispose();
  const exact = setup(LIMITS.snapshots, bytes);
  exact.state.apply(create('a"b'));
  const admitted = exact.state.renderPayload(prefix);
  admitted.release();
  exact.state.dispose();
  const short = setup(LIMITS.snapshots, bytes - 1);
  short.state.apply(create('a"b'));
  assert.throws(() => short.state.renderPayload(prefix), {
    code: 'CapacityExceeded',
  });
  assert.equal(short.delivery.usedBytes, 0);
  short.state.dispose();
});

test('1.0 inline replay charges exact bytes, rejects mixed updates and keeps nulls', async () => {
  const { state, snapshots, delivery } = setup();
  const native = new A2uiSnapshot();
  const { messages } = await Bun.file(
    new URL('../../../../spec/fixtures/a2ui-v1/snapshot.json', import.meta.url),
  ).json();
  for (const message of messages) {
    state.apply(message);
    native.apply(message);
    assert.equal(
      state.byteSize,
      native.messages().reduce((sum, m) => sum + jsonBytes(m), 0),
    );
  }
  assert.throws(() =>
    state.apply({
      ...update('/x', 4),
      version: 'v0.9',
    } as unknown as A2uiMessage),
  );
  const payload = state.renderPayload(prefix);
  assert.deepEqual(
    payload.messages,
    JSON.parse(
      JSON.stringify(native.messages(), (key, value) =>
        key === 'surfaceId' ? prefix + value : value,
      ),
    ),
  );
  payload.release();
  state.dispose();
  assert.equal(snapshots.usedBytes, 0);
  assert.equal(delivery.usedBytes, 0);
});

test('1.0 rejects mixed catalogs and out-of-range array edits without charges', () => {
  const { state, snapshots } = setup();
  state.apply({
    version: '1.0',
    createSurface: {
      surfaceId: 'main',
      catalogId: 'demo',
      dataModel: { orders: {}, items: [] },
    },
  });
  const patch = (path: string, value: unknown) =>
    state.apply({
      version: '1.0',
      updateDataModel: { surfaceId: 'main', path, value },
    });
  patch('/orders/123456', 3);
  const bytes = state.byteSize,
    used = snapshots.usedBytes;
  assert.throws(() => patch('/items/10001/x', null));
  assert.throws(() => patch('/items/123456', 1));
  assert.throws(() =>
    state.apply({
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: [
          { id: 'root', component: 'Text', text: 'fresh' },
          { id: 'other', component: 'Text', '@catalogId': 'wrong' },
        ],
      },
    }),
  );
  assert.equal(state.byteSize, bytes);
  assert.equal(snapshots.usedBytes, used);
  const payload = state.renderPayload(prefix);
  assert.equal(payload.messages.length, 2);
  payload.release();
  state.dispose();
});

test('Basic creation and patches validate the candidate before replacing the replay', async () => {
  const { messages, graph, indexScope } = await Bun.file(
    new URL('../../../../spec/fixtures/a2ui-v1/snapshot.json', import.meta.url),
  ).json();
  const { surfaceId, catalogId } = messages[0].createSurface;
  for (const { initial, invalid } of [
    indexScope,
    { ...graph, invalid: graph.cycle },
  ]) {
    const { state, snapshots } = setup();
    const createTree = (components: typeof initial) =>
      state.apply({
        version: '1.0',
        createSurface: { surfaceId, catalogId, components },
      });
    const patch = (components: typeof initial) =>
      state.apply({
        version: '1.0',
        updateComponents: { surfaceId, components },
      });
    const replay = () => {
      const payload = state.renderPayload(prefix);
      try {
        return [...payload.messages];
      } finally {
        payload.release();
      }
    };
    const protocolError = { code: 'ProtocolError' };
    for (const node of invalid) {
      const tree = initial.map((item: { id: string }) =>
        item.id === node.id ? node : item,
      );
      assert.throws(() => createTree(tree), protocolError);
      assert.equal(snapshots.usedBytes, 0);
    }
    createTree(initial);
    const before = replay(),
      used = snapshots.usedBytes;
    assert.equal(before.length, 2);
    for (const node of invalid) {
      assert.throws(() => patch([node]), protocolError);
      assert.deepEqual(replay(), before);
      assert.equal(snapshots.usedBytes, used);
    }
    if (initial === graph.initial) patch(graph.reversed);
    state.dispose();
  }
});

test('Basic replay shares resolved template validation and rolls back reservations', async () => {
  const { messages, templatePathKeyLengths } = await Bun.file(
    new URL('../../../../spec/fixtures/a2ui-v1/snapshot.json', import.meta.url),
  ).json();
  const { surfaceId, catalogId } = messages[0].createSurface;
  const components = [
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
  const create = {
    version: '1.0' as const,
    createSurface: { surfaceId, catalogId },
  };
  const nodes = {
    version: '1.0' as const,
    updateComponents: { surfaceId, components },
  };
  for (const { length, accepted } of templatePathKeyLengths) {
    const dataModel = { rows: { ['あ'.repeat(length)]: { items: [{}] } } };
    const model = {
      version: '1.0' as const,
      updateDataModel: { surfaceId, path: '/', value: dataModel },
    };
    const inline = {
      ...create,
      createSurface: { ...create.createSurface, components, dataModel },
    };
    for (const [initial, update] of [
      [[], inline],
      [[create, nodes], model],
      [[create, model], nodes],
    ] as const) {
      const native = new A2uiSnapshot();
      const { state, snapshots } = setup();
      const replay = () => {
        const payload = state.renderPayload(prefix);
        try {
          return [...payload.messages];
        } finally {
          payload.release();
        }
      };
      for (const message of initial) {
        native.apply(message);
        state.apply(message);
      }
      const before = replay();
      const bytes = state.byteSize;
      const reserved = snapshots.usedBytes;
      if (accepted) {
        native.apply(update);
        state.apply(update);
        assert.deepEqual(
          replay(),
          JSON.parse(
            JSON.stringify(native.messages(), (key, value) =>
              key === 'surfaceId' ? prefix + value : value,
            ),
          ),
        );
      } else {
        assert.throws(() => native.apply(update), /resolved template path/);
        assert.throws(() => state.apply(update), { code: 'ProtocolError' });
        assert.deepEqual(replay(), before);
        assert.equal(state.byteSize, bytes);
        assert.equal(snapshots.usedBytes, reserved);
      }
      state.dispose();
      assert.equal(snapshots.usedBytes, 0);
    }
  }
});
