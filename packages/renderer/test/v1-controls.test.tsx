import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import { createA2uiRenderer, SurfaceView } from '../src/a2ui.js';
import { createV1Catalog } from '../src/resources.js';

function render(
  components: { id: string; component: string; [key: string]: unknown }[],
  dataModel: Record<string, unknown> = {},
) {
  const catalog = createV1Catalog('native');
  const sent: unknown[] = [];
  const renderer = createA2uiRenderer({
    catalogs: [catalog],
    onMessage: (message) => sent.push(message),
  });
  const container = document.body.appendChild(document.createElement('div'));
  const root = createRoot(container);
  renderer.apply([
    {
      version: '1.0',
      createSurface: {
        surfaceId: 'main',
        catalogId: catalog.id,
        components,
        dataModel,
      },
    },
  ]);
  flushSync(() =>
    root.render(
      <SurfaceView processor={renderer.processor} surfaceId="main" />,
    ),
  );
  return {
    container,
    sent,
    model: renderer.processor.model.getSurface('main')!.dataModel,
    dispose() {
      flushSync(() => root.unmount());
      renderer.close();
      container.remove();
    },
  };
}

test('a markerless template List labels one list with a listitem for every row', (t) => {
  const view = render(
    [
      {
        id: 'root',
        component: 'List',
        children: { path: '/rows', componentId: 'item' },
        '@accessibility': { label: 'Groceries' },
      },
      { id: 'item', component: 'Text', text: { '@path': 'name' } },
    ],
    { rows: [{ name: 'Tea' }, { name: 'Coffee' }] },
  );
  t.after(view.dispose);
  const lists = view.container.querySelectorAll('[role=list]');
  expect(lists).toHaveLength(1);
  expect(lists[0]!.getAttribute('aria-label')).toBe('Groceries');
  expect(
    view.container.querySelectorAll('[aria-label="Groceries"]'),
  ).toHaveLength(1);
  expect(
    [...lists[0]!.querySelectorAll('[role=listitem]')].map(
      (item) => item.textContent,
    ),
  ).toEqual(['Tea', 'Coffee']);
});

test('native media elements participate in weighted rows and columns', (t) => {
  for (const component of ['Row', 'Column']) {
    const view = render([
      { id: 'root', component, children: ['video1', 'video2', 'sound'] },
      {
        id: 'video1',
        component: 'Video',
        url: 'https://media.example/a.mp4',
        weight: 1,
      },
      {
        id: 'video2',
        component: 'Video',
        url: 'https://media.example/b.mp4',
        weight: 2,
      },
      {
        id: 'sound',
        component: 'AudioPlayer',
        url: 'https://media.example/song.mp3',
        weight: 3,
      },
    ]);
    t.after(view.dispose);
    const elements = [
      ...view.container.querySelectorAll('video'),
      view.container.querySelector('audio')!.parentElement!,
    ];
    expect(elements.map((el) => el.style.flexGrow)).toEqual(['1', '2', '3']);
    for (const element of elements) {
      expect(parseFloat(element.style.flexBasis)).toBe(0);
      expect(parseFloat(element.style.minWidth)).toBe(0);
    }
  }
});

test('editing a combined date and time preserves its UTC offset through submission', async (t) => {
  for (const zone of ['+09:00', '-03:30', 'Z', '']) {
    const view = render(
      [
        { id: 'root', component: 'Column', children: ['when', 'save'] },
        {
          id: 'when',
          component: 'DateTimeInput',
          enableDate: true,
          enableTime: true,
          value: { '@path': '/date' },
        },
        {
          id: 'save',
          component: 'Button',
          child: 'label',
          action: {
            event: { name: 'save', context: { input: { '@path': '/date' } } },
          },
        },
        { id: 'label', component: 'Text', text: 'Save' },
      ],
      { date: '2026-12-20T17:20:00' + zone },
    );
    t.after(view.dispose);
    const settle = () =>
      Promise.all(
        [
          ...view.container.querySelectorAll<
            HTMLElement & { updateComplete?: Promise<unknown> }
          >('*'),
        ].map((node) => node.updateComplete),
      );
    await settle();
    const change = (input: HTMLInputElement, value: string) =>
      flushSync(() => {
        input.value = value;
        input.dispatchEvent(new Event('change', { bubbles: true }));
      });
    const time =
      view.container.querySelector<HTMLInputElement>('input[type=time]')!;
    expect(time.value).toBe('17:20');
    change(time, '');
    await settle();
    expect(time.value).toBe('');
    expect(view.model.get('/date')).toBe('2026-12-20T17:20:00' + zone);
    change(time, '17:42');
    await settle();
    const edited = '2026-12-20T17:42:00' + zone;
    expect(view.model.get('/date')).toBe(edited);
    view.container.querySelector('button')!.click();
    await Promise.resolve();
    expect(view.sent).toHaveLength(1);
    expect(view.sent[0]).toMatchObject({
      action: { context: { input: edited } },
    });
    change(
      view.container.querySelector<HTMLInputElement>('input[type=date]')!,
      '2026-12-21',
    );
    await settle();
    expect(view.model.get('/date')).toBe('2026-12-21T17:42:00' + zone);
  }
});
