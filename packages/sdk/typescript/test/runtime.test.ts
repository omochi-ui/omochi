import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from '@omochi-ui/core/testing';
import { parseClientFrame } from '@omochi-ui/core';

import {
  schema,
  App,
  CallbackTransport,
  DeclarationError,
  ProtocolError,
  WebSocketTransport,
  type JsonObject,
} from '../src/index.js';

const fixture = JSON.parse(
  readFileSync(
    new URL('../../../../spec/fixtures/basic.json', import.meta.url),
    'utf8',
  ),
) as {
  initialMessages: JsonObject[];
  action: JsonObject;
  afterActionMessages: JsonObject[];
};
const clientErrors = JSON.parse(
  readFileSync(
    new URL('../../../../spec/fixtures/client-errors.json', import.meta.url),
    'utf8',
  ),
) as { reports: JsonObject[]; invalid: JsonObject[] };

function messagesTransport(messages: JsonObject[], sent: JsonObject[] = []) {
  return new CallbackTransport(
    async (message) => {
      sent.push(message);
    },
    async function* () {
      yield* messages;
    },
  );
}

test('manual sends reject empty surface IDs before writing', async () => {
  const { StdioTransport } = await import('../src/node/index.js');
  const sent: JsonObject[] = [];
  const writes: string[] = [];
  const transports = [
    messagesTransport([], sent),
    new WebSocketTransport({
      send: (text) => writes.push(text),
      async *[Symbol.asyncIterator]() {},
    }),
    new StdioTransport(),
  ];
  for (const transport of transports) {
    await assert.rejects(
      transport.send({ version: 'v0.9', deleteSurface: { surfaceId: '' } }),
      /nonempty string/,
    );
    transport.stopReceiving();
  }
  assert.deepEqual(sent, []);
  assert.deepEqual(writes, []);
});

function makeRuntime(version: 'v0.9' | '1.0' = 'v0.9') {
  const state = { temperature: 50, result: null as string | null };
  const app = new App(state, undefined, undefined, version);
  const run = app.action(
    'run',
    schema.object({ temperature: schema.number() }),
    async (input, context) => {
      await context.update((current) => {
        current.temperature = input.temperature;
        current.result = `Result: ${input.temperature}`;
      });
    },
  );
  app.surface('main', (ui, current) => {
    const form = ui.local('form', { temperature: current.temperature });
    ui.text('Hello', { key: 'hello' });
    ui.slider('temperature', 0, 100, {
      bind: form.field('temperature').bind(),
    });
    ui.button(
      'Run',
      run.call({ temperature: form.field('temperature').value() }),
    );
    if (current.result) ui.text(current.result, { key: 'result' });
  });
  return { runtime: app.build(), state };
}

test('matches the shared State/Surface/Action fixture', async () => {
  const { runtime, state } = makeRuntime();
  assert.deepEqual(runtime.render(), fixture.initialMessages);
  assert.deepEqual(
    await runtime.handle(fixture.action),
    fixture.afterActionMessages,
  );
  assert.equal(state.temperature, 75);
});

test('client error reports allow subsequent actions through the receive loop', async () => {
  for (const report of clientErrors.reports) {
    assert.equal(parseClientFrame(JSON.stringify(report), false).ok, true);
    const { runtime, state } = makeRuntime();
    assert.deepEqual(await runtime.handle(report), []);
    const sent: JsonObject[] = [];
    await runtime.start(messagesTransport([report, fixture.action], sent));
    assert.equal(state.temperature, 75);
    assert.deepEqual(sent.slice(1), [
      ...fixture.initialMessages,
      ...fixture.afterActionMessages,
    ]);
  }
});

test('malformed client reports and unknown messages still stop the receive loop', async () => {
  for (const message of clientErrors.invalid) {
    const { runtime, state } = makeRuntime();
    await assert.rejects(runtime.handle(message), ProtocolError);
    await assert.rejects(
      runtime.start(messagesTransport([message, fixture.action])),
      ProtocolError,
    );
    assert.equal(state.temperature, 50);
  }
});

test('client reports do not mask subsequent handler failures', async () => {
  for (const failure of [
    new Error('handler failed'),
    new ProtocolError('handler failed'),
  ]) {
    const app = new App({});
    let calls = 0;
    app.action('fail', schema.literal(null), () => {
      calls++;
      throw failure;
    });
    const action = { type: 'invoke', action: 'fail' };
    await assert.rejects(
      app
        .build()
        .start(messagesTransport([...clientErrors.reports, action, action])),
      (error) => error === failure,
    );
    assert.equal(calls, 1);
  }
});

test('invokes a typed action without a Surface', async () => {
  const state = { value: 0 };
  const app = new App(state);
  app.action(
    'set',
    schema.object({ value: schema.number() }),
    async (input, context) =>
      context.update((current) => {
        current.value = input.value;
      }),
  );
  const runtime = app.build();
  assert.deepEqual(
    await runtime.handle({
      type: 'invoke',
      action: 'set',
      input: { value: 7 },
    }),
    [],
  );
  assert.equal(state.value, 7);
});

test('keeps local drafts across rerenders and resets only on resetKey changes', async () => {
  const state = { title: 'one', revision: 0 };
  const app = new App(state);
  app.surface('main', (ui, current) => {
    const form = ui.local(
      'form',
      { draft: current.title },
      { resetKey: current.revision },
    );
    ui.textField('draft', { label: 'Draft', bind: form.field('draft').bind() });
  });
  const runtime = app.build();
  runtime.render();
  assert.deepEqual(
    await runtime.update((current) => {
      current.title = 'two';
    }),
    [],
  );
  const reset = await runtime.update((current) => {
    current.revision++;
  });
  assert.deepEqual(reset, [
    {
      version: 'v0.9',
      updateDataModel: {
        surfaceId: 'main',
        path: '/$local/form',
        value: { draft: 'two' },
      },
    },
  ]);
});

test('updates every Surface through the same transaction', async () => {
  const state = { value: 0 };
  const app = new App(state);
  const increment = app.action(
    'increment',
    schema.literal(null),
    async (_input, context) =>
      context.update((current) => {
        current.value++;
      }),
  );
  app.surface('one', (ui, current) => {
    ui.text(String(current.value), { key: 'value' });
    ui.button('+', increment.call(null));
  });
  app.surface('two', (ui, current) => {
    ui.text(String(current.value), { key: 'value' });
  });
  const runtime = app.build();
  runtime.render('one');
  runtime.render('two');
  const messages = await runtime.invoke('increment', null);
  assert.deepEqual(
    new Set(
      messages.map(
        (message) => (message.updateComponents as JsonObject).surfaceId,
      ),
    ),
    new Set(['one', 'two']),
  );
});

test('coalesces concurrent external updates into one latest render', async () => {
  const state = { value: 0 };
  const app = new App(state);
  app.surface('main', (ui, current) =>
    ui.text(String(current.value), { key: 'value' }),
  );
  const runtime = app.build();
  runtime.render();
  const [first, second] = await Promise.all([
    runtime.update((current) => {
      current.value = 1;
    }),
    runtime.update((current) => {
      current.value = 2;
    }),
  ]);
  assert.deepEqual(first, second);
  assert.equal(
    ((first[0]!.updateComponents as JsonObject).components as JsonObject[])[0]!
      .text,
    '2',
  );
});

test('getSurface is a full observation independent of reconciliation history', async () => {
  const { runtime } = makeRuntime();
  runtime.render();
  const messages = await runtime.handle({
    type: 'getSurface',
    surface: 'main',
  });
  assert.equal(messages[0]!.createSurface !== undefined, true);
});

test('rejects duplicate component and local keys', () => {
  const app = new App({});
  app.surface('main', (ui) => {
    ui.local('x', {});
    ui.local('x', {});
  });
  assert.throws(() => app.build().render(), DeclarationError);
});

test('start sends a full snapshot even after pre-render and exposes lifecycle', async () => {
  const { runtime } = makeRuntime();
  runtime.render();
  const sent: JsonObject[] = [];
  const transport = {
    capabilities: new Set<string>(),
    async send(message: JsonObject) {
      sent.push(message);
    },
    async *[Symbol.asyncIterator]() {},
  };
  await runtime.start(transport);
  assert.deepEqual(sent[0], { omochi: 'resources/1', kind: 'hello' });
  assert.equal(sent[1]!.createSurface !== undefined, true);
  await runtime.ready();
  await runtime.waitClosed();
});

const readV1 = (file: string) =>
  JSON.parse(
    readFileSync(
      new URL(
        '../../../../spec/fixtures/a2ui-v1/' + file + '.json',
        import.meta.url,
      ),
      'utf8',
    ),
  );

test('1.0 App preserves version across startup, rejects cross-version actions and dispatches typed input', async () => {
  const { runtime, state } = makeRuntime('1.0');
  const basic = readV1('basic');
  const [action] = readV1('actions');
  const invalid = {
    ...action,
    action: { ...action.action, sourceComponentId: 'missing' },
  };
  const direct = makeRuntime('1.0');
  await assert.rejects(direct.runtime.handle(invalid), ProtocolError);
  assert.equal(direct.state.temperature, 50);
  const first = await direct.runtime.handle(action);
  assert.ok(first[0]?.createSurface);
  assert.equal(direct.state.temperature, 75);
  await assert.rejects(direct.runtime.handle(invalid), ProtocolError);
  assert.equal(direct.runtime.appRevision, 1);
  const receiving = makeRuntime('1.0');
  await assert.rejects(
    receiving.runtime.start(messagesTransport([invalid])),
    ProtocolError,
  );
  assert.equal(receiving.state.temperature, 50);
  await assert.rejects(
    runtime.handle({ action: action.action }),
    ProtocolError,
  );
  for (const fields of [
    { surfaceId: 'missing' },
    { metadata: { extensions: [] } },
    { metadata: { extensions: { '1': true } } },
  ])
    await assert.rejects(
      runtime.handle({ ...action, action: { ...action.action, ...fields } }),
      ProtocolError,
    );
  assert.equal(state.temperature, 50);
  action.action.metadata = { extensions: { trace: 'abc' } };
  assert.deepEqual(runtime.surface(), basic.initialMessages);
  await assert.rejects(
    runtime.handle({ ...action, version: 'v0.9' }),
    ProtocolError,
  );
  await assert.rejects(
    runtime.handle({ ...action, action: { ...action.action, unknown: true } }),
    ProtocolError,
  );
  const sent: JsonObject[] = [];
  await runtime.start(messagesTransport([action], sent));
  assert.deepEqual(sent.slice(1), [
    ...basic.initialMessages,
    ...basic.afterActionMessages,
  ]);
  assert.equal(state.temperature, 75);
});

for (const replace of ['removed', 'reassigned', 'text'])
  test(`a queued click is stale only in the receive loop (replacement: ${replace})`, async () => {
    const state = { calls: [] as string[] };
    const app = new App(state, undefined, undefined, '1.0');
    const hit = app.action('hit', schema.string(), async (input, context) => {
      await context.update((state) => {
        state.calls.push(input);
      });
    });
    const cancel = app.action('cancel', schema.string(), () => {
      assert.fail('stale click was redirected');
    });
    for (const id of ['main', 'sibling'])
      app.surface(id, (ui, state) => {
        ui.text('Ready', { key: 'title' });
        if (id === 'sibling' || !state.calls.length)
          ui.button('Hit', hit.call(id), { key: 'go' });
        else if (replace === 'text') ui.text('Done', { key: 'go' });
        else if (replace === 'reassigned')
          ui.button('Cancel', cancel.call(id), { key: 'go' });
      });
    const [main, sibling] = readV1('basic').queuedClicks;
    const runtime = app.build();
    const unknown = { ...main, action: { ...main.action, name: 'unknown' } };
    await runtime.start(messagesTransport([unknown, main, main, sibling]));
    assert.deepEqual(state.calls, ['main', 'sibling']);
    await assert.rejects(runtime.handle(main), ProtocolError);
  });

test('a queued update cannot consume the first render before hello', async () => {
  const { runtime } = makeRuntime('1.0');
  const sent: unknown[] = [];
  const pending = runtime.update((s) => {
    s.temperature = 75;
  });
  await Promise.resolve();
  await runtime.start(
    new CallbackTransport(
      async (m) => {
        sent.push(m);
      },
      async function* () {
        yield* [];
      },
    ),
  );
  await pending;
  assert.deepEqual(sent[0], { omochi: 'resources/1', kind: 'hello' });
  assert.ok('createSurface' in (sent[1] as object));
});
test('updates during initial publication retain stale click history', async () => {
  const app = new App({ visible: false }, undefined, undefined, '1.0');
  const hit = app.action('hit', schema.string(), () => {
    assert.fail('removed button');
  });
  app.surface('main', (ui, state) => {
    ui.text('Ready', { key: 'title' });
    if (state.visible) ui.button('Hit', hit.call('main'), { key: 'go' });
  });
  const runtime = app.build();
  let resume!: () => void, published!: () => void, receive!: () => void;
  const gate = new Promise<void>((resolve) => (resume = resolve)),
    sending = new Promise<void>((resolve) => (published = resolve)),
    ready = new Promise<void>((resolve) => (receive = resolve));
  const started = runtime.start(
    new CallbackTransport(
      async (message) => {
        if ('createSurface' in message) {
          published();
          await gate;
        }
      },
      async function* () {
        await ready;
        yield readV1('basic').queuedClicks[0];
      },
    ),
  );
  await sending;
  const updated = runtime.update((state) => {
    state.visible = true;
  });
  await Promise.resolve();
  resume();
  await updated;
  await runtime.update((state) => {
    state.visible = false;
  });
  receive();
  await started;
});
