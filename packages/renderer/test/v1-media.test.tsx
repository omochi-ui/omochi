import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import type { ImagePolicy } from '@omochi-ui/core/browser';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import { createA2uiRenderer, SurfaceView } from '../src/a2ui.js';
import { createV1Catalog } from '../src/resources.js';
import type { BrowserImageScope } from '../src/images.js';

function renderMedia(
  policy: ImagePolicy,
  scopedImages = false,
  imageScope?: BrowserImageScope,
  clip = 'asset:clip',
  mediaBase = 'https://media.example/',
) {
  const catalog = createV1Catalog(policy);
  const renderer = createA2uiRenderer({ catalogs: [catalog], onMessage() {} });
  const container = document.createElement('div');
  const root = createRoot(container);
  const requests: string[] = [];
  const resolveResource = (uri: string) => {
    requests.push(uri);
    return uri.replace('asset:', mediaBase);
  };
  const text = '![label](https://media.example/markdown.png)';
  const log = '![log](report.png) **failed**';
  renderer.apply([
    {
      version: '1.0',
      createSurface: {
        surfaceId: 'main',
        catalogId: catalog.id,
        dataModel: { label: 'Ready', description: 'Description', hidden: true },
        components: [
          {
            id: 'root',
            component: 'Column',
            children: ['photo', 'video', 'audio', 'markdown', 'log', 'label'],
          },
          {
            id: 'photo',
            component: 'Image',
            url: 'asset:photo',
            '@accessibility': {
              label: 'Decorative',
              description: 'decoration',
              live: 'polite',
              hidden: { '@path': '/hidden' },
            },
          },
          {
            id: 'video',
            component: 'Video',
            url: clip,
            '@accessibility': { description: { '@path': '/description' } },
            posterUrl: 'asset:poster',
          },
          {
            id: 'audio',
            component: 'AudioPlayer',
            url: 'asset:sound',
            description: { '@path': '/description' },
            '@accessibility': { label: { '@path': '/description' } },
          },
          { id: 'markdown', component: 'Text', text },
          {
            id: 'log',
            component: 'Text',
            text: log,
            '@metadata': { extensions: { omochiMarkdown: false } },
          },
          { id: 'label', component: 'Text', text: { '@path': '/label' } },
        ],
      },
    },
  ]);
  const render = () =>
    flushSync(() =>
      root.render(
        <SurfaceView
          processor={renderer.processor}
          surfaceId="main"
          scopedImages={scopedImages}
          imageScope={imageScope}
          resolveResource={resolveResource}
        />,
      ),
    );
  render();
  return {
    container,
    requests,
    log,
    changeLabel(value: unknown, path = '/label') {
      flushSync(() =>
        renderer.apply([
          {
            version: '1.0',
            updateDataModel: { surfaceId: 'main', path, value },
          },
        ]),
      );
      render();
    },
    dispose() {
      flushSync(() => root.unmount());
      renderer.close();
    },
  };
}

test('1.0 Image shares dynamic accessibility across URL, canvas and fallback views', (t) => {
  for (const policy of ['native', 'hub', 'sdk-png'] as const) {
    const view = renderMedia(policy);
    t.after(view.dispose);
    for (const hidden of [true, false]) {
      if (!hidden) view.changeLabel(false, '/hidden');
      const images = view.container.querySelectorAll(
        '[aria-label="Decorative"], img[alt="Decorative"]',
      );
      expect(images).toHaveLength(policy === 'native' ? 1 : 2);
      for (const image of images) {
        expect(image.getAttribute('aria-hidden')).toBe(String(hidden));
        expect(image.getAttribute('aria-description')).toBe('decoration');
        expect(image.getAttribute('aria-live')).toBe('polite');
      }
    }
  }
});

test('native 1.0 uses host media URLs and honors a plain text override', (t) => {
  const view = renderMedia('native');
  t.after(view.dispose);
  expect(view.container.querySelector('video')?.getAttribute('poster')).toBe(
    'https://media.example/poster',
  );
  expect(view.container.querySelector('video')?.src).toBe(
    'https://media.example/clip',
  );
  expect(view.container.querySelector('audio')?.src).toBe(
    'https://media.example/sound',
  );
  expect(
    view.container.querySelector('img[alt=label]')?.getAttribute('src'),
  ).toBe('https://media.example/markdown.png');
  expect(view.container.querySelector('img')?.src).toBe(
    'https://media.example/photo',
  );
  expect(view.container.textContent).toContain('Description');
  expect(view.container.textContent).toContain(view.log);
  expect(view.requests).not.toContain('report.png');
});

test('protocol-relative URLs never reach native media attributes after host resolution', (t) => {
  const view = renderMedia(
    'native',
    false,
    undefined,
    '//media.example/clip.mp4',
    '//media.example/',
  );
  t.after(view.dispose);
  const video = view.container.querySelector('video')!;
  const audio = view.container.querySelector('audio')!;
  expect(video.hasAttribute('src')).toBe(false);
  expect(video.hasAttribute('poster')).toBe(false);
  expect(audio.hasAttribute('src')).toBe(false);
  expect(view.container.querySelector('img')?.hasAttribute('src')).toBe(false);
});

test('scoped Markdown never falls back to URL fetching when scopes are missing or expired', (t) => {
  const expired: BrowserImageScope = {
    signal: AbortSignal.abort(),
    async load() {
      throw new Error('expired');
    },
  };
  for (const [policy, scoped, scope] of [
    ['native', true, undefined],
    ['native', true, expired],
    ['hub', false, undefined],
  ] as const) {
    const view = renderMedia(policy, scoped, scope);
    t.after(view.dispose);
    expect(view.container.querySelector('img')).toBeNull();
    expect(view.container.querySelectorAll('canvas')).toHaveLength(2);
    expect(view.requests).not.toContain('https://media.example/markdown.png');
  }
});

test('direct 1.0 never calls the host resolver for media or Markdown', (t) => {
  const view = renderMedia('sdk-png');
  t.after(view.dispose);
  expect(view.requests).toEqual([]);
  expect(view.container.querySelector('audio,video,img')).toBeNull();
  expect(view.container.querySelectorAll('canvas')).toHaveLength(2);
});

test('dynamic Text renders compact JSON and leaves sibling views mounted', (t) => {
  const view = renderMedia('native');
  t.after(view.dispose);
  const audio = view.container.querySelector('audio');
  expect(view.container.textContent).toContain('Ready');
  for (const value of [
    { toString: 'not a method' },
    { name: 'Tea' },
    ['Tea'],
  ]) {
    view.changeLabel(value);
    expect(view.container.textContent).not.toContain('Ready');
    expect(view.container.textContent).toContain(JSON.stringify(value));
    expect(view.container.textContent).not.toContain('[object Object]');
    expect(view.container.querySelector('audio')).toBe(audio);
  }
  view.changeLabel(42);
  expect(view.container.textContent).toContain('42');
  view.changeLabel(false);
  expect(view.container.textContent).toContain('false');
});

test('a native video resolves a poster even when the clip URL is unchanged', (t) => {
  const view = renderMedia(
    'native',
    false,
    undefined,
    'https://media.example/video',
  );
  t.after(view.dispose);
  expect(view.container.querySelector('video')?.getAttribute('poster')).toBe(
    'https://media.example/poster',
  );
});

test('dynamic media labels survive updates on players and unavailable notices', (t) => {
  for (const policy of ['native', 'hub'] as const) {
    const view = renderMedia(policy);
    t.after(view.dispose);
    const media = () =>
      policy === 'native'
        ? view.container.querySelectorAll('video, audio')
        : view.container.querySelectorAll('span[role=status]');
    const [video, audio] = media();
    expect(audio?.getAttribute('aria-label')).toBe('Description');
    view.changeLabel({ label: 'invalid' }, '/description');
    expect(media()[1]).toBe(audio);
    expect(audio?.getAttribute('aria-label')).toBe('{"label":"invalid"}');
    expect(video?.getAttribute('aria-description')).toBe('{"label":"invalid"}');
    expect(view.container.textContent).not.toContain('Description');
    expect(view.container.textContent).toContain('Ready');
  }
});
