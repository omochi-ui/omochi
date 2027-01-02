import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from '@omochi-ui/core/testing';

import { A2uiSnapshot } from '../src/node/snapshot.js';
import { ReceiveQueue } from '../src/receive-queue.js';
import type { A2UIMessage, JsonObject } from '../src/index.js';

const fixture = JSON.parse(
  readFileSync(
    new URL('../../../../spec/fixtures/snapshot.json', import.meta.url),
    'utf8',
  ),
) as {
  messages: A2UIMessage[];
  snapshot: JsonObject[];
};

test('materializes the shared snapshot fixture', () => {
  const snapshot = new A2uiSnapshot();
  for (const message of fixture.messages) snapshot.apply(message);
  assert.deepEqual(snapshot.messages(), fixture.snapshot);
});

test('deletion retires only the queued actions of that surface generation', () => {
  const snapshot = new A2uiSnapshot();
  const queue = new ReceiveQueue<JsonObject>();
  function open(surfaceId: string) {
    snapshot.apply({
      version: '1.0',
      createSurface: {
        surfaceId,
        catalogId: 'test',
        components: [{ id: 'go', component: 'Button' }],
      },
    });
    const frame = {
      version: '1.0',
      action: {
        surfaceId,
        sourceComponentId: 'go',
        name: 'go',
        timestamp: '2026-11-03T00:00:00Z',
        context: {},
      },
    };
    assert.ok(snapshot.checkClient(frame));
    queue.push(frame);
    return frame;
  }
  const old = open('main');
  const other = open('other');
  assert.ok(snapshot.isCurrent(old));
  snapshot.apply(
    { version: '1.0', deleteSurface: { surfaceId: 'main' } },
    queue,
  );
  const current = open('main');
  assert.equal(snapshot.deletionEpoch, 1);
  assert.equal(snapshot.isCurrent(old), false);
  assert.ok(snapshot.isCurrent(other));
  assert.ok(snapshot.isCurrent(current));
  assert.equal(queue.shift(), other);
  assert.equal(queue.shift(), current);
  assert.equal(queue.length, 0);
});
