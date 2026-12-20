import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import { createA2uiRenderer, SurfaceView } from '../src/a2ui.js';
import { createV1Catalog } from '../src/resources.js';

test('Button checks input expression depth separately from bound data', async (t) => {
  const catalog = createV1Catalog('native');
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (message) => sent.push(message),
  });
  const container = document.body.appendChild(document.createElement('div'));
  const root = createRoot(container);
  t.after(() => {
    flushSync(() => root.unmount());
    renderer.close();
    container.remove();
  });
  function nested(value: unknown, levels: number) {
    for (let i = 0; i < levels; i++) value = { field: value };
    return value;
  }
  const button = (id: string, input: unknown) => ({
    id,
    component: 'Button',
    child: 'label',
    action: { event: { name: id, context: { input } } },
  });
  const merge = (levels: number) => ({
    '@call': 'omochiMergeObjects',
    args: { objects: [nested({ '@path': '/draft' }, levels)] },
  });
  const deep = nested('data', 101);
  renderer.apply([
    {
      version: '1.0',
      createSurface: {
        surfaceId: 'main',
        catalogId: catalog.id,
        dataModel: { draft: 'init', deep },
        components: [
          {
            id: 'root',
            component: 'Column',
            children: ['over', 'excess', 'limit', 'bound'],
          },
          button('over', merge(101)),
          // The merge call and its operand list contribute two levels.
          button('excess', merge(99)),
          button('limit', merge(98)),
          button('bound', { '@path': '/deep' }),
          { id: 'label', component: 'Text', text: 'Save' },
        ],
      },
    },
  ]);
  const surface = renderer.processor.model.getSurface('main')!;
  const errors: string[] = [];
  surface.onError.subscribe((error) => {
    errors.push(String(error.message));
  });
  flushSync(() =>
    root.render(
      <SurfaceView processor={renderer.processor} surfaceId="main" />,
    ),
  );
  const hosts = container.querySelectorAll<
    HTMLElement & { updateComplete: Promise<boolean> }
  >('a2ui-basic-button');
  await Promise.all(Array.from(hosts, (host) => host.updateComplete));
  const buttons = container.querySelectorAll('button');
  expect(buttons).toHaveLength(4);
  buttons[0]!.click();
  buttons[1]!.click();
  await Promise.resolve();
  expect(sent).toHaveLength(0);
  expect(errors).toHaveLength(2);
  for (const error of errors)
    expect(error).toContain('maximum expression depth');
  surface.dataModel.set('/draft', 'edited');
  buttons[2]!.click();
  buttons[3]!.click();
  await Promise.resolve();
  expect(sent).toHaveLength(2);
  expect(sent[0]).toMatchObject({
    action: { context: { input: nested('edited', 98) } },
  });
  expect(sent[1]).toMatchObject({ action: { context: { input: deep } } });
});
