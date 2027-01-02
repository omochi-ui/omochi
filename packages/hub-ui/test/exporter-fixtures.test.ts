import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import type { ClientMessage, LiveSession } from '@omochi-ui/core/browser';
import type { A2uiMessage } from '@omochi-ui/core/browser';
import {
  createA2uiRenderer,
  resourceCatalog,
  SurfaceView,
} from '@omochi-ui/renderer';
import { createElement } from 'react';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import { createA2uiSession } from '../src/renderer/session.js';

const fixture = await Bun.file(
  new URL('../../../spec/fixtures/exporters.json', import.meta.url),
).json();

for (const mode of ['standalone', 'dashboard']) {
  test(`exporter wire fixtures display and dispatch through ${mode}`, async (t) => {
    const actions: ClientMessage[] = [];
    let applyToDashboard!: Parameters<LiveSession['attachRenderer']>[0];
    const source: LiveSession = {
      imagePolicy: 'native',
      subscribe: () => () => {},
      attachRenderer: (apply) => {
        applyToDashboard = apply;
      },
      start: async () => {},
      stop: async () => {},
      setServices: () => {},
      retry: async () => {},
      action: async (_lease, message) => {
        actions.push(message);
      },
      image: async () => {
        throw Error('Unexpected resource request');
      },
    };
    const dashboard = createA2uiSession(source);
    const renderer = createA2uiRenderer({
      catalogs: [resourceCatalog],
      onMessage: (m) => actions.push(m),
    });
    t.after(() => dashboard.close());
    t.after(() => renderer.close());
    const processor =
      mode === 'standalone'
        ? renderer.processor
        : dashboard.getSnapshot().processor!;
    const container = document.createElement('div');
    document.body.append(container);
    t.after(() => container.remove());
    const root = createRoot(container);
    t.after(() => flushSync(() => root.unmount()));
    async function content(surfaceId: string) {
      flushSync(() =>
        root.render(createElement(SurfaceView, { processor, surfaceId })),
      );
      await Bun.sleep(0);
      return container.innerHTML;
    }
    function feed(messages: A2uiMessage[]) {
      if (mode === 'standalone') return renderer.apply(messages);
      for (const message of messages) {
        const id =
          'createSurface' in message ? message.createSurface.surfaceId : null;
        const lease = id
          ? { id, surfaceId: id, signal: new AbortController().signal }
          : undefined;
        expect(
          applyToDashboard({
            kind: 'update',
            service: 'fixture',
            epoch: 1,
            message,
            lease,
          }),
        ).toEqual({ ok: true });
      }
    }
    const inbox = fixture.webhook;
    feed(inbox.empty);
    expect(await content('main')).toContain('Waiting for notifications');
    for (const [provider, headline, detail] of [
      [
        'github',
        'refs/heads/main',
        'Add soup recipe with &amp; in the XML feed',
      ],
      ['grafana', 'Kitchen temperatures', 'Fridge back in range'],
    ] as const) {
      feed(inbox[provider]);
      expect(await content('main')).toContain(headline);
      const expected = inbox[provider + 'Action'].action;
      const button = [...container.querySelectorAll('button')].find((b) =>
        b.textContent.includes(headline),
      );
      expect(button).toBeDefined();
      button!.click();
      await Promise.resolve();
      const { timestamp: _time, ...attributes } = expected;
      expect(actions.splice(0)).toMatchObject([
        { version: '1.0', action: attributes },
      ]);
      feed(inbox[provider + 'Details']);
      await content('main');
      expect(container.textContent).toContain(detail);
      if (provider === 'github') {
        const compare = container.querySelector('a');
        expect(compare?.textContent).toBe('Compare changes');
        expect(compare?.getAttribute('href')).toBe(
          'https://github.com/octo/kitchen/compare/123...456',
        );
      } else {
        expect(container.textContent).toContain('---');
        expect(container.querySelector('hr')).toBeNull();
      }
    }
    feed(fixture.training.initial);
    expect(await content('Training')).toContain('Epoch: 1');
    feed(fixture.training.update);
    expect(await content('Training')).toContain('Epoch: 2');
    expect(await content('GPU')).toContain('512 / 1024 MiB');
    expect(await content('Step timing')).toContain('backward: 4.000 ms');
  });
}
