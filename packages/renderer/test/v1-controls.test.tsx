import { throws } from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { expect, spyOn } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import * as core from '@omochi-ui/core/browser';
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
  const errors: string[] = [];
  renderer.processor.model.getSurface('main')!.onError.subscribe((error) => {
    errors.push(error.message);
  });
  const settle = () =>
    Promise.all(
      [
        ...container.querySelectorAll<
          HTMLElement & { updateComplete?: Promise<unknown> }
        >('*'),
      ].map((node) => node.updateComplete),
    );
  return {
    container,
    errors,
    settle,
    sent,
    replace(next: typeof components) {
      flushSync(() =>
        renderer.apply([
          {
            version: '1.0',
            updateComponents: { surfaceId: 'main', components: next },
          },
        ]),
      );
    },
    update(path: string, value: unknown) {
      flushSync(() =>
        renderer.apply([
          {
            version: '1.0',
            updateDataModel: { surfaceId: 'main', path, value },
          },
        ]),
      );
    },
    replaceBatch(...updates: (typeof components)[]) {
      flushSync(() =>
        renderer.apply(
          updates.map((components) => ({
            version: '1.0',
            updateComponents: { surfaceId: 'main', components },
          })),
        ),
      );
    },
    replaceAndUpdate(next: typeof components, path: string, value: unknown) {
      flushSync(() =>
        renderer.apply([
          {
            version: '1.0',
            updateComponents: { surfaceId: 'main', components: next },
          },
          {
            version: '1.0',
            updateDataModel: { surfaceId: 'main', path, value },
          },
        ]),
      );
    },
    model: renderer.processor.model.getSurface('main')!.dataModel,
    components: renderer.processor.model.getSurface('main')!.componentsModel,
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

const template = (id: string, componentId: string, path: string) => ({
  id,
  component: 'List',
  children: { componentId, path },
});

function editableRows(
  data: Record<string, unknown>,
  options: {
    inner?: string;
    path?: string;
    userMessage?: string;
  } = {},
) {
  const path = { '@path': options.path ?? '/selection' };
  const view = render(
    [
      template('root', options.inner ? 'inner' : 'row', '/items'),
      ...(options.inner ? [template('inner', 'row', options.inner)] : []),
      { id: 'row', component: 'Column', children: ['field', 'save'] },
      { id: 'field', component: 'TextField', label: 'Name', value: path },
      {
        id: 'save',
        component: 'Button',
        child: 'label',
        action: {
          event: {
            name: 'save',
            context: { input: path },
            ...(options.userMessage
              ? {
                  userMessage: {
                    '@call': 'formatString',
                    args: { value: options.userMessage },
                  },
                }
              : {}),
          },
        },
      },
      { id: 'label', component: 'Text', text: 'Save' },
    ],
    { selection: 'original', ...data },
  );
  return {
    ...view,
    inputs: () => [...view.container.querySelectorAll('input')],
    async edit(index: number, value: string) {
      await view.settle();
      flushSync(() => {
        const input = view.container.querySelectorAll('input')[index]!;
        input.value = value;
        input.dispatchEvent(new Event('input', { bubbles: true }));
      });
      await view.settle();
    },
    async save(index: number, input?: string, message?: string) {
      await view.settle();
      const count = view.sent.length;
      view.container.querySelectorAll('button')[index]!.click();
      await Promise.resolve();
      if (input === undefined) {
        expect(view.sent).toHaveLength(count);
        return;
      }
      expect(view.sent).toHaveLength(count + 1);
      expect(view.sent.at(-1)).toMatchObject({
        action: {
          context: { input },
          ...(message ? { userMessage: message } : {}),
        },
      });
    },
  };
}

test('a nested list keeps both occurrences of a repeated collection and row', async (t) => {
  const view = editableRows(
    { items: [{ id: 'A' }, { id: 'B' }] },
    { inner: '/items' },
  );
  t.after(view.dispose);
  await view.edit(1, 'A/B');
  await view.save(0);
  await view.save(1, 'A/B');
  await view.save(2);
  await view.save(3);
  view.update('/selection', 'original');
  await view.edit(0, 'A/A');
  await view.save(1);
  await view.save(0, 'A/A');
});

test('a collection rebind compares paths relative to the enclosing template row', async (t) => {
  const view = editableRows(
    {
      items: [{ id: 'A', options: [{ id: 'Red' }] }],
      options: [{ id: 'Green' }],
    },
    { inner: 'options' },
  );
  t.after(view.dispose);
  await view.edit(0, 'Red');
  view.replace([template('root', 'inner', 'items')]);
  await view.save(0, 'Red');
  view.replace([template('inner', 'row', '/items/0/options')]);
  await view.save(0, 'Red');
  view.replace([template('root', 'inner', '//items//')]);
  await view.edit(0, 'also red');
  await view.save(0, 'also red');
  view.replace([template('inner', 'row', '/options')]);
  await view.save(0, 'original');
});

for (const [message, expected] of [
  ['Row: ${@index()}', 'Row: 1'],
  ['Row: ${@index(offset: 1)}', 'Row: 2'],
  ['Row: ${formatString(value:/fmt)}', 'Row: B'],
] as const) {
  test(`a row-local message ignores edits in other rows (${message})`, async (t) => {
    const view = editableRows(
      { items: [{ name: 'A' }, { name: 'B' }], fmt: '${name}' },
      { path: 'name', userMessage: message },
    );
    t.after(view.dispose);
    await view.save(1, 'B', expected);
    await view.edit(0, 'A edited');
    await view.save(1, 'B', expected);
  });
}

for (const value of ["'${/items/0/name}'", '/fmt']) {
  test(`a nested format string cannot submit another row’s edit (${value})`, async (t) => {
    const view = editableRows(
      { items: [{ name: 'A' }, { name: 'B' }], fmt: '${/items/0/name}' },
      { path: 'name', userMessage: `Row: \${formatString(value:${value})}` },
    );
    t.after(view.dispose);
    await view.save(1, 'B', 'Row: A');
    await view.edit(0, 'edited');
    await view.save(1);
    await view.save(0, 'edited', 'Row: edited');
  });
}

test('equivalent list paths keep an incomplete time from submitting', async (t) => {
  const view = editableRows(
    { items: [{ when: '2026-12-20T17:20:35Z' }] },
    { path: 'when' },
  );
  t.after(view.dispose);
  const clock = (path: string) => ({
    id: 'field',
    component: 'DateTimeInput',
    enableDate: true,
    enableTime: true,
    value: { '@path': path },
  });
  view.replace([clock('when')]);
  await view.settle();
  const time =
    view.container.querySelector<HTMLInputElement>('input[type=time]')!;
  flushSync(() => {
    time.value = '';
    time.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await view.save(0);
  view.replace([
    {
      ...template('root', 'row', '/items/'),
      '@accessibility': { label: 'Appointments' },
    },
    clock('when/'),
  ]);
  await view.settle();
  expect(view.container.querySelector('input[type=time]')).toBe(time);
  expect(time.value).toBe('');
  await view.save(0);
  flushSync(() => {
    time.value = '17:42';
    time.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await view.save(0, '2026-12-20T17:42:35Z');
});

test('a sparse row keeps its edit through an unrelated confirmation', async (t) => {
  const view = editableRows({ items: [{ name: 'A' }], note: 'old' });
  t.after(view.dispose);
  flushSync(() => view.model.set('/items/3/name', 'D'));
  await view.edit(1, 'gap 1');
  flushSync(() => view.model.set('/note', 'edited'));
  view.update('/note', 'confirmed');
  await view.save(1, 'gap 1');
});

test('mounted map rows bind escaped keys and react to collection changes', async (t) => {
  const view = editableRows(
    { items: { 'tea/~': { name: 'Tea' }, coffee: { name: 'Coffee' } } },
    { path: 'name' },
  );
  t.after(view.dispose);
  await view.settle();
  expect(view.inputs().map((input) => input.value)).toEqual(['Tea', 'Coffee']);
  await view.edit(0, 'Green tea');
  expect(view.model.get('/items/tea~1~0/name')).toBe('Green tea');
  await view.save(0, 'Green tea');
  await view.save(1, 'Coffee');
  view.update('/items', [{ name: 'Water' }]);
  await view.save(0, 'Water');
  view.update('/items', { soda: { name: 'Soda' } });
  await view.save(0, 'Soda');
});

for (const [first, second] of [
  ['tea/~', 'coffee'],
  ['17', '42'],
] as const) {
  test(`map template indices use display order for ${first} and ${second}`, async (t) => {
    const message = {
      '@call': 'formatString',
      args: { value: 'Row: ${@index()}' },
    };
    const view = render(
      [
        template('root', 'row', '/items'),
        {
          id: 'row',
          component: 'Column',
          children: ['position', 'ordinal', 'save'],
        },
        { id: 'position', component: 'Text', text: message },
        {
          id: 'ordinal',
          component: 'Text',
          text: {
            '@call': 'formatNumber',
            args: { value: { '@call': '@index', args: {} } },
          },
        },
        {
          id: 'save',
          component: 'Button',
          child: 'label',
          action: {
            event: {
              name: 'save',
              userMessage: message,
              context: {
                input: { '@path': 'name' },
                position: { '@call': '@index', args: {} },
                offset: { '@call': '@index', args: { offset: 2 } },
              },
            },
          },
        },
        { id: 'label', component: 'Text', text: 'Save' },
      ],
      { items: { [first]: { name: 'Tea' }, [second]: { name: 'Coffee' } } },
    );
    t.after(view.dispose);
    const check = async (index: number) => {
      await view.settle();
      const row = view.container.querySelectorAll('[role=listitem]')[index]!;
      const count = view.sent.length;
      row.querySelector('button')!.click();
      await Promise.resolve();
      expect(view.sent).toHaveLength(count + 1);
      expect(view.sent.at(-1)).toMatchObject({
        action: {
          userMessage: 'Row: ' + index,
          context: { input: 'Coffee', position: index, offset: index + 2 },
        },
      });
      expect(row.textContent).toContain('Row: ' + index);
      expect(
        [...row.querySelectorAll('span')].some(
          (span) => span.textContent === String(index),
        ),
      ).toBe(true);
    };
    await check(1);
    view.update('/items', { [second]: { name: 'Coffee' } });
    await check(0);
    view.update('/items', [{ name: 'Tea' }, { name: 'Coffee' }]);
    await check(1);
    expect(view.errors).toEqual([]);
  });
}

test('a labelled layout renders a single accessible group or list', (t) => {
  for (const component of ['Row', 'Column', 'List']) {
    const initial = { k: 1 };
    const binding = { '@path': '/name' };
    const view = render(
      [
        {
          id: 'root',
          component,
          children: ['item'],
          '@accessibility': { label: binding, description: binding },
        },
        { id: 'item', component: 'Text', text: 'Tea' },
      ],
      { name: initial },
    );
    t.after(view.dispose);
    for (const name of [initial, 0, false, { toString: 'name' }, 'Groceries']) {
      if (name !== initial) view.update('/name', name);
      const groups = view.container.querySelectorAll('[aria-label]');
      expect(groups).toHaveLength(1);
      const group = groups[0]!;
      expect(group.getAttribute('role')).toBe(
        component === 'List' ? 'list' : 'group',
      );
      const expected = typeof name === 'string' ? name : JSON.stringify(name);
      expect(group.getAttribute('aria-label')).toBe(expected);
      expect(group.getAttribute('aria-description')).toBe(expected);
      expect(group.textContent).toBe('Tea');
    }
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

const choices = (...values: string[]) =>
  values.map((value) => ({ value, label: value.toUpperCase() }));

const rawInput = (path = '/$local/book') => ({
  id: 'alias',
  component: 'TextField',
  label: 'Raw',
  value: { '@path': path },
});

for (const initiallyMounted of [true, false])
  test(`editing through an alias respects the ${initiallyMounted ? 'existing' : 'new'} date constraint on confirmation`, async (t) => {
    const view = clockView('2026-12-10', {
      enableTime: false,
      min: '2026-12-01',
    });
    t.after(view.dispose);
    const root = { id: 'root', component: 'Column' };
    view.replace([
      {
        ...root,
        children: initiallyMounted
          ? ['when', 'alias', 'save']
          : ['alias', 'save'],
      },
      rawInput(),
    ]);
    await view.type('2026-11-15');
    if (!initiallyMounted) {
      await view.submit('2026-11-15');
      view.replace([{ ...root, children: ['when', 'save'] }]);
      await view.settle();
    }
    await view.submit('2026-11-15', true);
    view.replace([{ ...root, children: ['save'] }]);
    await view.settle();
    await view.submit('2026-11-15', true);
    view.replace([{ id: 'when', component: 'Text', text: 'Review' }]);
    await view.settle();
    await view.submit('2026-11-15', true);
    view.replace([
      {
        id: 'when',
        component: 'DateTimeInput',
        enableDate: true,
        value: { '@path': '/$local/book' },
        min: '2026-11-01',
      },
    ]);
    await view.settle();
    await view.submit('2026-11-15');
    view.replace([
      { ...root, children: ['alias', 'save'] },
      { id: 'when', component: 'Text', text: 'Review' },
    ]);
    await view.type('replacement');
    await view.submit('replacement');
  });

test('a slider retains its evaluated row index', async (t) => {
  const view = render(
    [
      template('root', 'slider', '/items'),
      {
        id: 'slider',
        component: 'Slider',
        min: 0,
        max: 10,
        value: { '@call': '@index', args: { offset: 0.25 } },
      },
    ],
    { items: ['one', 'two'] },
  );
  t.after(view.dispose);
  await view.settle();
  expect(
    Array.from(
      view.container.querySelectorAll('input'),
      (input) => input.value,
    ),
  ).toEqual(['0.25', '1.25']);
});

test('continuous sliders retain fractional positions', async (t) => {
  const view = fieldView(0.25, { component: 'Slider', min: 0, max: 1 });
  t.after(view.dispose);
  await view.settle();
  const slider = view.container.querySelector('input')!;
  expect(slider.step).toBe('any');
  expect(slider.value).toBe('0.25');
  await view.submit(0.25);
});

test('missing interpolation bindings block only the affected click', async (t) => {
  const input = {
    '@call': 'formatString',
    args: { value: '${formatNumber(value:/total)}' },
  };
  const view = render(
    [
      {
        id: 'root',
        component: 'Button',
        child: 'label',
        action: { event: { name: 'save', context: { input } } },
      },
      { id: 'label', component: 'Text', text: 'Save' },
    ],
    { total: 1 },
  );
  t.after(view.dispose);
  for (const value of [1, null, 42]) {
    view.update('/total', value);
    await view.settle();
    view.container.querySelector('button')!.click();
    await Promise.resolve();
  }
  expect(view.sent).toMatchObject(
    ['1', '42'].map((input) => ({ action: { context: { input } } })),
  );
});

for (const embedded of [true, false]) {
  test(`missing selected plural bindings block only the affected click (embedded=${embedded})`, async (t) => {
    const input = {
      '@call': 'formatString',
      args: {
        value: embedded
          ? "${formatString(value:pluralize(value:1,one:'Qty: ${/total}',other:'Cost: ${/price}'))}"
          : {
              '@call': 'pluralize',
              args: {
                value: 1,
                one: 'Qty: ${/total}',
                other: 'Cost: ${/price}',
              },
            },
      },
    };
    const view = render(
      [
        {
          id: 'root',
          component: 'Button',
          child: 'label',
          action: { event: { name: 'save', context: { input } } },
        },
        { id: 'label', component: 'Text', text: 'Save' },
      ],
      { total: 1 },
    );
    t.after(view.dispose);
    for (const value of [1, null, 42]) {
      view.update('/total', value);
      await view.settle();
      view.container.querySelector('button')!.click();
      await Promise.resolve();
    }
    expect(view.sent).toMatchObject(
      ['Qty: 1', 'Qty: 42'].map((input) => ({
        action: { context: { input } },
      })),
    );
  });

  test(`an evaluated literal does not read an unrelated invalid slider (embedded=${embedded})`, async (t) => {
    const view = fieldView(101, { component: 'Slider', max: 100 });
    t.after(view.dispose);
    const input = {
      '@call': 'formatString',
      args: {
        value: embedded
          ? "${formatString(value:formatString(value:'Cancel'))}"
          : { '@call': 'formatString', args: { value: 'Cancel' } },
      },
    };
    view.replace([
      {
        id: 'save',
        component: 'Button',
        child: 'label',
        action: { event: { name: 'save', context: { input } } },
      },
    ]);
    await view.settle();
    view.container.querySelector('button')!.click();
    await Promise.resolve();
    expect(view.sent).toMatchObject([
      { action: { context: { input: 'Cancel' } } },
    ]);
  });
}

const controls = JSON.parse(
  readFileSync(
    new URL(
      '../../../spec/fixtures/a2ui-v1/draft-ownership.json',
      import.meta.url,
    ),
    'utf8',
  ),
);

for (const tick of controls.sliderTicks) {
  for (const key of ['valid', 'invalid']) {
    test(`slider tick ${tick[key]} at minimum ${tick.min} is ${key}`, async (t) => {
      const { min, max, steps, ...values } = tick;
      const view = fieldView(values[key], {
        component: 'Slider',
        min,
        max,
        steps,
      });
      t.after(view.dispose);
      await view.settle();
      await view.submit(values[key], key === 'invalid');
    });
  }
}
test('a slider draft must fit its new range at submit time', async (t) => {
  const slider = { component: 'Slider', min: 0, max: 100 };
  const view = fieldView(10, slider);
  t.after(view.dispose);
  const edit = async (value: string) => {
    await view.settle();
    flushSync(() => {
      const input = view.container.querySelector('input')!;
      input.value = value;
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await view.settle();
  };
  await edit('80');
  await view.submit(80);
  const when = { ...slider, id: 'when', value: { '@path': '/$local/book' } };
  view.replace([{ ...when, steps: 4 }]);
  await view.settle();
  await view.submit(80, true);
  const limit = { ...when, max: 50 };
  view.replace([limit]);
  await view.settle();
  await view.submit(80, true);
  view.replace([{ id: 'root', component: 'Column', children: ['save'] }]);
  await view.settle();
  expect(view.container.querySelector('input')).toBeNull();
  await view.submit(80, true);
  view.replace([{ id: 'when', component: 'Text', text: 'Review' }]);
  await view.settle();
  await view.submit(80, true);
  view.replace([{ ...limit, value: { '@path': '/other' } }]);
  await view.settle();
  await view.submit(80);
  view.replace([
    limit,
    { id: 'root', component: 'Column', children: ['when', 'save'] },
  ]);
  await edit('40');
  await view.submit(40);
  view.update('/$local/book', 40);
  view.replace([{ ...when, max: 30 }]);
  await view.settle();
  await view.submit(40, true);
  view.replace([when]);
  await view.settle();
  await view.submit(40);
});

for (const id of ['when', 'replacement'])
  test(`reselecting drops removed options before updating the draft (${id})`, async (t) => {
    const picker = {
      component: 'ChoicePicker',
      variant: 'multipleSelection',
      options: choices('a', 'b'),
    };
    const view = fieldView([], picker);
    t.after(view.dispose);
    const select = async () => {
      await view.settle();
      flushSync(() => view.container.querySelectorAll('input')[1]!.click());
      await view.settle();
    };
    await select();
    await view.submit(['b']);
    view.replace([
      { id: 'root', component: 'Column', children: [id, 'save'] },
      {
        ...picker,
        id,
        options: choices('a', 'c'),
        value: { '@path': '/$local/book' },
      },
    ]);
    await view.settle();
    await view.submit(['b'], true);
    await select();
    await view.submit(['c']);
  });

test('radio groups distinguish non-ASCII template keys', async (t) => {
  const view = render(
    [
      template('root', 'pick', '/cities'),
      {
        id: 'pick',
        component: 'ChoicePicker',
        variant: 'mutuallyExclusive',
        options: choices('a', 'b'),
        value: { '@path': 'choice' },
      },
    ],
    { cities: { 東京: { choice: [] }, 大阪: { choice: [] } } },
  );
  t.after(view.dispose);
  const radios = () => [
    ...view.container.querySelectorAll<HTMLInputElement>('input[type=radio]'),
  ];
  await view.settle();
  const names = radios().map((input) => input.name);
  expect(new Set(names).size).toBe(2);
  for (const index of [0, 3]) {
    flushSync(() => radios()[index]!.click());
    await view.settle();
  }
  expect(radios().map((input) => input.name)).toEqual(names);
  expect(radios().map((input) => input.checked)).toEqual([
    true,
    false,
    false,
    true,
  ]);
  expect(view.model.get('/cities')).toEqual({
    東京: { choice: ['a'] },
    大阪: { choice: ['b'] },
  });
});

test('a map key named id does not replace the collection', async (t) => {
  const view = editableRows({ items: { ja: '氏名', id: 'A' } }, { path: '.' });
  t.after(view.dispose);
  await view.edit(0, '名前');
  view.update('/items/id', 'B');
  await view.save(0, '名前');
  await view.save(1, 'B');
  view.replace([{ id: 'root', component: 'List', children: [] }]);
  view.update('/items/id', 'C');
  expect(view.model.get('/items')).toEqual({ ja: '名前', id: 'C' });
  view.update('/items/ja', 'confirmed');
  expect(view.model.get('/items/ja')).toBe('confirmed');
});

test('retired map rows keep edits only while distinguishable', async (t) => {
  const view = editableRows(
    {
      items: [
        { ja: 'A', id: 'x' },
        { ja: 'A', id: 'y' },
      ],
    },
    { inner: '.', path: '.' },
  );
  t.after(view.dispose);
  await view.edit(0, 'draft');
  await view.edit(2, 'other');
  view.replace([{ id: 'inner', component: 'List', children: [] }]);
  view.update('/items/0/id', 'z');
  expect(view.model.get('/items')).toEqual([
    { ja: 'draft', id: 'z' },
    { ja: 'other', id: 'y' },
  ]);
  view.update('/items/0/id', 'y');
  expect(view.model.get('/items')).toEqual([
    { ja: 'A', id: 'y' },
    { ja: 'A', id: 'y' },
  ]);
});

test('DynamicString presentation preserves the typed action input', async (t) => {
  const label = { '@path': '/$local/book' };
  const view = fieldView(0, {
    component: 'TextField',
    label,
    placeholder: label,
    '@accessibility': { label, description: label },
  });
  t.after(view.dispose);
  view.replace([
    {
      id: 'root',
      component: 'Column',
      children: [
        'when',
        'image',
        'box',
        'level',
        'choice',
        'save',
        'tabs',
        'price',
        'heading',
      ],
    },
    {
      id: 'price',
      component: 'Text',
      text: '$$$$',
      '@accessibility': { label, description: label },
    },
    {
      id: 'heading',
      component: 'Text',
      text: 'Total',
      '@accessibility': { label, description: label },
      '@metadata': { extensions: { omochiHeading: 'h2' } },
    },
    {
      id: 'tabs',
      component: 'Tabs',
      tabs: [{ title: label, child: 'label' }],
      '@accessibility': { label, description: label },
    },
    {
      id: 'save',
      component: 'Button',
      child: 'label',
      action: { event: { name: 'save', context: { input: label } } },
      '@accessibility': { label, description: label },
    },
    { id: 'box', component: 'CheckBox', label, value: false },
    { id: 'level', component: 'Slider', label, value: 1, max: 5 },
    {
      id: 'choice',
      component: 'ChoicePicker',
      label,
      options: [{ label, value: 'a' }],
      value: [],
    },
    {
      id: 'image',
      component: 'Image',
      url: 'https://media.example/photo',
      description: label,
    },
  ]);
  for (const value of [0, false, { ja: '名前' }, ['Tea']]) {
    view.update('/$local/book', value);
    await view.settle();
    const text = JSON.stringify(value);
    const input = view.container.querySelector('input')!;
    expect(input.value).toBe(text);
    expect(input.placeholder).toBe(text);
    expect(
      view.container.querySelectorAll('[aria-label][aria-description]'),
    ).toHaveLength(5);
    for (const selector of [
      'input',
      'button:not([role=tab])',
      '[role=tablist]',
      'span[role=note]',
      'h2:not([role])',
    ]) {
      const control = view.container.querySelector(selector)!;
      expect(control.getAttribute('aria-label')).toBe(text);
      expect(control.getAttribute('aria-description')).toBe(text);
    }
    expect(
      view.container.querySelector('[role=tab]')?.textContent?.trim(),
    ).toBe(text);
    expect(view.container.querySelector('label')?.textContent).toBe(text);
    expect(view.container.querySelector('img')?.alt).toBe(text);
    expect(view.container.querySelector('.a2ui-option-text')?.textContent).toBe(
      text,
    );
    expect(view.container.textContent).not.toContain('[object Object]');
    await view.submit(value);
  }
  await view.type('new');
  await view.submit('new');
});

for (const mode of ['visible', 'hidden', 'nested', 'removed'])
  test(`an external map edit keeps its key until the last ${mode} template moves`, async (t) => {
    const nested = mode === 'nested' || mode === 'removed';
    const hideFirst = mode !== 'visible';
    const view = fieldView(
      { ja: '氏名', id: 'A' },
      {
        component: 'TextField',
        label: 'Name',
        value: { '@path': '/$local/book/ja' },
      },
    );
    t.after(view.dispose);
    if (!hideFirst) await view.type('record A');
    view.replace([
      {
        id: 'root',
        component: 'Column',
        children: ['list', 'copy', 'when', 'save'],
      },
      ...(nested
        ? [template('list', 'inner', '/$local'), template('inner', 'text', '.')]
        : [template('list', 'text', '/$local/book')]),
      template('copy', 'text', '/$local/book'),
      { id: 'text', component: 'Text', text: { '@path': '.' } },
    ]);
    await view.settle();
    if (!hideFirst) {
      view.update('/$local/book/id', 'mapped');
      await view.submit({ ja: '氏名', id: 'mapped' });
    }
    const showEditor = () =>
      view.replace([
        { id: 'root', component: 'Column', children: ['when', 'save'] },
      ]);
    if (hideFirst) {
      view.replace([{ id: 'root', component: 'Column', children: ['save'] }]);
      await view.settle();
      view.update('/status', 'OK');
      showEditor();
    }
    view.replace([template('copy', 'text', '/other')]);
    await view.type('名前');
    view.update('/$local/book/id', 'B');
    await view.submit({ ja: '名前', id: 'B' });
    if (!hideFirst) showEditor();
    await view.type('名前2');
    view.update('/$local/book/id', 'C');
    await view.submit({ ja: '名前2', id: 'C' });
    view.replace([{ id: 'root', component: 'Column', children: ['save'] }]);
    view.update('/$local/book/id', 'D');
    await view.submit({ ja: '名前2', id: 'D' });
    view.replace([
      { id: 'root', component: 'Column', children: ['list', 'when', 'save'] },
    ]);
    view.replace([
      mode === 'removed'
        ? { id: 'list', component: 'List', children: [] }
        : template('list', nested ? 'inner' : 'text', '/other'),
    ]);
    if (mode === 'removed') {
      view.update('/$local/book/id', 'D2');
      await view.submit({ ja: '名前2', id: 'D2' });
    }
    // A hidden copy cannot register a new collection until it mounts.
    view.replace([template('copy', 'text', '/$local/book')]);
    await view.type('名前3');
    view.update('/$local/book/id', 'E');
    await view.submit({ ja: '氏名', id: 'E' });
  });

for (const change of [
  'id',
  'batch',
  'array',
  'mounted',
  'same',
  'vacancy',
  'local row',
  'local leaf',
]) {
  test(`a hidden nested map belongs to its confirmed parent (${change})`, async (t) => {
    const labels = { ja: 'initial', id: 'A' };
    const local = change.startsWith('local');
    const vacant = change === 'vacancy' || local;
    const initial = vacant ? {} : { id: 'X' };
    const view = fieldView(local ? [null] : [{ ...initial, labels }], {
      ...rawInput('/$local/book/0/labels/ja'),
      id: 'when',
    });
    t.after(view.dispose);
    const root = (...children: string[]) => ({
      id: 'root',
      component: 'Column',
      children: [...children, 'save'],
    });
    if (local) await view.type('created');
    view.replace([
      root('groups'),
      template('groups', 'labels', '/$local/book'),
      template('labels', 'text', 'labels'),
      { id: 'text', component: 'Text', text: { '@path': '.' } },
    ]);
    await view.settle();
    const mounted = change === 'mounted';
    const batched = change === 'batch';
    if (!mounted && !batched) view.replace([root()]);
    await view.settle();
    const parent =
      change === 'id' || change === 'array' || batched || mounted
        ? { id: 'Y' }
        : initial;
    if (change === 'local leaf') view.update('/$local/book/0/labels/ja', null);
    else if (vacant) view.update('/$local/book', [null]);
    if (change === 'id') view.update('/$local/book/0/id', 'Y');
    else if (batched) view.replaceAndUpdate([root()], '/$local/book/0/id', 'Y');
    else view.update('/$local/book', [{ ...parent, labels }]);
    view.replace([mounted ? root('groups', 'when') : root('when')]);
    await view.type('draft');
    view.replace([root()]);
    await view.settle();
    view.update('/$local/book/0/labels/id', 'B');
    await view.submit([
      {
        ...parent,
        labels: {
          id: 'B',
          ja: change === 'same' || mounted ? 'draft' : 'initial',
        },
      },
    ]);
  });
}

for (const [child, value] of [
  ['n', 1],
  ['id', 'A'],
] as const) {
  for (const local of [false, true]) {
    test(`a child write to a named null row keeps its hidden template registration (${child}, local=${local})`, async (t) => {
      const view = fieldView(
        { id: 'A', ja: 'initial' },
        { ...rawInput('/$local/book/ja'), id: 'when' },
        { groups: { A: null } },
      );
      t.after(view.dispose);
      const root = { id: 'root', component: 'Column' };
      view.replace([
        { ...root, children: ['groups'] },
        template('groups', 'labels', '/groups'),
        template('labels', 'text', '/$local/book'),
        { id: 'text', component: 'Text', text: { '@path': '.' } },
      ]);
      await view.settle();
      expect(view.container.textContent).toContain('initial');
      const path = `/groups/A/${child}`;
      if (local) {
        view.replace([
          { ...root, children: ['writer'] },
          { ...rawInput(path), id: 'writer' },
        ]);
        await view.type(String(value));
      } else {
        view.replace([{ ...root, children: [] }]);
        await view.settle();
        view.update(path, value);
      }
      view.replace([{ ...root, children: ['when', 'save'] }]);
      await view.type('draft');
      view.update('/$local/book/id', 'B');
      await view.submit({ id: 'B', ja: 'draft' });
    });
  }
}

test('a mounted map keeps its registration when a batch restores its binding', async (t) => {
  const view = fieldView(
    { id: 'A', ja: 'initial' },
    {
      ...rawInput('/$local/book/ja'),
      id: 'when',
    },
    { groups: [{}], other: [] },
  );
  t.after(view.dispose);
  const root = { id: 'root', component: 'Column' };
  const map = (path: string) => template('labels', 'text', path);
  view.replace([
    { ...root, children: ['groups'] },
    template('groups', 'labels', '/groups'),
    map('/$local/book'),
    { id: 'text', component: 'Text', text: { '@path': '.' } },
  ]);
  await view.settle();
  view.replaceBatch([map('/other')], [map('/$local/book')]);
  await view.settle();
  expect(view.container.textContent).toContain('initial');
  view.replace([{ ...root, children: ['when', 'save'] }]);
  await view.type('draft');
  view.update('/$local/book/id', 'B');
  await view.submit({ id: 'B', ja: 'draft' });
});

for (const batched of [false, true]) {
  test(`an unselected tab cannot keep the map of a replaced parent (${batched})`, async (t) => {
    const view = fieldView(
      { id: 'A', ja: 'initial' },
      {
        ...rawInput('/$local/book/ja'),
        id: 'when',
      },
      { groups: [{ id: 'X' }] },
    );
    t.after(view.dispose);
    view.replace([
      {
        id: 'root',
        component: 'Tabs',
        tabs: [
          { title: 'List', child: 'groups' },
          { title: 'Edit', child: 'editor' },
        ],
      },
      { id: 'editor', component: 'Column', children: ['when', 'save'] },
      template('groups', 'labels', '/groups'),
      template('labels', 'text', '/$local/book'),
      { id: 'text', component: 'Text', text: { '@path': '.' } },
    ]);
    await view.settle();
    expect(view.container.textContent).toContain('initial');
    if (batched) {
      view.replaceAndUpdate(
        [
          {
            id: 'root',
            component: 'Tabs',
            tabs: [
              { title: 'Edit', child: 'editor' },
              { title: 'List', child: 'groups' },
            ],
          },
        ],
        '/groups/0/id',
        'Y',
      );
    } else {
      flushSync(() =>
        view.container
          .querySelectorAll<HTMLButtonElement>('[role=tab]')[1]!
          .click(),
      );
      await view.settle();
      view.update('/groups/0/id', 'Y');
    }
    await view.type('draft');
    view.update('/$local/book/id', 'B');
    await view.settle();
    view.container
      .querySelector<HTMLButtonElement>('button:not([role=tab])')!
      .click();
    await Promise.resolve();
    expect(view.sent.at(-1)).toMatchObject({
      action: { context: { input: { id: 'B', ja: 'initial' } } },
    });
  });
}

test('a closed modal cannot keep the map role of a replaced parent', async (t) => {
  const view = fieldView(
    { id: 'A', ja: 'initial' },
    { ...rawInput('/$local/book/ja'), id: 'when' },
    { groups: [{ id: 'X' }] },
  );
  t.after(view.dispose);
  view.replace([
    { id: 'root', component: 'Column', children: ['groups', 'when', 'save'] },
    template('groups', 'labels', '/groups'),
    template('labels', 'text', '/$local/book'),
    { id: 'text', component: 'Text', text: { '@path': '.' } },
  ]);
  await view.settle();
  expect(view.container.textContent).toContain('initial');
  view.replaceAndUpdate(
    [
      { id: 'root', component: 'Column', children: ['dialog', 'when', 'save'] },
      { id: 'dialog', component: 'Modal', trigger: 'open', content: 'groups' },
      { id: 'open', component: 'Text', text: 'Open' },
    ],
    '/groups/0/id',
    'Y',
  );
  await view.type('draft');
  view.update('/$local/book/id', 'B');
  await view.submit({ id: 'B', ja: 'initial' });
});

const templateOwners = JSON.parse(
  readFileSync(
    new URL(
      '../../../spec/fixtures/a2ui-v1/template-owners.json',
      import.meta.url,
    ),
    'utf8',
  ),
);
for (const {
  name,
  before,
  path = '/groups',
  after,
  expected,
  rollback,
  mounted,
  outer = '/groups',
  nested = false,
  batched = false,
  projected = after,
  local = false,
} of [
  ...templateOwners,
  {
    name: 'local index to key',
    before: [{ id: 'X' }],
    after: { '0': { id: 'X' } },
    expected: 'initial',
    local: true,
  },
  {
    name: 'ambiguous ancestor of an absolute list',
    before: [
      { n: 1, items: ['a'] },
      { n: 2, items: ['a'] },
    ],
    after: [
      { n: 1, items: ['a'] },
      { n: 1, items: ['a'] },
    ],
    outer: '/groups/0/items',
    expected: 'initial',
  },
  {
    name: 'mounted vacancy',
    before: [{}],
    after: [null],
    expected: 'draft',
    mounted: true,
  },
  {
    name: 'mounted relative list after parent replacement',
    before: [{ id: 'X', items: ['a'] }],
    after: [{ id: 'Y', items: ['a'] }],
    expected: 'draft',
    mounted: true,
    nested: true,
  },
  {
    name: 'resent selection',
    before: ['Red'],
    after: ['Red'],
    expected: 'initial',
    rollback: true,
  },
  {
    name: 'batched hide and partial selection confirmation',
    before: ['Red', 'Blue'],
    path: '/groups/0',
    after: 'Red',
    projected: ['Red'],
    expected: 'initial',
    rollback: true,
    batched: true,
  },
  {
    name: 'rolled back selection',
    before: ['Red'],
    path: '/source/0/id',
    after: 'Y',
    expected: 'initial',
    rollback: true,
  },
]) {
  for (const rootPatch of path === '/groups' ? [false, true] : [false]) {
    test(`a hidden absolute list retains its parent (${name}, root=${rootPatch})`, async (t) => {
      const view = fieldView(
        { id: 'A', ja: 'initial' },
        { ...rawInput('/$local/book/ja'), id: 'when' },
        { groups: before, source: [{ id: 'X' }] },
      );
      t.after(view.dispose);
      const root = { id: 'root', component: 'Column' };
      if (rollback) {
        view.replace([
          { ...root, children: ['source'] },
          template('source', 'pick', '/source'),
          {
            id: 'pick',
            component: 'ChoicePicker',
            variant: batched ? 'multipleSelection' : 'mutuallyExclusive',
            options: choices('Red', 'Blue'),
            value: { '@path': '/groups' },
          },
        ]);
        await view.settle();
        flushSync(() =>
          view.container.querySelectorAll('input')[batched ? 0 : 1]!.click(),
        );
        await view.settle();
        expect(view.model.get('/groups')).toEqual(['Blue']);
      }
      view.replace([
        { ...root, children: ['groups'] },
        template('groups', nested ? 'items' : 'labels', outer),
        ...(nested ? [template('items', 'labels', 'items')] : []),
        template('labels', 'text', '/$local/book'),
        { id: 'text', component: 'Text', text: { '@path': '.' } },
      ]);
      await view.settle();
      const hide = () =>
        view.replace([{ ...root, children: ['when', 'save'] }]);
      if (!mounted && !batched) hide();
      if (batched)
        view.replaceAndUpdate(
          [{ ...root, children: ['when', 'save'] }],
          path,
          after,
        );
      else if (local)
        view.model.set(
          rootPatch ? '/' : path,
          rootPatch
            ? { ...view.model.get<Record<string, unknown>>('/'), groups: after }
            : after,
        );
      else if (rootPatch)
        view.update('/', {
          ...view.model.get<Record<string, unknown>>('/'),
          groups: after,
        });
      else view.update(path, after);
      if (mounted) {
        await view.settle();
        expect(view.container.textContent).toContain('initial');
        hide();
      }
      if (rollback)
        expect(view.model.get('/groups')).toEqual(batched ? projected : before);
      await view.type('draft');
      view.update('/$local/book/id', 'B');
      await view.submit({ id: 'B', ja: expected });
    });
  }
}

for (const local of [false, true]) {
  test(`old row's external draft expires at ID change (local=${local})`, async (t) => {
    const view = fieldView(
      'initial',
      {
        ...rawInput('/$local/book'),
        id: 'when',
      },
      { groups: [{ id: 'A', note: 'keep' }] },
    );
    t.after(view.dispose);
    const root = { id: 'root', component: 'Column' };
    view.replace([
      { ...root, children: ['groups', 'save'] },
      template('groups', 'when', '/groups'),
    ]);
    await view.type('draft');
    if (local) view.model.set('/groups/0/id', 'B');
    else view.update('/groups/0/id', 'B');
    await view.submit('initial');
  });

  for (const newMap of [false, true])
    test(`hidden nested map retires on enclosing record ID change (local=${local}, newMap=${newMap})`, async (t) => {
      const view = fieldView(
        { ja: 'initial', id: 'A' },
        {
          ...rawInput('/$local/book/ja'),
          id: 'when',
        },
        { parent: { id: 'X', groups: [{}] } },
      );
      t.after(view.dispose);
      const root = { id: 'root', component: 'Column' };
      view.replace([
        { ...root, children: ['groups'] },
        template('groups', 'labels', '/parent/groups'),
        template('labels', 'text', '/$local/book'),
        { id: 'text', component: 'Text', text: { '@path': '.' } },
      ]);
      await view.settle();
      view.replace(
        newMap
          ? [
              { ...root, children: ['parentMap'] },
              template('parentMap', 'text', '/parent'),
            ]
          : [{ ...root, children: [] }],
      );
      await view.settle();
      if (local) view.model.set('/parent/id', 'Y');
      else view.update('/parent/id', 'Y');
      view.replace([{ ...root, children: ['when', 'save'] }]);
      await view.type('draft');
      view.update('/$local/book/id', 'B');
      await view.submit({ id: 'B', ja: 'initial' });
    });
}

for (const local of [false, true]) {
  test(`newly ambiguous rows retire an external draft (local=${local})`, async (t) => {
    const view = fieldView(
      'initial',
      {
        ...rawInput('/$local/book'),
        id: 'when',
      },
      { groups: [{ name: 'A' }, { name: 'B' }] },
    );
    t.after(view.dispose);
    view.replace([
      { id: 'root', component: 'Column', children: ['groups', 'save'] },
      template('groups', 'when', '/groups'),
    ]);
    await view.type('draft');
    if (local) view.model.set('/groups/1/name', 'A');
    else view.update('/groups/1/name', 'A');
    await view.submit('initial');
  });
}

for (const value of ['C', 'D']) {
  test(`received row edits are checked after projecting drafts (${value})`, async (t) => {
    const view = editableRows({ items: [{ name: 'A' }, { name: 'B' }] });
    t.after(view.dispose);
    flushSync(() => view.model.set('/items/0/name', 'C'));
    await view.edit(0, 'draft');
    view.update('/items/1/name', value);
    await view.save(0, value === 'C' ? 'original' : 'draft');
  });
}

test('a temporary ID from another row hides and restores confirmed-owner drafts', async (t) => {
  const view = render(
    [
      {
        id: 'root',
        component: 'Column',
        children: ['groups', 'orders', 'name'],
      },
      template('groups', 'selection', '/groups'),
      template('orders', 'identity', '/orders'),
      { ...rawInput('/selection'), id: 'selection' },
      { ...rawInput('/groups/0/id'), id: 'identity' },
      { ...rawInput('/groups/0/name'), id: 'name' },
    ],
    {
      groups: [{ id: 'A', name: 'initial' }],
      orders: [{ id: 'X' }],
      selection: 'original',
    },
  );
  t.after(view.dispose);
  async function change(index: number, value: string) {
    await view.settle();
    flushSync(() => {
      const input = view.container.querySelectorAll('input')[index]!;
      input.value = value;
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
  }
  await change(0, 'for A');
  await change(2, 'standalone');
  await change(1, 'B');
  expect(view.model.get('/groups/0')).toEqual({ id: 'B', name: 'initial' });
  expect(view.model.get('/selection')).toBe('original');
  view.update('/progress', 1);
  expect(view.model.get('/selection')).toBe('original');
  view.update('/orders/0/id', 'Y');
  expect(view.model.get('/groups/0')).toEqual({ id: 'A', name: 'standalone' });
  expect(view.model.get('/selection')).toBe('for A');
});

for (const trigger of ['server', 'local', 'rebind']) {
  test(`revoking a row owner rechecks siblings outside the written subtree (${trigger})`, async (t) => {
    const view = fieldView(
      'original',
      { ...rawInput('/$local/book'), id: 'when' },
      {
        groups: [{ name: 'A' }, { name: 'B' }],
        flags: [{ id: 'X' }],
        boxes: [{}],
      },
    );
    t.after(view.dispose);
    view.replace([
      {
        id: 'root',
        component: 'Column',
        children: ['flags', 'groups', 'boxes', 'save'],
      },
      template('flags', 'first', '/flags'),
      template('boxes', 'identity', '/boxes'),
      { ...rawInput('/flags/0/id'), id: 'identity' },
      template('groups', 'when', '/groups'),
      { ...rawInput('/groups/0/name'), id: 'first' },
    ]);
    await view.type('C');
    flushSync(() => view.model.set('/groups/1/name', 'A'));
    await view.settle();
    flushSync(() => {
      const second = view.container.querySelectorAll('input')[2]!;
      second.value = 'draft';
      second.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await view.submit('draft');
    if (trigger === 'rebind')
      view.replace([template('flags', 'first', '/boxes')]);
    else if (trigger === 'local') {
      flushSync(() => {
        const identity = view.container.querySelectorAll('input')[3]!;
        identity.value = 'Y';
        identity.dispatchEvent(new Event('input', { bubbles: true }));
      });
    } else view.update('/flags/0/id', 'Y');
    await view.submit('original');
  });
}

test('an unrelated patch preserves a hidden map registered from a local-only row', async (t) => {
  const view = fieldView(
    { ja: 'initial', id: 'A' },
    { ...rawInput('/$local/book/ja'), id: 'when' },
    { groups: [] },
  );
  t.after(view.dispose);
  const root = { id: 'root', component: 'Column' };
  flushSync(() => view.model.set('/groups/0/name', 'tmp'));
  view.replace([
    { ...root, children: ['groups'] },
    template('groups', 'labels', '/groups'),
    template('labels', 'text', '/$local/book'),
    { id: 'text', component: 'Text', text: { '@path': '.' } },
  ]);
  await view.settle();
  view.replace([{ ...root, children: [] }]);
  await view.settle();
  view.update('/progress', 1);
  view.replace([{ ...root, children: ['when', 'save'] }]);
  await view.type('draft');
  view.update('/$local/book/id', 'B');
  await view.submit({ id: 'B', ja: 'draft' });
});

test('a rolled back picker retires a mounted array owner even when its map value is equal', async (t) => {
  const view = fieldView(
    'initial',
    { ...rawInput('/$local/book'), id: 'when' },
    {
      groups: { '0': 'A', id: 'X' },
      source: [{ id: 'source' }],
    },
  );
  t.after(view.dispose);
  view.replace([
    { id: 'root', component: 'Column', children: ['source', 'groups', 'save'] },
    template('source', 'pick', '/source'),
    template('groups', 'when', '/groups'),
    {
      id: 'pick',
      component: 'ChoicePicker',
      variant: 'mutuallyExclusive',
      options: choices('A'),
      value: { '@path': '/groups' },
    },
  ]);
  await view.settle();
  flushSync(() =>
    view.container
      .querySelector<HTMLInputElement>('input[type=radio]')!
      .click(),
  );
  expect(view.model.get('/groups')).toEqual(['A']);
  await view.type('draft');
  view.update('/source/0/id', 'replacement');
  expect(view.model.get('/groups')).toEqual({ '0': 'A', id: 'X' });
  await view.submit('initial');
});

for (const mode of ['record', 'map', 'late map'])
  test(`a hidden picker keeps the edited row's ${mode} identity`, async (t) => {
    const view = fieldView(
      ['a', 'b'],
      { ...rawInput('/$local/book/0'), id: 'when' },
      { items: [{ id: 'A', ja: 'B' }] },
    );
    t.after(view.dispose);
    const root = { id: 'root', component: 'Column' };
    const map = mode !== 'record';
    if (mode === 'late map') await view.type('b');
    view.replace([
      { ...root, children: ['when', 'list', 'save'] },
      template('list', 'row', '/items'),
      {
        id: 'row',
        component: 'Row',
        children: map ? ['picker', 'inner'] : ['picker'],
      },
      template('inner', 'text', '.'),
      { id: 'text', component: 'Text', text: { '@path': '.' } },
      {
        id: 'picker',
        component: 'ChoicePicker',
        variant: 'multipleSelection',
        options: choices('a', 'b'),
        value: { '@path': '/$local/book' },
      },
    ]);
    if (mode !== 'late map') await view.type('b');
    view.replace([{ ...root, children: ['save'] }]);
    await view.settle();
    await view.submit(['b', 'b'], true);
    view.update('/items/0/id', 'C');
    await view.submit(['b', 'b'], map);
  });

for (const editFirst of [false, true]) {
  test(`a shared edit resolves the nested lists once (editFirst=${editFirst})`, async (t) => {
    async function lookups(count: number) {
      const items = Array.from({ length: count }, () => ({ choices: [{}] }));
      const view = editableRows(
        { items, selection: '1' },
        { inner: 'choices' },
      );
      t.after(view.dispose);
      const constrain = async () => {
        view.replace([
          {
            id: 'field',
            component: 'TextField',
            variant: 'number',
            label: 'Qty',
            value: { '@path': '/selection' },
          },
        ]);
        await view.settle();
      };
      const edit = () => view.edit(0, '2');
      await (editFirst ? edit() : constrain());
      expect(view.inputs()).toHaveLength(count);
      const get = spyOn(view.components, 'get');
      const sizes = spyOn(core, 'jsonStringBytes');
      try {
        await (editFirst ? constrain() : edit());
        expect(view.model.get('/selection')).toBe('2');
        expect(view.inputs()[0]!.type).toBe('number');
        return sizes.mock.calls.length + get.mock.calls.length;
      } finally {
        sizes.mockRestore();
        get.mockRestore();
      }
    }
    const small = await lookups(8);
    expect(small).toBeGreaterThan(0);
    expect(await lookups(16)).toBeLessThanOrEqual(2 * small);
  });
}

test('a mounted constraint reports an oversized draft without unmounting the surface', async (t) => {
  const view = editableRows({ items: [{}] });
  t.after(view.dispose);
  await view.settle();
  const value = '1'.repeat(4 * 1024 * 1024 - 32);
  view.model.set('/selection', value);
  view.replace([
    { id: 'row', component: 'Column', children: ['field', 'number', 'save'] },
    {
      id: 'number',
      component: 'TextField',
      variant: 'number',
      label: 'Number',
      value: { '@path': '/selection' },
    },
  ]);
  await view.settle();
  expect(view.errors).toContain(
    new core.SessionFault('CapacityExceeded').message,
  );
  expect(view.inputs()).toHaveLength(2);
  expect(view.model.get('/selection')).toBe(value);
  await view.save(0);
  view.replace([
    { id: 'row', component: 'Column', children: ['field', 'save'] },
  ]);
  await view.save(0);
  view.replace([
    { id: 'row', component: 'Column', children: ['field', 'number', 'save'] },
    {
      id: 'number',
      component: 'TextField',
      variant: 'number',
      label: 'Number',
      value: { '@path': '/other' },
    },
  ]);
  await view.save(0, value);
  await view.edit(0, '3');
  await view.save(0, '3');
});

for (const [count, topology] of [
  [1, 'single'],
  [400, 'single'],
  [400, 'nested'],
  [400, 'siblings'],
  [400, 'reassigned'],
  [400, 'array'],
  [1, 'ancestor'],
  [400, 'ancestor'],
  [1, 'collision'],
  [400, 'collision'],
] as const) {
  test(`named rows retain their capacity guard until their collection is removed (${topology}, rows=${count})`, async (t) => {
    const path = '/$local/book';
    const value = { '@path': path };
    const number = 'n'.repeat(110);
    const list = { id: 'list', component: 'Column', children: [] };
    const second = { ...list, id: 'second' };
    const rows = Object.fromEntries(
      Array.from({ length: count }, (_, index) => [
        `A${index}` +
          (topology === 'single' && index > 0 && index < count - 1
            ? 'x'.repeat(30)
            : ''),
        null,
      ]),
    );
    const view = fieldView(
      'initial',
      { ...rawInput(path), id: 'when' },
      {
        items:
          topology === 'array'
            ? Array.from({ length: count }, (_, index) => ({ id: `A${index}` }))
            : rows,
        other: rows,
        parent: { id: 'A', items: rows },
        collision: [
          { n: 1, items: rows },
          { n: 2, items: rows },
        ],
        empty: [],
        outer: { A: {} },
      },
    );
    t.after(view.dispose);
    view.replace([
      {
        id: 'root',
        component: 'Column',
        children: ['when', 'list', 'second', 'save'],
      },
      list,
      second,
      {
        id: number,
        component: 'TextField',
        variant: 'number',
        label: 'Qty',
        value,
      },
    ]);
    await view.type('draft');
    view.model.set('/pad', '1'.repeat(4 * 1024 * 1024 - 96));
    view.replace(
      topology === 'nested'
        ? [
            { ...list, children: { componentId: 'second', path: '/outer' } },
            { ...second, children: { componentId: number, path: '/items' } },
          ]
        : [
            {
              ...list,
              children: {
                componentId: number,
                path:
                  topology === 'collision'
                    ? '/collision/0/items'
                    : topology === 'ancestor'
                      ? '/parent/items'
                      : '/items',
              },
            },
            ...(topology === 'siblings'
              ? [
                  {
                    ...second,
                    children: { componentId: number, path: '/other' },
                  },
                ]
              : []),
          ],
    );
    await view.settle();
    expect(view.errors).toContain(
      new core.SessionFault('CapacityExceeded').message,
    );
    await view.submit('draft', true);
    if (topology === 'reassigned') {
      view.replace([
        { ...list, children: { componentId: number, path: '/empty' } },
      ]);
      view.update('/pad', '');
      await view.submit('draft');
      return;
    }
    view.replace([list, second]);
    await view.settle();
    await view.submit('draft', true);
    if (topology === 'ancestor' || topology === 'collision') {
      if (topology === 'collision') view.update('/collision/1/n', 1);
      else view.update('/parent/id', 'B');
      view.update('/pad', '');
      await view.submit('draft');
      return;
    }
    if (topology === 'array') {
      // The same positions now contain different records.
      view.update(
        '/items',
        Array.from({ length: count }, (_, index) => ({ id: `B${index}` })),
      );
      expect(view.model.get('/items/0/id')).toBe('B0');
      view.update('/pad', '');
      await view.submit('draft');
      return;
    }
    if (topology === 'single' && count > 1) {
      // Reserve most of the owner budget with long keys. Remounting the
      // same rows must reuse their entries instead of charging them twice.
      view.replace([
        { ...list, children: { componentId: number, path: '/items' } },
      ]);
      await view.settle();
      view.replace([list, second]);
      await view.settle();
    }
    view.update('/items/A0/id', 'A');
    await view.submit('draft', true);
    view.update('/items/B', { new: true });
    await view.submit('draft', true);
    if (topology === 'single' && count > 1) {
      view.update('/items', { A399: null, B: { new: true } });
      await view.submit('draft', true);
      view.update('/items', { ...rows, B: { new: true } });
      await view.submit('draft', true);
      view.update('/items/A399', null);
    } else {
      view.update('/items', { B: { new: true } });
    }
    if (topology === 'siblings') {
      await view.submit('draft', true);
      view.update('/other', {});
    }
    view.update('/pad', '');
    await view.submit('draft');
  });
}

for (const [binding, destination] of [
  ['/selection', '/other'],
  ['/selection', 'other'],
  ['selection', 'other'],
]) {
  test(`rebinding overflowed numeric constraints from ${binding} to ${destination} releases the draft`, async (t) => {
    const view = editableRows(
      { items: [{ selection: 'original', other: '3' }], other: '3' },
      { path: binding },
    );
    t.after(view.dispose);
    await view.edit(0, '2');
    view.model.set('/pad', '1'.repeat(4 * 1024 * 1024 - 96));
    const fields =
      binding === '/selection' && destination === 'other' ? 650 : 380;
    const middle = fields / 2;
    const numbers = Array.from({ length: fields }, (_, index) => ({
      id: 'n'.repeat(96) + index,
      component: 'TextField',
      variant: 'number',
      label: 'Number',
      value: { '@path': binding },
    }));
    view.replace([
      {
        id: 'row',
        component: 'Column',
        children: ['field', ...numbers.map(({ id }) => id), 'save'],
      },
      ...numbers,
    ]);
    await view.settle();
    expect(view.errors).toContain(
      new core.SessionFault('CapacityExceeded').message,
    );
    await view.save(0);
    view.replace([
      { id: 'row', component: 'Column', children: ['field', 'save'] },
    ]);
    await view.save(0);
    for (const group of [numbers.slice(middle), numbers.slice(0, middle)]) {
      view.replace(
        group.map((node) => ({ ...node, value: { '@path': destination } })),
      );
      await view.settle();
    }
    view.update('/pad', '');
    await view.save(0, '2');
  });
}

test('a rejected write from another row restores the field before Save', async (t) => {
  const view = render(
    [
      { id: 'root', component: 'Column', children: ['list', 'save'] },
      template('list', 'row', '/items'),
      { id: 'row', component: 'Column', children: ['picker', 'text'] },
      {
        id: 'picker',
        component: 'ChoicePicker',
        variant: 'multipleSelection',
        value: { '@path': '/selection' },
        options: choices('a', 'b'),
      },
      {
        id: 'text',
        component: 'TextField',
        label: 'Item',
        value: { '@path': '/selection/0' },
      },
      { id: 'label', component: 'Text', text: 'Save' },
      {
        id: 'save',
        component: 'Button',
        child: 'label',
        action: {
          event: {
            name: 'save',
            context: { input: { '@path': '/selection' } },
          },
        },
      },
    ],
    { items: [{ id: 'A' }, { id: 'B' }], selection: [] },
  );
  t.after(view.dispose);
  await view.settle();
  view.container
    .querySelector<HTMLInputElement>('input[type=checkbox]')!
    .click();
  await view.settle();
  const input =
    view.container.querySelectorAll<HTMLInputElement>('input[type=text]')[1]!;
  expect(input.value).toBe('a');
  input.value = 'b';
  input.dispatchEvent(new Event('input', { bubbles: true }));
  await view.settle();
  expect(input.value).toBe('a');
  expect(view.errors).toContain(new core.SessionFault('RenderError').message);
  view.container.querySelector('button')!.click();
  await Promise.resolve();
  expect(view.sent.at(-1)).toMatchObject({
    action: { context: { input: ['a'] } },
  });
});

for (const staticChildren of [false, true]) {
  test(`a child write preserves a named null row draft (static=${staticChildren})`, async (t) => {
    const view = editableRows({ items: { A: null } });
    t.after(view.dispose);
    await view.edit(0, 'memo');
    if (staticChildren) {
      view.replace([{ id: 'root', component: 'Column', children: ['row'] }]);
      await view.settle();
    }
    view.update('/items/A/name', 'A');
    await view.save(0, 'memo');
  });
}

for (const namespace of ['$local', 'inputs', 'records']) {
  test(`a null ordinary record under /${namespace} changes owners on its first ID`, async (t) => {
    const path = `/${namespace}/order`;
    const view = render(
      [
        { id: 'root', component: 'Column', children: ['field', 'save'] },
        { ...rawInput(path + '/name'), id: 'field' },
        {
          id: 'save',
          component: 'Button',
          child: 'label',
          action: {
            event: { name: 'save', context: { input: { '@path': path } } },
          },
        },
        { id: 'label', component: 'Text', text: 'Save' },
      ],
      { [namespace]: { order: null } },
    );
    t.after(view.dispose);
    await view.settle();
    const field = view.container.querySelector('input')!;
    field.value = 'old';
    field.dispatchEvent(new Event('input', { bubbles: true }));
    await view.settle();
    view.update(path + '/id', 'B');
    await view.settle();
    view.container.querySelector('button')!.click();
    await Promise.resolve();
    expect(view.sent.at(-1)).toMatchObject({
      action: { context: { input: { id: 'B' } } },
    });
    expect(view.model.get(path)).toEqual({ id: 'B' });
  });
}

const bindingPathLengths = JSON.parse(
  readFileSync(
    new URL('../../../spec/fixtures/a2ui-v1/snapshot.json', import.meta.url),
    'utf8',
  ),
).bindingPathLengths;
for (const { absolute, bytes } of bindingPathLengths.filter(
  (entry: { accepted: boolean }) => entry.accepted,
)) {
  test(`an input and template can resolve a ${bytes}-byte path (absolute=${absolute})`, async (t) => {
    const prefix = (absolute ? '/' : '') + ('x'.repeat(1024) + '/').repeat(7);
    const path = prefix + 'x'.repeat(bytes - prefix.length);
    const keys = path.split('/').filter(Boolean);
    const field = render(
      [{ ...rawInput(path), id: 'root' }],
      keys.reduceRight<Record<string, unknown>>(
        (data, key) => ({ [key]: data }),
        {},
      ),
    );
    t.after(field.dispose);
    await field.settle();
    const input = field.container.querySelector('input')!;
    input.value = 'edited';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await field.settle();
    expect(field.model.get('/' + keys.join('/'))).toBe('edited');
    const listData = keys.reduceRight<unknown>(
      (data, key) => ({ [key]: data }),
      [{}],
    ) as Record<string, unknown>;
    const list = render(
      [
        template('root', 'label', path),
        { id: 'label', component: 'Text', text: 'Expanded' },
      ],
      listData,
    );
    t.after(list.dispose);
    await list.settle();
    expect(list.container.textContent).toContain('Expanded');
  });
}

for (const variant of ['shortText', 'number']) {
  test(`a rejected ${variant} edit restores the displayed value before saving`, async (t) => {
    const view = editableRows({ items: [{}] });
    t.after(view.dispose);
    view.replace([
      {
        id: 'field',
        component: 'TextField',
        label: 'Name',
        variant,
        value: { '@path': '/selection' },
      },
    ]);
    const saved = variant === 'number' ? '7' : 'confirmed';
    await view.edit(0, saved);
    await view.edit(
      0,
      variant === 'number'
        ? '0'.repeat(4 * 1024 * 1024 + 2) + '8'
        : 'x'.repeat(4 * 1024 * 1024 + 2),
    );
    expect(view.errors).toContain(
      new core.SessionFault('CapacityExceeded').message,
    );
    expect(view.inputs()[0]!.value).toBe(saved);
    await view.save(0, saved);
  });
}

for (const [sparse, noteFirst, confirm] of [
  [false, false, false],
  [true, false, false],
  [true, true, false],
  [true, true, true],
]) {
  test(`filling a vacant row expires its external draft (sparse=${sparse}, note first=${noteFirst}, confirm=${confirm})`, async (t) => {
    const view = editableRows({ items: sparse ? [] : [null] });
    if (sparse) view.model.set('/items/1/name', 'later');
    t.after(view.dispose);
    view.replace([
      { id: 'row', component: 'Column', children: ['field', 'note', 'save'] },
      {
        id: 'note',
        component: 'TextField',
        label: 'Note',
        value: { '@path': 'note' },
      },
    ]);
    if (noteFirst) await view.edit(1, 'local note');
    await view.edit(0, 'memo');
    if (!noteFirst && sparse) view.model.set('/items/0/note', 'local note');
    else if (!noteFirst) await view.edit(1, 'local note');
    if (confirm) view.update('/items/0/note', 'local note');
    else view.update('/items/0/name', 'A');
    expect(view.model.get('/items/0/note')).toBe('local note');
    await view.save(0, 'original');
  });
}

for (const [initial, draft] of [
  [[null], 'original'],
  [[{}], 'memo'],
  [{ A: null }, 'memo'],
] as const) {
  test(`a local child write preserves only the new row's draft (${JSON.stringify(initial)})`, async (t) => {
    const view = editableRows({ items: initial });
    t.after(view.dispose);
    view.replace([
      { id: 'row', component: 'Column', children: ['field', 'note', 'save'] },
      { ...rawInput('note'), id: 'note' },
    ]);
    await view.edit(0, 'memo');
    await view.edit(1, 'added');
    expect(
      view.model.get(`/items/${Array.isArray(initial) ? '0' : 'A'}/note`),
    ).toBe('added');
    await view.save(0, draft);
  });
}

for (const local of [true, false]) {
  test(`equal rows do not retain drafts across a collection kind change (${local})`, async (t) => {
    const row = { id: 'A' };
    const view = editableRows({ items: [row] });
    t.after(view.dispose);
    await view.edit(0, 'old');
    if (local) view.model.set('/items', { '0': row });
    else view.update('/items', { '0': row });
    await view.save(0, 'original');
  });
}

for (const initially of [null, {}]) {
  test(`a child write only expires a draft from a vacant row (${initially === null})`, async (t) => {
    const view = editableRows({ items: [initially] });
    t.after(view.dispose);
    await view.edit(0, 'memo');
    view.update('/items/0/name', 'A');
    await view.save(0, initially === null ? 'original' : 'memo');
  });
}

test('a draft just below the byte limit survives an oversized replacement', async (t) => {
  const view = editableRows(
    { items: [{ choices: [{}] }] },
    { inner: 'choices' },
  );
  t.after(view.dispose);
  await view.settle();
  const value = 'a'.repeat(4 * 1024 * 1024 - 1024);
  view.model.set('/selection', value);
  expect(view.model.get('/selection')).toBe(value);
  throws(() => view.model.set('/selection', value + 'a'.repeat(2048)), {
    name: 'SessionFault',
    code: 'CapacityExceeded',
  });
  expect(view.model.get('/selection')).toBe(value);
});

test('a picker constrains every pending child edit until rebound', async (t) => {
  const picker = {
    component: 'ChoicePicker',
    variant: 'multipleSelection',
    options: choices('a', 'b', 'c'),
  };
  const view = fieldView(['a', 'b'], picker);
  t.after(view.dispose);
  const root = { id: 'root', component: 'Column' };
  view.replace([
    { ...root, children: ['when', 'alias', 'save'] },
    rawInput('/$local/book/0'),
  ]);
  await view.type('b');
  await view.submit(['b', 'b'], true);
  await view.type('x');
  await view.submit(['x', 'b'], true);
  await view.type('c');
  await view.submit(['c', 'b']);
  view.replace([
    { ...root, children: ['alias', 'save'] },
    rawInput('/$local/book/1'),
  ]);
  await view.type('x');
  await view.submit(['c', 'x'], true);
  await view.type('c');
  await view.submit(['c', 'c'], true);
  await view.type('x');
  view.update('/$local/book/0', 'c');
  view.replace([{ ...root, children: ['save'] }]);
  await view.settle();
  await view.submit(['c', 'x'], true);
  view.replace([{ ...picker, id: 'when', value: { '@path': '/other' } }]);
  await view.settle();
  await view.submit(['c', 'x']);
  view.replace([{ ...picker, id: 'when', value: { '@path': '/$local/book' } }]);
  await view.settle();
  await view.submit(['c', 'x']);
  view.update('/$local/book/1', 'a');
  await view.submit(['c', 'a']);
});

test('an absent optional control does not block a parent read', async (t) => {
  const view = fieldView(
    { name: 'J' },
    {
      component: 'DateTimeInput',
      value: { '@path': '/$local/book/optional' },
    },
  );
  t.after(view.dispose);
  await view.settle();
  await view.submit({ name: 'J' });
});

test('a number edited through a text alias must be complete', async (t) => {
  const view = fieldView('3', {
    component: 'TextField',
    label: 'Qty',
    variant: 'number',
  });
  t.after(view.dispose);
  view.replace([
    { id: 'root', component: 'Column', children: ['when', 'alias', 'save'] },
    rawInput(),
  ]);
  const numeric = controls.numericInput;
  for (const invalid of numeric.invalid) {
    await view.type(invalid);
    await view.submit(invalid, true);
  }
  await view.type(numeric.valid);
  await view.submit(numeric.valid);
});

for (const hidden of [false, true]) {
  test(`local collision uses the draft's map roles (hidden: ${hidden})`, async (t) => {
    const rows = [
      { id: 'common', ja: 'A' },
      { id: 'common', ja: 'B' },
    ];
    const view = fieldView(rows, {
      ...rawInput('/$local/book/0/ja'),
      id: 'when',
    });
    t.after(view.dispose);
    view.replace([
      { id: 'root', component: 'Column', children: ['list', 'when', 'save'] },
      template('list', 'inner', '/$local/book'),
      template('inner', 'text', '.'),
      { id: 'text', component: 'Text', text: { '@path': '.' } },
    ]);
    await view.type('draft');
    if (hidden)
      view.replace([
        { id: 'root', component: 'Column', children: ['when', 'save'] },
        { id: 'inner', component: 'Column', children: [] },
      ]);
    flushSync(() => view.model.set('/$local/book/1/ja', 'draft'));
    await view.submit([rows[0], { ...rows[1], ja: 'draft' }]);
  });
}

for (const hidden of [false, true])
  test(`compare anonymous rows using the edit's map roles (hidden: ${hidden})`, async (t) => {
    const rows = [
      { id: 'common', ja: 'A' },
      { id: 'common', ja: 'B' },
    ];
    const view = fieldView(rows, {
      component: 'TextField',
      label: 'Name',
      value: { '@path': '/$local/book/0/ja' },
    });
    t.after(view.dispose);
    view.replace([
      { id: 'root', component: 'Column', children: ['list', 'when', 'save'] },
      template('list', 'inner', '/$local/book'),
      template('inner', 'text', '.'),
      { id: 'text', component: 'Text', text: { '@path': '.' } },
    ]);
    await view.type('draft');
    await view.submit([{ ...rows[0], ja: 'draft' }, rows[1]]);
    if (hidden) {
      view.replace([
        { id: 'root', component: 'Column', children: ['when', 'save'] },
        { id: 'inner', component: 'Column', children: [] },
        { ...rawInput('/$local/book/1/n'), id: 'when' },
      ]);
      await view.type('memo');
    }
    view.update('/$local/book/1/ja', 'A');
    await view.submit([
      rows[0],
      { ...rows[0], ...(hidden ? { n: 'memo' } : {}) },
    ]);
  });

for (const local of [false, true])
  test(`removing a ${local ? 'local' : 'confirmed'} row releases its numeric constraint`, async (t) => {
    const view = fieldView(
      '3',
      { component: 'TextField', label: 'Raw' },
      { items: local ? [] : [{ id: 'A' }] },
    );
    t.after(view.dispose);
    const root = { id: 'root', component: 'Column' };
    view.replace([
      { ...root, children: ['list', 'when', 'save'] },
      template('list', 'number', '/items'),
      { ...rawInput(), id: 'number', variant: 'number' },
    ]);
    if (local)
      flushSync(() => {
        view.model.set('/items/0/name', 'tmp');
      });
    await view.type('abc');
    await view.submit('abc', true);
    view.replace([{ ...root, children: ['when', 'save'] }]);
    await view.settle();
    await view.submit('abc', true);
    if (local) view.update('/items/0/name', null);
    else {
      view.replace([{ ...root, children: ['list', 'when', 'save'] }]);
      await view.settle();
      view.update('/items', []);
    }
    expect(view.model.get('/items')).toEqual([]);
    await view.settle();
    await view.submit('abc');
  });

const limits = JSON.parse(
  readFileSync(
    new URL(
      '../../../spec/fixtures/a2ui-v1/datetime-limits.json',
      import.meta.url,
    ),
    'utf8',
  ),
);
for (const { mode, value, min, max, valid } of [
  ...limits,
  { mode: 'time', value: '12:60:00', valid: false },
  { mode: 'datetime', value: '2026-12-21T12:30:00+25:00', valid: false },
]) {
  test(`validate ${mode} ${value} against ${min} to ${max} before sending`, async (t) => {
    const view = fieldView(
      '',
      {
        component: 'DateTimeInput',
        ...(mode !== 'omitted' && {
          enableTime: mode === 'time' || mode === 'datetime',
          enableDate: mode === 'date' || mode === 'datetime',
        }),
        ...(min && { min: { '@path': '/min' } }),
        ...(max && { max: { '@path': '/max' } }),
      },
      { ...(min && { min }), ...(max && { max }) },
    );
    t.after(view.dispose);
    view.replace([
      { id: 'root', component: 'Column', children: ['when', 'alias', 'save'] },
      rawInput(),
    ]);
    await view.type(value);
    await view.submit(value, !valid);
    await view.type('');
    await view.submit('');
  });
}

for (const number of [false, true]) {
  test(`an unfinished ${number ? 'number' : 'clock'} is still pending on confirmation until overwritten`, async (t) => {
    const value = number ? '3' : '2026-12-21T14:20:35Z';
    const view = number
      ? fieldView(value, {
          component: 'TextField',
          label: 'Qty',
          variant: 'number',
        })
      : clockView(value);
    t.after(view.dispose);
    await view.settle();
    if (number) {
      const input = view.container.querySelector('input')!;
      simulatePartialInput(input);
      input.value = '';
      input.dispatchEvent(new Event('input', { bubbles: true }));
    } else await view.change('time', '');
    await view.submit(value, true);
    const root = { id: 'root', component: 'Column' };
    view.replace([{ ...root, children: ['save'] }]);
    await view.settle();
    await view.submit(value, true);
    view.replace([{ id: 'when', component: 'Text', text: 'Review' }]);
    await view.settle();
    await view.submit(value, true);
    view.update('/unrelated', 'new');
    await view.submit(value, true);
    view.update('/$local/book', value);
    await view.submit(value);
  });
}

for (const ownerChange of ['id', 'binding']) {
  test(`a hidden incomplete edit expires on a change to the owner's ${ownerChange}`, async (t) => {
    const selection = '2026-12-21T14:20:35Z';
    const view = editableRows({
      items: [{ id: 'A' }],
      other: [{ id: 'A' }],
      selection,
    });
    t.after(view.dispose);
    view.replace([
      {
        id: 'field',
        component: 'DateTimeInput',
        enableDate: true,
        enableTime: true,
        value: { '@path': '/selection' },
      },
    ]);
    await view.settle();
    const time =
      view.container.querySelector<HTMLInputElement>('input[type=time]')!;
    time.value = '';
    time.dispatchEvent(new Event('change', { bubbles: true }));
    view.replace([{ id: 'row', component: 'Column', children: ['save'] }]);
    await view.save(0);
    if (ownerChange === 'id') view.update('/items/0/id', 'B');
    else view.replace([template('root', 'row', '/other')]);
    await view.save(0, selection);
  });
}

test('a later edit can complete an input after returning from confirmation', async (t) => {
  const value = '2026-12-21T14:20:35Z';
  const view = clockView(value);
  t.after(view.dispose);
  await view.settle();
  await view.change('time', '');
  const root = { id: 'root', component: 'Column' };
  view.replace([{ ...root, children: ['save'] }]);
  await view.submit(value, true);
  view.replace([{ ...root, children: ['when', 'save'] }]);
  await view.settle();
  await view.submit(value, true);
  await view.change('time', '14:21');
  await view.submit('2026-12-21T14:21:35Z');
});

function clockView(
  value: string,
  options: Record<string, unknown> = {},
  data: Record<string, unknown> = {},
) {
  return fieldView(
    value,
    {
      component: 'DateTimeInput',
      enableDate: true,
      enableTime: true,
      ...options,
    },
    data,
  );
}

function fieldView(
  value: unknown,
  options: { component: string; [key: string]: unknown },
  data: Record<string, unknown> = {},
) {
  const path = '/$local/book';
  const view = render(
    [
      { id: 'root', component: 'Column', children: ['when', 'save'] },
      {
        id: 'when',
        value: { '@path': path },
        ...options,
      },
      {
        id: 'save',
        component: 'Button',
        child: 'label',
        action: {
          event: { name: 'save', context: { input: { '@path': path } } },
        },
      },
      { id: 'label', component: 'Text', text: 'Save' },
    ],
    { $local: { book: value }, ...data },
  );
  const field = (type: 'date' | 'time') =>
    view.container.querySelector<HTMLInputElement>(`input[type=${type}]`)!;
  const { settle } = view;
  return {
    ...view,
    field,
    async type(next: string) {
      await settle();
      flushSync(() => {
        const input =
          view.container.querySelector<HTMLInputElement>('input[type=text]')!;
        input.value = next;
        input.dispatchEvent(new Event('input', { bubbles: true }));
      });
      await settle();
    },
    async reset(next: string) {
      view.update(path, next);
      await settle();
    },
    async change(type: 'date' | 'time', next: string) {
      flushSync(() => {
        const input = field(type);
        const { min, max } = input;
        // Happy DOM discards every assignment in an overnight range,
        // including a correction written by the synchronous change handler.
        const overnight = type === 'time' && max && min > max;
        if (overnight) input.min = input.max = '';
        input.value = next;
        input.dispatchEvent(new Event('change', { bubbles: true }));
        if (overnight) {
          input.min = min;
          input.max = max;
        }
      });
      await settle();
    },
    async submit(expected: unknown, blocked = false) {
      expect(view.model.get(path)).toEqual(expected);
      const count = view.sent.length;
      view.container.querySelector('button')!.click();
      await Promise.resolve();
      if (blocked) {
        expect(view.sent).toHaveLength(count);
        return;
      }
      expect(view.sent).toHaveLength(count + 1);
      expect(view.sent.at(-1)).toMatchObject({
        action: { context: { input: expected } },
      });
    },
  };
}

test('a rejected checkbox edit restores the displayed selection', async (t) => {
  const view = fieldView(false, { component: 'CheckBox', label: 'Done' });
  t.after(view.dispose);
  await view.settle();
  view.model.set('/pad', 'x'.repeat(4 * 1024 * 1024 - 16));
  const input = view.container.querySelector<HTMLInputElement>(
    'input[type=checkbox]',
  )!;
  input.click();
  input.blur();
  await view.settle();
  expect(input.checked).toBe(false);
  expect(view.errors).toContain(
    new core.SessionFault('CapacityExceeded').message,
  );
  await view.submit(false);
});

test('a rejected time edit restores the displayed confirmed time', async (t) => {
  const initial = '2026-12-21T14:20:00Z';
  const view = clockView(initial);
  t.after(view.dispose);
  await view.settle();
  view.model.set('/pad', 'x'.repeat(4 * 1024 * 1024 - 32));
  await view.change('time', '15:30');
  view.field('time').blur();
  expect(view.field('time').value).toBe('14:20');
  expect(view.errors).toContain(
    new core.SessionFault('CapacityExceeded').message,
  );
  await view.submit(initial);
});

test('a rejected date-only edit restores the displayed date', async (t) => {
  const initial = '2026-12-21';
  const view = clockView(initial, { enableTime: false });
  t.after(view.dispose);
  await view.settle();
  view.model.set('/pad', 'x'.repeat(4 * 1024 * 1024 - 32));
  await view.change('date', '2026-12-22');
  view.field('date').blur();
  expect(view.field('date').value).toBe(initial);
  expect(view.errors).toContain(
    new core.SessionFault('CapacityExceeded').message,
  );
  await view.submit(initial);
});

test('a rejected exclusive picker change restores its selected string', async (t) => {
  const view = fieldView('a', {
    component: 'ChoicePicker',
    variant: 'mutuallyExclusive',
    options: choices('a', 'b'),
  });
  t.after(view.dispose);
  await view.settle();
  view.model.set('/pad', 'x'.repeat(4 * 1024 * 1024 - 20));
  const [first, second] =
    view.container.querySelectorAll<HTMLInputElement>('input[type=radio]');
  expect(first!.checked).toBe(true);
  second!.click();
  await view.settle();
  expect(first!.checked).toBe(true);
  expect(second!.checked).toBe(false);
  expect(view.errors).toContain(
    new core.SessionFault('CapacityExceeded').message,
  );
  await view.submit('a', true);
});

// Chromium can keep a partial segment without changing the DOM value.
function simulatePartialInput(input: HTMLInputElement) {
  const validity = { badInput: true };
  Object.defineProperty(input, 'validity', { value: validity });
  return validity;
}

for (const [type, enableDate, enableTime] of [
  ['date', true, false],
  ['date', true, true],
  ['time', true, true],
  ['time', false, true],
] as const) {
  test(`an unfinished ${type} blocks submission on blur (${enableDate && enableTime ? 'combined' : 'single'})`, async (t) => {
    const view = clockView('', { enableDate, enableTime });
    t.after(view.dispose);
    await view.settle();
    await view.submit('');
    const input = view.field(type);
    const validity = simulatePartialInput(input);
    input.dispatchEvent(new Event('blur'));
    await view.submit('', true);
    if (enableDate && enableTime) {
      await view.change(type === 'time' ? 'date' : 'time', '');
      await view.submit('', true);
    }
    validity.badInput = false;
    input.dispatchEvent(new Event('blur'));
    await view.submit('');
  });
}

for (const type of ['date', 'time'] as const) {
  test(`clearing the last ${type} segment without change commits on blur`, async (t) => {
    const initial = type === 'date' ? '2026-12-21' : '14:20:35Z';
    const view = clockView(initial, {
      enableDate: type === 'date',
      enableTime: type === 'time',
    });
    t.after(view.dispose);
    await view.settle();
    const input = view.field(type);
    const validity = simulatePartialInput(input);
    input.value = '';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await view.submit(initial, true);
    validity.badInput = false;
    flushSync(() => input.dispatchEvent(new Event('blur')));
    await view.settle();
    await view.submit('');
    if (type === 'time') {
      await view.change('time', '15:30');
      await view.submit('15:30:35Z');
    }
  });
}

test('an incomplete literal clock leaves unrelated actions enabled', async (t) => {
  const view = clockView('A', { value: '2026-01-02T12:00:00Z' });
  t.after(view.dispose);
  await view.settle();
  await view.change('time', '');
  await view.submit('A');
});

test('an empty clock applies offset limits in the same zone as the first edit', async (t) => {
  const view = clockView('', { min: '2026-01-02T00:30:00+09:00' });
  t.after(view.dispose);
  await view.settle();
  expect(view.field('date').min).toBe('2026-01-01');
  await view.change('date', '2026-01-01');
  expect(view.field('time').min).toBe('15:30');
  await view.change('time', '15:30');
  await view.submit('2026-01-01T15:30:00');
});

test('a partial date cannot clear a previous value on change', async (t) => {
  const view = clockView('2026-12-21', { enableTime: false });
  t.after(view.dispose);
  await view.settle();
  const validity = simulatePartialInput(view.field('date'));
  await view.change('date', '');
  await view.submit('2026-12-21', true);
  validity.badInput = false;
  await view.change('date', '2026-12-22');
  await view.submit('2026-12-22');
});

test('date-only edits reject out-of-range days before replacing the last valid value', async (t) => {
  const min = '2026-12-18';
  const max = '2026-12-24';
  const view = clockView('2026-12-21', {
    enableTime: false,
    min,
    max,
  });
  t.after(view.dispose);
  await view.settle();
  for (const [day, expected] of [
    ['2026-12-15', '2026-12-21'],
    [min, min],
    ['2026-12-25', min],
    [max, max],
    ['', ''],
    ['2026-12-25', ''],
  ] as const) {
    await view.change('date', day);
    expect(view.field('date').value).toBe(expected);
    await view.submit(expected);
  }
});

test('date-only bounds allow typing a second digit before restoring on blur', async (t) => {
  const view = clockView('2026-12-21', {
    enableTime: false,
    min: '2026-12-18',
  });
  t.after(view.dispose);
  await view.settle();
  const date = view.field('date');
  date.focus();
  await view.change('date', '2026-12-02');
  expect(date.value).toBe('2026-12-02');
  expect(view.model.get('/$local/book')).toBe('2026-12-21');
  await view.change('date', '2026-12-23');
  date.blur();
  await view.submit('2026-12-23');
  date.focus();
  await view.change('date', '2026-12-15');
  date.blur();
  expect(date.value).toBe('2026-12-23');
  await view.submit('2026-12-23');
});

test('a numeric field distinguishes an unfinished sign from an explicit clear', async (t) => {
  for (const initial of ['', '3']) {
    const view = fieldView(initial, {
      component: 'TextField',
      variant: 'number',
      label: 'Amount',
    });
    t.after(view.dispose);
    await view.settle();
    await view.submit(initial);
    const field =
      view.container.querySelector<HTMLInputElement>('input[type=number]')!;
    const validity = simulatePartialInput(field);
    function type(value: string) {
      flushSync(() => {
        field.value = value;
        field.dispatchEvent(new Event('input', { bubbles: true }));
        field.dispatchEvent(new Event('blur'));
      });
    }
    type('');
    await view.submit(initial, true);
    validity.badInput = false;
    type('5');
    await view.submit('5');
    validity.badInput = true;
    type('');
    await view.submit('5', true);
    validity.badInput = false;
    flushSync(() => field.dispatchEvent(new Event('blur')));
    await view.submit('');
    type('7');
    type('');
    await view.submit('');
  }
});

test('a pending date becomes valid before blur when the minimum changes', async (t) => {
  const view = clockView(
    '2026-12-21',
    { enableTime: false, min: { '@path': '/start' } },
    { start: '2026-12-18' },
  );
  t.after(view.dispose);
  await view.settle();
  const date = view.field('date');
  date.focus();
  await view.change('date', '2026-12-02');
  await view.submit('2026-12-21', true);
  view.update('/start', '2026-12-01');
  await view.settle();
  flushSync(() => date.blur());
  expect(date.value).toBe('2026-12-02');
  await view.submit('2026-12-02');
});

test('an in-range digit does not rewrite unchanged date limits', async (t) => {
  const view = clockView('2026-12-21T14:20:00Z');
  t.after(view.dispose);
  await view.settle();
  const date = view.field('date');
  date.focus();
  const assignments: string[] = [];
  for (const side of ['min', 'max'] as const) {
    const current = date[side];
    Object.defineProperty(date, side, {
      get: () => current,
      set: () => {
        assignments.push(side);
      },
    });
  }
  await view.change('date', '2026-12-02');
  await view.change('date', '2026-12-23');
  date.blur();
  expect(assignments).toEqual([]);
  await view.submit('2026-12-23T14:20:00Z');
});

test('a combined clock defers clamping until the user finishes typing', async (t) => {
  const view = clockView('2026-12-21T14:20:00Z', { min: '2026-12-18' });
  t.after(view.dispose);
  await view.settle();
  const date = view.field('date');
  date.focus();
  await view.change('date', '2026-12-02');
  expect(date.value).toBe('2026-12-02');
  await view.submit('2026-12-21T14:20:00Z', true);
  await view.change('date', '2026-12-23');
  date.blur();
  await view.submit('2026-12-23T14:20:00Z');
  date.focus();
  await view.change('date', '2026-12-02');
  flushSync(() => date.blur());
  await view.settle();
  expect(date.value).toBe('2026-12-18');
  await view.submit('2026-12-18T14:20:00Z');
});

test('blurring an unfinished date keeps the owner of the last edit', async (t) => {
  const book = '2026-12-21T14:20:35Z';
  const view = clockView(book, {}, { id: 'A' });
  t.after(view.dispose);
  await view.settle();
  await view.change('time', '');
  await view.change('date', '2027-03-04');
  view.model.set('/id', 'B');
  view.field('date').focus();
  view.field('date').blur();
  view.update('/id', 'A');
  await view.settle();
  expect(view.field('date').value).toBe('2027-03-04');
  expect(view.field('time').value).toBe('');
  await view.submit(book, true);
  await view.change('time', '12:30');
  await view.submit('2027-03-04T12:30:35Z');
});

test('blurring a partial number does not transfer it to a temporary ID', async (t) => {
  const view = fieldView(
    '3',
    { component: 'TextField', variant: 'number', label: 'Amount' },
    { id: 'A' },
  );
  t.after(view.dispose);
  await view.settle();
  const field = view.container.querySelector<HTMLInputElement>('input')!;
  simulatePartialInput(field);
  field.value = '';
  field.dispatchEvent(new Event('input', { bubbles: true }));
  view.model.set('/id', 'B');
  field.focus();
  field.blur();
  view.update('/id', 'A');
  await view.settle();
  await view.submit('3', true);
});

for (const change of ['before', 'during', 'root']) {
  test(`an incomplete date resets on ID change (${change})`, async (t) => {
    const book = '2026-12-21T14:20:35Z';
    const view = clockView(book, {}, { id: 'A' });
    if (change === 'before') view.model.set('/id', 'B');
    t.after(view.dispose);
    await view.settle();
    await view.change('time', '');
    if (change === 'during') view.model.set('/id', 'B');
    await view.change('date', '2027-03-04');
    if (change !== 'root') view.update('/id', 'A');
    else view.update('/', { id: 'B', $local: { book } });
    await view.settle();
    expect(view.field('date').value).toBe('2026-12-21');
    expect(view.field('time').value).toBe('14:20');
    await view.change('time', '12:30');
    await view.submit('2026-12-21T12:30:35Z');
  });
}

test('a root replacement discards the hidden suffix of a cleared time field', async (t) => {
  const view = clockView('14:20:35Z', { enableDate: false }, { id: 'A' });
  t.after(view.dispose);
  await view.settle();
  await view.change('time', '');
  await view.submit('');
  view.update('///', { id: 'B', $local: { book: '' } });
  await view.settle();
  await view.change('time', '12:30');
  await view.submit('12:30');
});

test('a time-only field can clear and recover hidden seconds and zone on re-entry', async (t) => {
  for (const suffix of [':35.987+09:00', ':00Z']) {
    const view = clockView('17:20' + suffix, { enableDate: false });
    t.after(view.dispose);
    await view.settle();
    await view.change('time', '');
    await view.submit('');
    await view.change('time', '17:50');
    await view.submit('17:50' + suffix);
    await view.reset('18:20:13-03:00');
    await view.change('time', '18:21');
    await view.submit('18:21:13-03:00');
  }
});

test('a server reset replaces both incomplete controls even when one displayed part is unchanged', async (t) => {
  const view = clockView('2026-12-21T14:20:35Z');
  t.after(view.dispose);
  await view.settle();
  await view.change('date', '');
  await view.change('time', '15:45');
  await view.reset('2026-12-22T14:20:59Z');
  expect(view.field('date').value).toBe('2026-12-22');
  expect(view.field('time').value).toBe('14:20');
  await view.change('date', '2026-12-23');
  await view.submit('2026-12-23T14:20:59Z');
  await view.change('time', '');
  await view.change('date', '2026-12-25');
  await view.reset('2026-12-23T14:20:00Z');
  expect(view.field('date').value).toBe('2026-12-23');
  expect(view.field('time').value).toBe('14:20');
});

test('changing the binding resets both fields even when the new value is identical', async (t) => {
  const initial = '2026-12-20T23:30:00Z';
  const view = clockView(initial, {}, { other: initial });
  t.after(view.dispose);
  await view.settle();
  await view.change('time', '');
  await view.change('date', '2026-12-21');
  view.replace([
    {
      id: 'when',
      component: 'DateTimeInput',
      enableDate: true,
      enableTime: true,
      value: { '@path': '/other' },
    },
  ]);
  await view.settle();
  expect(view.field('date').value).toBe('2026-12-20');
  expect(view.field('time').value).toBe('23:30');
  await view.change('time', '16:40');
  expect(view.model.get('/other')).toBe('2026-12-20T16:40:00Z');
  await view.submit(initial);
});

test('clearing both date and time commits the empty value in either order', async (t) => {
  const value = '2026-12-21T14:20:35Z';
  for (const first of ['date', 'time'] as const) {
    const view = clockView(value);
    t.after(view.dispose);
    await view.settle();
    await view.change(first, '');
    await view.submit(value, true);
    await view.change(first === 'date' ? 'time' : 'date', '');
    await view.submit('');
  }
});

test('the final clock value respects exact boundaries in the original zone', async (t) => {
  for (const [value, min, max, upper, lower] of [
    [
      '2026-12-21T14:20:35Z',
      '2026-12-21T13:00:50Z',
      '2026-12-21T15:30:00Z',
      '2026-12-21T15:30:00Z',
      '2026-12-21T13:00:50Z',
    ],
    [
      '2026-12-21T14:20:35.999+09:00',
      '2026-12-21T04:00:51.25Z',
      '2026-12-21T06:30:35.998Z',
      '2026-12-21T15:30:35.998+09:00',
      '2026-12-21T13:00:51.25+09:00',
    ],
    [
      '14:20:35+09:00',
      '13:00:50',
      '15:30:00',
      '15:30:00+09:00',
      '13:00:50+09:00',
    ],
  ] as const) {
    // A zone-free wall time is a dynamic bound. Basic requires an offset
    // on literal times, even when the current value already has a zone.
    const view = value.includes('T')
      ? clockView(value, { min, max })
      : clockView(
          value,
          {
            min: { '@path': '/min' },
            max: { '@path': '/max' },
            enableDate: false,
          },
          { min, max },
        );
    t.after(view.dispose);
    await view.settle();
    await view.change('time', '15:30');
    await view.submit(upper);
    await view.change('time', '13:00');
    await view.submit(lower);
  }
});

test('time-only bounds keep the selected date when clamping hidden seconds', async (t) => {
  const view = clockView('2026-12-21T14:20:35Z', { max: '15:30:00Z' });
  t.after(view.dispose);
  await view.settle();
  expect(view.field('time').max).toBe('15:30');
  await view.change('time', '15:30');
  await view.submit('2026-12-21T15:30:00Z');
  await view.change('date', '2026-12-23');
  await view.submit('2026-12-23T15:30:00Z');
});

test('a changed calendar limit clamps the day but preserves the edited clock', async (t) => {
  for (const [side, initialBound, nextBound] of [
    ['max', '2026-12-24', '2026-12-22'],
    ['min', '2026-12-22', '2026-12-24'],
  ] as const) {
    const view = clockView(
      '2026-12-23T14:00:35Z',
      { [side]: { '@path': '/cutoff' } },
      { cutoff: initialBound },
    );
    t.after(view.dispose);
    await view.settle();
    view.update('/cutoff', nextBound);
    await view.settle();
    expect(view.field('date')[side]).toBe(nextBound);
    await view.change('time', '14:45');
    await view.submit(nextBound + 'T14:45:35Z');
    expect(view.field('date').value).toBe(nextBound);
    await view.change('time', '16:40');
    await view.submit(nextBound + 'T16:40:35Z');
  }
});

test('a correction to the current value also resets the displayed time', async (t) => {
  const view = clockView('23:00:00Z', {
    enableDate: false,
    min: '23:00:00Z',
    max: '05:00:00Z',
  });
  t.after(view.dispose);
  await view.settle();
  await view.change('time', '21:00');
  expect(view.field('time').value).toBe('23:00');
  await view.submit('23:00:00Z');
});

for (const source of ['data', 'component']) {
  test(`changing a ${source} bound keeps an incomplete clock edit`, async (t) => {
    const initial = '2026-12-19T10:00:00Z';
    const view = clockView(
      '2026-12-20T23:30:00Z',
      { min: source === 'data' ? { '@path': '/start' } : initial },
      { start: initial },
    );
    t.after(view.dispose);
    await view.settle();
    await view.change('time', '');
    await view.change('date', '2026-12-21');
    const min = '2026-12-21T11:00:00Z';
    if (source === 'data') view.update('/start', min);
    else
      view.replace([
        {
          id: 'when',
          component: 'DateTimeInput',
          enableDate: true,
          enableTime: true,
          value: { '@path': '/$local/book' },
          min,
        },
      ]);
    await view.settle();
    expect(view.field('date').value).toBe('2026-12-21');
    expect(view.field('time').value).toBe('');
    expect(view.field('time').min).toBe('11:00');
    await view.change('time', '16:40');
    await view.submit('2026-12-21T16:40:00Z');
  });
}

test('a cleared time keeps its suffix only on the same binding', async (t) => {
  const view = clockView(
    '17:20:35+09:00',
    { enableDate: false },
    { other: '', start: '10:00:00' },
  );
  t.after(view.dispose);
  await view.settle();
  for (const path of ['/$local/book', '/other']) {
    await view.change('time', '');
    view.replace([
      {
        id: 'when',
        component: 'DateTimeInput',
        enableDate: false,
        enableTime: true,
        value: { '@path': path },
        min: { '@path': '/start' },
      },
    ]);
    await view.settle();
    await view.change('time', '17:50');
    expect(view.model.get(path)).toBe(
      path === '/other' ? '17:50' : '17:50:35+09:00',
    );
  }
});

test('a date with no time inside mixed limits restores both fields', async (t) => {
  const initial = '2026-12-21T13:20:35Z';
  for (const [min, max, invalid] of [
    ['2026-12-20T16:00:00Z', '15:30:00Z', '2026-12-20'],
    ['12:00:00Z', '2026-12-22T11:30:00Z', '2026-12-22'],
  ] as const) {
    const view = clockView(initial, { min, max });
    t.after(view.dispose);
    await view.settle();
    await view.change('date', invalid);
    expect(view.field('date').value).toBe('2026-12-21');
    expect(view.field('time').value).toBe('13:20');
    await view.submit(initial);
  }
});

test('clearing and restoring both date and time preserves the displayed offset and seconds', async (t) => {
  const view = clockView('2026-12-21T14:20:35+09:00', {
    max: '2026-12-21T07:00:00Z',
  });
  t.after(view.dispose);
  await view.settle();
  await view.change('time', '');
  await view.change('date', '');
  await view.submit('');
  await view.change('date', '2026-12-21');
  expect(view.field('time').max).toBe('16:00');
  await view.change('time', '15:30');
  await view.submit('2026-12-21T15:30:35+09:00');
});

test('only daily limits can wrap around midnight', async (t) => {
  const initial = '2026-12-21T13:20:00Z';
  for (const day of ['', '2026-12-21T']) {
    const view = clockView(
      initial,
      { min: { '@path': '/start' }, max: day + '15:00:00Z' },
      { start: day + '12:00:00Z' },
    );
    t.after(view.dispose);
    await view.settle();
    await view.change('time', '13:30');
    const draft = '2026-12-21T13:30:00Z';
    view.replace([
      { id: 'root', component: 'Column', children: ['when', 'save', 'cancel'] },
      {
        id: 'cancel',
        component: 'Button',
        child: 'label',
        action: { event: { name: 'cancel' } },
      },
    ]);
    view.update('/start', day + '14:00:00Z');
    await view.settle();
    await view.submit(draft, true);
    view.update('/start', day + '16:00:00Z');
    await view.settle();
    if (day) {
      view.container.querySelectorAll('button')[1]!.click();
      await Promise.resolve();
      expect(view.sent).toMatchObject([{ action: { name: 'cancel' } }]);
      await view.submit(draft, true);
      const root = { id: 'root', component: 'Column' };
      view.replace([{ ...root, children: ['save'] }]);
      await view.settle();
      await view.submit(draft, true);
      view.update('/start', day + '12:00:00Z');
      await view.settle();
      await view.submit(draft);
      view.update('/start', day + '16:00:00Z');
      await view.settle();
      await view.submit(draft, true);
      view.replace([{ ...root, children: ['when', 'save'] }]);
      await view.settle();
    }
    await view.change('time', '18:00');
    await view.submit(day ? draft : '2026-12-21T18:00:00Z', !!day);
  }
});

test('time-only bounds can cross midnight in the displayed offset', async (t) => {
  for (const day of ['', '2026-12-21T']) {
    const view = clockView(day + '23:50:35+09:00', {
      enableDate: !!day,
      min: '14:30:50.123456Z',
      max: '15:30:00Z',
    });
    t.after(view.dispose);
    await view.settle();
    expect(view.field('time').min).toBe('23:30');
    expect(view.field('time').max).toBe('00:30');
    await view.change('time', '00:15');
    await view.submit(day + '00:15:35+09:00');
    await view.change('time', '00:30');
    await view.submit(day + '00:30:00+09:00');
    await view.change('time', '23:30');
    await view.submit(day + '23:30:50.123456+09:00');
    await view.change('time', '23:45');
    await view.submit(day + '23:45:50.123456+09:00');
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
    const view = clockView(original, { enableDate: !!date });
    t.after(view.dispose);
    await view.settle();
    expect(view.field('time').value).toBe('17:20');
    if (date) {
      expect(view.field('date').value).toBe('2026-12-20');
      if (suffix === ':00Z') {
        await view.change('time', '');
        expect(view.field('time').value).toBe('');
        await view.submit(original, true);
      }
    }
    await view.change('time', '17:42');
    expect(view.field('time').value).toBe('17:42');
    const edited = date + '17:42' + suffix;
    await view.submit(edited);
    if (!date) continue;
    if (suffix === ':00Z') {
      await view.change('date', '');
      expect(view.field('date').value).toBe('');
      await view.change('time', '17:43');
      await view.submit(edited, true);
    } else await view.change('time', '17:43');
    await view.change('date', '2026-12-21');
    await view.submit('2026-12-21' + date.at(-1) + '17:43' + suffix);
    await view.reset(original);
    expect(view.field('date').value).toBe('2026-12-20');
    expect(view.field('time').value).toBe('17:20');
    for (const day of ['2027-01-10', '2027-01-11']) {
      await view.change('date', day);
      expect(view.field('time').value).toBe('17:20');
      await view.submit(day + date.at(-1) + '17:20' + suffix);
    }
  }
});

test('a partial clock blocks Save until completed or invalidated by its owner', async (t) => {
  const view = clockView('2026-12-21T14:20:35Z', {}, { id: 'A' });
  t.after(view.dispose);
  await view.settle();
  await view.change('time', '');
  await view.change('date', '2027-03-04');
  await view.submit('2026-12-21T14:20:35Z', true);
  view.update('/id', 'B');
  await view.settle();
  expect(view.field('date').value).toBe('2026-12-21');
  expect(view.field('time').value).toBe('14:20');
  await view.submit('2026-12-21T14:20:35Z');
});
for (const mode of ['scalar', 'partial', 'named', 'vacant']) {
  test(`compare displayed owners on projection changes (${mode})`, async (t) => {
    const vacant = mode === 'vacant';
    const named = mode === 'named';
    const partial = mode === 'partial';
    const view = fieldView(
      partial ? '3' : 'original',
      {
        ...rawInput('/$local/book'),
        id: 'when',
        ...(partial ? { variant: 'number' } : {}),
      },
      {
        groups: [{ id: 'A' }],
        flags: [{ id: 'X' }],
        choices: vacant
          ? [null]
          : named
            ? { A: null }
            : partial
              ? [{ id: 'B' }]
              : ['Red'],
        boxes: [{}],
      },
    );
    t.after(view.dispose);
    view.replace([
      {
        id: 'root',
        component: 'Column',
        children: named
          ? ['choices', 'save']
          : ['groups', 'flags', 'choices', 'save'],
      },
      template('groups', 'first', '/groups'),
      template('flags', 'identity', '/flags'),
      template('choices', named ? 'row' : 'when', '/choices'),
      { id: 'row', component: 'Column', children: ['first', 'when'] },
      {
        ...rawInput(
          vacant
            ? '/choices/0/name'
            : named
              ? 'id'
              : partial
                ? '/choices/0/id'
                : '/choices/0',
        ),
        id: 'first',
      },
      { ...rawInput('/groups/0/id'), id: 'identity' },
    ]);
    async function change(i: number, value: string, incomplete = false) {
      await view.settle();
      flushSync(() => {
        const input = view.container.querySelectorAll('input')[i]!;
        if (incomplete) simulatePartialInput(input);
        input.value = value;
        input.dispatchEvent(new Event('input', { bubbles: true }));
      });
    }
    if (named) {
      await change(0, 'X');
      await change(1, 'memo');
      for (let repeat = 0; repeat < 2; repeat++) {
        view.update('/choices/A/id', 'X');
        await view.submit('memo');
      }
      view.update('/choices/A/id', 'Y');
      await view.submit('original');
      return;
    }
    await change(0, partial ? 'B2' : 'Blue');
    if (!partial && !vacant) await change(2, 'for Blue');
    await change(1, 'A2');
    expect(view.model.get('/choices/0')).toEqual(
      vacant ? null : partial ? { id: 'B' } : 'Red',
    );
    if (!partial) await view.submit('original');
    await change(2, partial ? '' : 'for Red', partial);
    view.replace([template('flags', 'identity', '/boxes')]);
    await view.settle();
    expect(view.model.get('/choices/0')).toEqual(
      vacant ? { name: 'Blue' } : partial ? { id: 'B2' } : 'Blue',
    );
    await view.submit(partial ? '3' : 'original');
  });
}

for (const memo of [false, true])
  test(`a scalar row keeps its own replacement (prior memo: ${memo})`, async (t) => {
    const view = fieldView(
      'original',
      { ...rawInput('/$local/book'), id: 'when' },
      { choices: ['Red'] },
    );
    t.after(view.dispose);
    view.replace([
      { id: 'root', component: 'Column', children: ['choices', 'save'] },
      template('choices', 'row', '/choices'),
      { id: 'row', component: 'Column', children: ['when', 'choice'] },
      { ...rawInput('/choices/0'), id: 'choice' },
    ]);
    await view.settle();
    if (memo) await view.type('for Red');
    flushSync(() => {
      const input = view.container.querySelectorAll('input')[1]!;
      input.value = 'Blue';
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(view.model.get('/choices/0')).toBe('Blue');
    await view.submit('original');
  });

for (const mode of ['self', 'collection']) {
  test(`temporary identity restores the original row owner (${mode})`, async (t) => {
    const self = mode === 'self';
    const view = fieldView(
      'original',
      { ...rawInput('/$local/book'), id: 'when' },
      {
        groups: [{ id: 'A', choices: ['Red'] }],
        flags: [{ id: 'X' }],
        items: { '0': 'A', id: 'X' },
      },
    );
    t.after(view.dispose);
    view.replace([
      {
        id: 'root',
        component: 'Column',
        children: ['groups', 'flags', ...(self ? [] : ['items']), 'save'],
      },
      template('groups', self ? 'inner' : 'pick', '/groups'),
      template('inner', 'choice', 'choices'),
      template('items', 'when', '/items'),
      { ...rawInput('/groups/0/choices/0'), id: 'choice' },
      {
        id: 'pick',
        component: 'ChoicePicker',
        variant: 'mutuallyExclusive',
        options: choices('A', 'B'),
        value: { '@path': '/items' },
      },
      template('flags', 'identity', '/flags'),
      { ...rawInput('/groups/0/id'), id: 'identity' },
    ]);
    const enter = async (i: number, value: string) => {
      await view.settle();
      flushSync(() => {
        const field =
          view.container.querySelectorAll<HTMLInputElement>('input[type=text]')[
            i
          ]!;
        field.value = value;
        field.dispatchEvent(new Event('input', { bubbles: true }));
      });
      await view.settle();
    };
    await view.settle();
    if (self) {
      await enter(0, 'Blue');
      expect(view.model.get('/groups/0/choices/0')).toBe('Blue');
      await enter(1, 'B');
      expect(view.model.get('/groups/0/choices/0')).toBe('Red');
      await enter(1, 'A');
      expect(view.model.get('/groups/0/choices/0')).toBe('Blue');
    } else {
      flushSync(() =>
        view.container
          .querySelector<HTMLInputElement>('input[type=radio]')!
          .click(),
      );
      await enter(1, 'memo');
      expect(view.model.get('/items')).toEqual(['A']);
      await view.submit('memo');
      await enter(0, 'B');
      expect(view.model.get('/items/0')).toBe('A');
      await view.submit('original');
    }
  });
}
