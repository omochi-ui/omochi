import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import { createA2uiRenderer, SurfaceView } from '../src/a2ui.js';
import { resourceCatalog } from '../src/resources.js';

test('applications resolve arbitrary media schemes without an Omochi resource route', () => {
  const renderer = createA2uiRenderer({
    catalogs: [resourceCatalog],
    onMessage() {},
  });
  const container = document.createElement('div');
  const root = createRoot(container);
  try {
    renderer.apply([
      {
        version: 'v0.9',
        createSurface: { surfaceId: 'any/id', catalogId: resourceCatalog.id },
      },
      {
        version: 'v0.9',
        updateComponents: {
          surfaceId: 'any/id',
          components: [
            {
              id: 'root',
              component: 'Image',
              url: 'asset:photo',
              description: 'Custom asset',
            },
          ],
        },
      },
    ]);
    flushSync(() =>
      root.render(
        <SurfaceView
          processor={renderer.processor}
          surfaceId="any/id"
          resolveResource={(uri) =>
            uri === 'asset:photo' ? 'https://media.example/photo.png' : uri
          }
        />,
      ),
    );
    const html = container.innerHTML;
    expect(html).toContain('https://media.example/photo.png');
    expect(html).toContain('Custom asset');
    expect(html).not.toContain('asset:photo');
  } finally {
    flushSync(() => root.unmount());
    renderer.close();
  }
});
