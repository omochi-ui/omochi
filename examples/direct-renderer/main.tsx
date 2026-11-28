import React, { useSyncExternalStore } from 'react';
import { createRoot } from 'react-dom/client';
import { CallbackTransport, type JsonObject } from '@omochi-ui/sdk';
import { createA2uiRenderer, RendererSurface } from '@omochi-ui/renderer/a2ui';
import { resourceCatalog } from '@omochi-ui/renderer';
import { isA2uiMessage } from '@omochi-ui/renderer';
import '@omochi-ui/renderer/styles.css';
import './style.css';
import { startExample } from './app';

const status = document.getElementById('status')!;
let send: (message: unknown) => void = () => {};
const renderer = createA2uiRenderer({
  catalogs: [resourceCatalog],
  onMessage: (message) => send(message),
});
function View() {
  const ids = useSyncExternalStore(renderer.subscribe, renderer.getSnapshot);
  return (
    <>
      {ids.map((id) => (
        <RendererSurface key={id} renderer={renderer} surfaceId={id} />
      ))}
    </>
  );
}
const root = createRoot(document.getElementById('root')!);
root.render(<View />);
let dispose: () => void;
if (new URLSearchParams(location.search).get('mode') === 'websocket') {
  let socket: WebSocket;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const connect = () => {
    status.textContent = 'Connecting…';
    socket = new WebSocket(
      `${location.protocol === 'https:' ? 'wss:' : 'ws:'}//${location.host}/ws`,
    );
    socket.onopen = () => {
      status.textContent = 'Connected directly to SDK';
    };
    socket.onmessage = (event) => {
      const message: unknown = JSON.parse(event.data);
      if (isA2uiMessage(message)) renderer.apply([message]);
    };
    socket.onclose = () => {
      renderer.reset();
      status.textContent = 'Disconnected';
      timer = setTimeout(connect, 1000);
    };
    send = (message) => {
      if (socket.readyState === WebSocket.OPEN)
        socket.send(JSON.stringify(message));
    };
  };
  connect();
  dispose = () => {
    clearTimeout(timer);
    socket.onopen = null;
    socket.onmessage = null;
    socket.onclose = null;
    socket.close();
    renderer.reset();
  };
  window.addEventListener('pagehide', (event) => {
    if (event.persisted) dispose();
  });
  window.addEventListener('pageshow', (event) => {
    if (event.persisted) connect();
  });
} else {
  const queue: JsonObject[] = [];
  let wake: (() => void) | undefined;
  let stopped = false;
  send = (message) => {
    queue.push(structuredClone(message) as JsonObject);
    wake?.();
  };
  const transport = new CallbackTransport(
    async (message) => {
      if (isA2uiMessage(message)) renderer.apply([structuredClone(message)]);
    },
    async function* () {
      while (!stopped) {
        if (queue.length) yield queue.shift()!;
        else
          await new Promise<void>((resolve) => {
            wake = resolve;
          });
      }
    },
  );
  const running = startExample(transport);
  void running.catch((error) => {
    status.textContent = String(error);
  });
  status.textContent = 'SDK and renderer run in this browser';
  dispose = () => {
    stopped = true;
    wake?.();
    transport.stopReceiving();
  };
}
window.addEventListener('pagehide', (event) => {
  if (event.persisted) return;
  dispose();
  root.unmount();
  renderer.close();
});
