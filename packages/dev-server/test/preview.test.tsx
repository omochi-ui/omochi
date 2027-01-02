import { expect } from 'bun:test';
import { test, type TestContext } from '@omochi-ui/core/testing';
import { createRoot } from 'react-dom/client';
import { act } from 'react';
import { Preview } from '../src/App.js';

class FakeSocket {
  static OPEN = 1;
  static instances: FakeSocket[] = [];
  readyState = 1;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null;
  sent: Record<string, unknown>[] = [];
  constructor(readonly url: string) {
    FakeSocket.instances.push(this);
  }
  close() {}
  send(value: string) {
    this.sent.push(JSON.parse(value));
  }
  push(value: unknown) {
    this.onmessage?.({ data: JSON.stringify(value) });
  }
}
const catalogId =
  'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json';

async function mount(t: TestContext) {
  const saved = globalThis.WebSocket;
  const actEnvironment = Object.getOwnPropertyDescriptor(
    globalThis,
    'IS_REACT_ACT_ENVIRONMENT',
  );
  Reflect.set(globalThis, 'IS_REACT_ACT_ENVIRONMENT', true);
  globalThis.WebSocket = FakeSocket as unknown as typeof WebSocket;
  FakeSocket.instances = [];
  const container = document.createElement('div');
  const root = createRoot(container);
  t.after(async () => {
    await act(async () => root.unmount());
    globalThis.WebSocket = saved;
    if (actEnvironment)
      Object.defineProperty(
        globalThis,
        'IS_REACT_ACT_ENVIRONMENT',
        actEnvironment,
      );
    else Reflect.deleteProperty(globalThis, 'IS_REACT_ACT_ENVIRONMENT');
  });
  await act(async () =>
    root.render(<Preview url="ws://localhost:5555/ws?custom=1" />),
  );
  const socket = FakeSocket.instances[0]!;
  await act(async () => socket.onopen?.());
  return { container, socket };
}

test('preview negotiates scoped images, ACKs updates, and revokes requests on replacement', async (t) => {
  const { container, socket } = await mount(t);
  expect(new URL(socket.url).searchParams.get('images')).toBe('1');
  expect(new URL(socket.url).searchParams.get('custom')).toBe('1');
  await act(async () => {
    socket.push({ omochi: 'images/1', kind: 'hello' });
    socket.push({
      omochi: 'images/1',
      kind: 'update',
      sequence: 1,
      handle: 'first',
      message: {
        version: 'v0.9',
        createSurface: { surfaceId: 'main', catalogId },
      },
    });
    socket.push({
      omochi: 'images/1',
      kind: 'update',
      sequence: 2,
      handle: 'first',
      message: {
        version: 'v0.9',
        updateComponents: {
          surfaceId: 'main',
          components: [
            { id: 'root', component: 'Column', children: ['image', 'text'] },
            {
              id: 'image',
              component: 'Image',
              url: 'https://example.com/private.png',
            },
            {
              id: 'text',
              component: 'Text',
              text: '![Markdown](https://example.com/markdown.png)',
            },
          ],
        },
      },
    });
  });
  expect(socket.sent.filter((message) => message.kind === 'ack')).toEqual([
    { omochi: 'images/1', kind: 'ack', sequence: 1 },
    { omochi: 'images/1', kind: 'ack', sequence: 2 },
  ]);
  expect(container.querySelector('img')).toBeNull();
  expect(socket.sent).toContainEqual(
    expect.objectContaining({
      kind: 'image',
      handle: 'first',
      uri: 'https://example.com/private.png',
    }),
  );
  expect(socket.sent).toContainEqual(
    expect.objectContaining({
      kind: 'image',
      handle: 'first',
      uri: 'https://example.com/markdown.png',
    }),
  );
  const request = socket.sent.find((message) => message.kind === 'image')!;
  await act(async () =>
    socket.push({
      omochi: 'images/1',
      kind: 'update',
      sequence: 3,
      handle: 'replacement',
      message: {
        version: 'v0.9',
        createSurface: { surfaceId: 'main', catalogId },
      },
    }),
  );
  expect(socket.sent.some((message) => message.kind === 'release')).toBe(false);
  await act(async () => {
    socket.push({
      omochi: 'images/1',
      kind: 'update',
      sequence: 4,
      handle: 'first',
      message: {
        version: 'v0.9',
        deleteSurface: { surfaceId: 'main' },
      },
    });
    socket.push({
      omochi: 'images/1',
      kind: 'update',
      sequence: 5,
      handle: 'replacement',
      message: {
        version: 'v0.9',
        createSurface: { surfaceId: 'main', catalogId },
      },
    });
  });
  expect(socket.sent).toContainEqual({
    omochi: 'images/1',
    kind: 'release',
    id: request.id,
  });
});

test('preview routes registered media through the owning Hub service or standalone bridge', async (t) => {
  const { container, socket } = await mount(t);
  const node = 'a'.repeat(64);
  const resource = 'b'.repeat(32);
  await act(async () => {
    for (const surfaceId of ['main', `${node}~media/main`]) {
      socket.push({ version: 'v0.9', createSurface: { surfaceId, catalogId } });
      socket.push({
        version: 'v0.9',
        updateComponents: {
          surfaceId,
          components: [
            {
              id: 'root',
              component: 'Video',
              url: `omochi://resources/${resource}`,
            },
          ],
        },
      });
    }
  });
  expect(
    [...container.querySelectorAll('video')].map((video) =>
      video.getAttribute('src'),
    ),
  ).toEqual([
    `http://localhost:5555/resources/_/${resource}`,
    `http://localhost:5555/resources/${node}~media/${resource}`,
  ]);
});
