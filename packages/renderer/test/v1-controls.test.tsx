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

test('a labelled Row or Column renders a single accessible group', (t) => {
  for (const component of ['Row', 'Column']) {
    const view = render([
      {
        id: 'root',
        component,
        children: ['item'],
        '@accessibility': { label: 'Groceries' },
      },
      { id: 'item', component: 'Text', text: 'Tea' },
    ]);
    t.after(view.dispose);
    const groups = view.container.querySelectorAll('[aria-label="Groceries"]');
    expect(groups).toHaveLength(1);
    expect(groups[0]!.getAttribute('role')).toBe('group');
    expect(groups[0]!.textContent).toBe('Tea');
  }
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

test('editing the clock preserves seconds and the offset through submission', async (t) => {
  for (const [date, suffix] of [
    ['2026-12-20T', ':35.9+09:00'],
    ['2026-12-20T', ':00-03:30'],
    ['2026-12-20T', ':00Z'],
    ['2026-12-20T', ':00z'],
    ['2026-12-20T', ':00'],
    ['2026-12-20t', ':45+09:00'],
    ['2026-12-20 ', ':45.9+09'],
    ['2026-12-20T', ':45+09'],
    ['', ':45+09'],
    ['', ':00+09:00'],
    ['', ':45.987Z'],
    ['', ''],
  ] as const) {
    const original = date + '17:20' + suffix;
    const view = render(
      [
        { id: 'root', component: 'Column', children: ['when', 'save'] },
        {
          id: 'when',
          component: 'DateTimeInput',
          enableDate: !!date,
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
      { date: original },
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
    if (date) {
      expect(
        view.container.querySelector<HTMLInputElement>('input[type=date]')!
          .value,
      ).toBe('2026-12-20');
      change(time, '');
      await settle();
      expect(time.value).toBe('');
      expect(view.model.get('/date')).toBe(original);
    }
    change(time, '17:42');
    await settle();
    expect(time.value).toBe('17:42');
    const edited = date + '17:42' + suffix;
    expect(view.model.get('/date')).toBe(edited);
    view.container.querySelector('button')!.click();
    await Promise.resolve();
    expect(view.sent).toHaveLength(1);
    expect(view.sent[0]).toMatchObject({
      action: { context: { input: edited } },
    });
    if (!date) continue;
    const calendar =
      view.container.querySelector<HTMLInputElement>('input[type=date]')!;
    change(calendar, '');
    await settle();
    expect(calendar.value).toBe('');
    expect(view.model.get('/date')).toBe(edited);
    change(time, '17:43');
    await settle();
    expect(view.model.get('/date')).toBe(edited);
    view.container.querySelector('button')!.click();
    await Promise.resolve();
    expect(view.sent[1]).toMatchObject({
      action: { context: { input: edited } },
    });
    change(calendar, '2026-12-21');
    await settle();
    expect(view.model.get('/date')).toBe(
      '2026-12-21' + date.at(-1) + '17:43' + suffix,
    );
    flushSync(() => view.model.set('/date', original));
    await settle();
    expect(calendar.value).toBe('2026-12-20');
    expect(time.value).toBe('17:20');
    for (const day of ['2027-01-10', '2027-01-11']) {
      change(calendar, day);
      await settle();
      expect(time.value).toBe('17:20');
      expect(view.model.get('/date')).toBe(
        day + date.at(-1) + '17:20' + suffix,
      );
    }
  }
});
