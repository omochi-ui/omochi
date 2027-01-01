import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { A2uiSnapshot } from '@omochi-ui/core';
import { DeclarationError, Reconciler } from '@omochi-ui/sdk';
import { chromium } from './cdp.mjs';

const fixture = (name) =>
  Bun.file(
    new URL('../../spec/fixtures/a2ui-v1/' + name + '.json', import.meta.url),
  ).json();
const { initialMessages } = await fixture('basic');
const [{ action }] = await fixture('actions');
const [list, field] = await fixture('catalog');
const { messages } = await fixture('snapshot');
const form = structuredClone(initialMessages);
const components = form[1].updateComponents.components;
components[0].text = 'Temperature';
components[0]['@metadata'] = { extensions: { omochiHeading: 'h2' } };
components[0]['@accessibility'] = { live: 'polite' };
const sent = [];
let socket;
let replay;
const server = Bun.serve({
  hostname: '127.0.0.1',
  port: 0,
  fetch(req, server) {
    const path = new URL(req.url).pathname;
    if (path === '/ws' && server.upgrade(req)) return;
    if (path !== '/' && !/^\/assets\/[\w.-]+$/.test(path))
      return new Response(null, { status: 404 });
    return new Response(
      Bun.file(
        'packages/dev-server/dist' + (path === '/' ? '/index.html' : path),
      ),
    );
  },
  websocket: {
    open(ws) {
      if (replay) {
        for (const item of replay) ws.send(JSON.stringify(item));
        return;
      }
      socket = ws;
      for (const item of [
        {
          version: '1.0',
          createSurface: {
            surfaceId: 'sibling',
            catalogId:
              'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json',
          },
        },
        {
          version: '1.0',
          updateComponents: {
            surfaceId: 'sibling',
            components: [
              { component: 'Text', id: 'root', text: 'Sibling surface' },
            ],
          },
        },
        ...form,
      ])
        ws.send(JSON.stringify(item));
    },
    message(_, data) {
      sent.push(JSON.parse(data));
    },
  },
});
const directory = await mkdtemp(join(tmpdir(), 'omochi-a2ui-'));
let browser;
try {
  browser = await chromium(directory);
  const tab = await browser.tab();
  await tab.command('Page.navigate', { url: server.url.href });
  async function waitFor(expression, page = tab) {
    // Page.navigate can resolve while the new document is still parsing its head.
    const ready = `document.body !== null && (${expression})`;
    for (let i = 0; i < 150; i++) {
      if (await page.evaluate(ready)) return;
      await Bun.sleep(50);
    }
    throw Error(
      expression +
        ' ' +
        (await page.evaluate('document.body?.innerHTML ?? ""')).slice(0, 1800) +
        ' ' +
        JSON.stringify(sent),
    );
  }
  await waitFor(
    `document.querySelector('h2[aria-live="polite"]')?.textContent==='Temperature' && document.body.innerText.includes('Sibling surface') && !!document.querySelector('button') && !!document.querySelector('input[type=range]')`,
  );
  const slider = components.find(({ component }) => component === 'Slider');
  const updateMax = (max) =>
    socket.send(
      JSON.stringify({
        version: '1.0',
        updateComponents: {
          surfaceId: form[1].updateComponents.surfaceId,
          components: [{ ...slider, max }],
        },
      }),
    );
  const sliderValue = 'document.querySelector("input[type=range]").value';
  await waitFor(`${sliderValue} === '50'`);
  updateMax(30);
  await waitFor(`${sliderValue} === '30'`);
  updateMax(slider.max);
  await waitFor(`${sliderValue} === '50'`);
  await tab.evaluate(`(()=>{
    const slider=document.querySelector('input[type=range]');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(slider,'75');
    slider.dispatchEvent(new Event('input',{bubbles:true}));
    document.querySelector('button').click();
  })()`);
  for (let i = 0; i < 100 && !sent.some((m) => m.action); i++)
    await Bun.sleep(20);
  const actual = sent.find((m) => m.action);
  assert.deepEqual(actual, {
    version: '1.0',
    action: { ...action, timestamp: actual?.action.timestamp },
  });
  if (process.env.OMOCHI_SCREENSHOT)
    await writeFile(
      process.env.OMOCHI_SCREENSHOT,
      Buffer.from((await tab.command('Page.captureScreenshot')).data, 'base64'),
    );
  const send = (message) => socket.send(JSON.stringify(message));
  const remove = () =>
    send({ version: '1.0', deleteSurface: { surfaceId: 'main' } });
  remove();
  // Read the rendered model through a real action. A missing initial key
  // and a present null field would otherwise produce identical text.
  const nodes = messages[0].createSurface.components;
  nodes.find((node) => node.id === 'root').id = 'items';
  nodes.push(
    { id: 'root', component: 'Column', children: ['items', 'inspect'] },
    { id: 'caption', component: 'Text', text: 'Inspect' },
    {
      id: 'inspect',
      component: 'Button',
      child: 'caption',
      action: {
        event: { name: 'inspect', context: { input: { '@path': '/' } } },
      },
    },
  );
  const snapshot = new A2uiSnapshot();
  for (const message of messages) {
    snapshot.apply(message);
    send(message);
  }
  await waitFor(
    "document.body.innerText.includes('tea') && !document.body.innerText.includes('water')",
  );
  // A separate connection receives only the materialized replay.
  replay = snapshot.messages();
  assert.deepEqual(
    replay.find((m) => m.updateDataModel).updateDataModel.value,
    (await fixture('snapshot')).expectedData,
  );
  const fresh = await browser.tab();
  await fresh.command('Page.navigate', { url: server.url.href });
  await waitFor(
    "document.body.innerText.includes('tea') && !document.body.innerText.includes('water')",
    fresh,
  );
  const labels =
    "Array.from(document.querySelectorAll('.omochi-surface')).map(e=>e.innerText).find(t=>t.includes('tea'))";
  const liveText = await tab.evaluate(labels);
  assert.ok(liveText);
  assert.equal(await fresh.evaluate(labels), liveText);
  for (const page of [tab, fresh]) {
    const start = sent.length;
    await page.evaluate("document.querySelector('button').click()");
    const inspect = () =>
      sent.slice(start).find((m) => m.action?.name === 'inspect');
    for (let i = 0; i < 100 && !inspect(); i++) await Bun.sleep(20);
    assert.deepEqual(
      inspect()?.action.context.input,
      (await fixture('snapshot')).expectedData,
    );
  }
  replay = undefined;
  await tab.command('Page.bringToFront');

  // Move from editor to confirmation without sending the local draft.
  remove();
  const confirm = (await fixture('data-model')).find(
    (test) => test.name === 'confirm inputs',
  );
  const declaration = (await fixture('basic')).declaration;
  const reconciler = new Reconciler([], '1.0');
  function render(root, data) {
    for (const message of reconciler.render({ ...declaration, root, data }))
      send(message);
  }
  render(confirm.root, confirm.before);
  await waitFor("document.querySelector('input')?.value === 'Initial'");
  await tab.evaluate(`(() => {
    const editor = document.querySelector('input');
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(editor,'Edited');
    editor.dispatchEvent(new Event('input',{bubbles:true}));
  })()`);
  assert.throws(() => render(confirm.afterRoot, confirm.rejected));
  render(confirm.afterRoot, confirm.after);
  await waitFor(
    "!document.querySelector('input') && document.body.innerText.includes('Edited')",
  );
  await tab.evaluate("document.querySelector('button').click()");
  const save = () => sent.find((m) => m.action?.name === 'save');
  for (let i = 0; i < 100 && !save(); i++) await Bun.sleep(20);
  assert.equal(save()?.action.context.input, 'Edited');

  // Replay only SDK output. Enter both local edits through live controls.
  remove();
  const sparse = (await fixture('data-model')).find(
    (test) =>
      test.name ===
      'submit a list with multiple gaps and confirm all rows except the first gap',
  );
  const start = sent.length;
  for (const message of sparse.initialMessages) send(message);
  const enter = (index, value) =>
    tab.evaluate(`(() => {
    const field = document.querySelectorAll('input')[${index}];
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(field, ${JSON.stringify(value)});
    field.dispatchEvent(new Event('input', {bubbles:true}));
  })()`);
  await waitFor("document.querySelectorAll('input').length === 3");
  await enter(0, 'Tea');
  await waitFor("document.querySelectorAll('input').length === 6");
  await enter(3, 'Edited');
  await waitFor("document.querySelectorAll('input')[3]?.value === 'Edited'");
  for (const message of sparse.messages) send(message);
  await waitFor(
    "!document.querySelector('input') && document.querySelector('button')?.innerText === 'Save'",
  );
  const saves = () =>
    sent.slice(start).filter((m) => m.action?.name === 'save');
  assert.equal(saves().length, 0);
  await tab.evaluate("document.querySelector('button').click()");
  for (let i = 0; i < 100 && !saves().length; i++) await Bun.sleep(20);
  assert.deepEqual(
    saves().map((m) => m.action.context.input),
    [sparse.expectedInputs.rows],
  );

  // Observe the actual bound controls and the message on the socket.
  // A label change after each patch is a barrier even for unchanged inputs.
  const ownership = await fixture('draft-ownership');
  const create = (surface) => {
    remove();
    send({
      version: '1.0',
      createSurface: { ...initialMessages[0].createSurface, ...surface },
    });
  };
  const clickSave = async (id, index = 0) => {
    const first = sent.length;
    send({
      version: '1.0',
      updateComponents: {
        surfaceId: 'main',
        components: [{ id: 'label', component: 'Text', text: id }],
      },
    });
    await waitFor(
      `document.querySelectorAll("button")[${index}]?.innerText === ${JSON.stringify(id)}`,
    );
    await tab.evaluate(`document.querySelectorAll('button')[${index}].click()`);
    const events = () => sent.slice(first).filter((m) => m.action);
    for (let i = 0; i < 100 && !events().length; i++) await Bun.sleep(20);
    assert.equal(events().length, 1, id);
    return events()[0].action.context;
  };
  const inputForm = (name, value, field, selector, displayed = value) => {
    create({
      dataModel: { value },
      components: [
        { id: 'root', component: 'Column', children: ['field', 'save'] },
        { id: 'field', ...field, value: { '@path': '/value' } },
        {
          id: 'save',
          component: 'Button',
          child: 'label',
          action: {
            event: { name, context: { input: { '@path': '/value' } } },
          },
        },
        { id: 'label', component: 'Text', text: name },
      ],
    });
    return waitFor(
      `${selector}?.value === ${JSON.stringify(displayed)} && document.querySelector('button')?.innerText === ${JSON.stringify(name)}`,
    );
  };
  const numberInput = "document.querySelector('input[type=number]')";
  for (const [i, value] of ['+12', ' 12 '].entries()) {
    const name = 'quantity' + i;
    await inputForm(
      name,
      value,
      { component: 'TextField', variant: 'number', label: 'Qty' },
      numberInput,
      '',
    );
    const first = sent.length;
    await tab.evaluate("document.querySelector('button').click()");
    await enter(0, '12');
    await waitFor(`${numberInput}.value === "12"`);
    assert.deepEqual(await clickSave(name + ' corrected'), { input: '12' });
    assert.equal(sent.slice(first).filter((m) => m.action).length, 1);
  }
  // A partially typed native date and an empty date both serialize as ''.
  // Drive the segmented control with real keys so Chromium sets badInput.
  const dateInput = "document.querySelector('input[type=date]')";
  const dateForm = (name, enableTime, day) =>
    inputForm(
      name,
      day,
      { component: 'DateTimeInput', enableDate: true, enableTime },
      dateInput,
    );
  const press = async (key, windowsVirtualKeyCode) => {
    const digit = key.length === 1;
    for (const type of ['keyDown', 'keyUp']) {
      await tab.command('Input.dispatchKeyEvent', {
        type,
        key,
        windowsVirtualKeyCode,
        code: digit ? 'Digit' + key : key,
        ...(digit && type === 'keyDown' ? { text: key } : {}),
      });
    }
  };
  const beforeDates = sent.length;
  for (const enableTime of [false, true]) {
    const name = enableTime ? 'combined' : 'dateOnly';
    await dateForm(name, enableTime, '');
    assert.deepEqual(await clickSave(name + ' empty'), { input: '' });
    await tab.evaluate(`${dateInput}.focus()`);
    await press('1', 49);
    await press('2', 50);
    await tab.evaluate("document.querySelector('button').focus()");
    assert.equal(await tab.evaluate(`${dateInput}.validity.badInput`), true);
    await tab.evaluate("document.querySelector('button').click()");
  }
  await dateForm('clearDate', false, '2026-12-21');
  await tab.evaluate(`${dateInput}.focus()`);
  for (let i = 0; i < 3; i++) {
    if (i) await press('ArrowRight', 39);
    await press('Delete', 46);
  }
  await tab.evaluate("document.querySelector('button').focus()");
  assert.deepEqual(await clickSave('cleared'), { input: '' });
  // The clear action is a socket barrier for both blocked clicks.
  assert.deepEqual(
    sent
      .slice(beforeDates)
      .filter((m) => m.action)
      .map((m) => m.action.name),
    ['dateOnly', 'combined', 'clearDate'],
  );

  const valueAt = (index) =>
    `document.querySelectorAll("input")[${index}]?.value`;
  for (const { name, server, display, context } of ownership.cases) {
    const { edit, click } = ownership;
    create(ownership.surface);
    // The previous surface can already display "original". Wait until
    // the new button replaces the previous case's completion label too.
    await waitFor(
      valueAt(edit.index) +
        ` === "original" && document.querySelector("button")?.innerText === "Save"`,
    );
    await enter(edit.index, edit.value);
    await waitFor(valueAt(edit.index) + ' === ' + JSON.stringify(edit.value));
    send({ version: '1.0', updateDataModel: { surfaceId: 'main', ...server } });
    assert.deepEqual(await clickSave(name, click.index), context);
    assert.equal(await tab.evaluate(valueAt(edit.index)), display);
  }

  const views = await fixture('draft-views');
  const delivery = await fixture('draft-delivery');
  const profile = (await fixture('data-model')).find(
    (c) => c.name === 'confirm profile',
  );
  for (const c of delivery.transitions.filter((c) => c.saveProfile)) {
    remove();
    const rec = new Reconciler([], '1.0');
    const show = (root, data) =>
      rec.render({ ...declaration, root, data }).forEach(send);
    show(profile.root, c.before);
    await waitFor(
      valueAt(0) + ' === ' + JSON.stringify(c.before.profile?.name ?? ''),
    );
    await enter(0, 'Edited');
    const loading = {
      key: 'root',
      component: 'Text',
      props: { text: 'Loading' },
    };
    if (c.unsafeVia)
      assert.throws(
        () => rec.render({ ...declaration, root: loading, data: c.unsafeVia }),
        (error) =>
          error instanceof DeclarationError && error.message === c.error,
      );
    show(loading, c.via);
    await waitFor("document.body.innerText.includes('Loading')");
    show(views[profile.afterRoot], c.retry);
    await waitFor("document.querySelector('button')?.innerText === 'Save'");
    const first = sent.length;
    await tab.evaluate("document.querySelector('button').click()");
    const saved = () =>
      sent.slice(first).find((m) => m.action?.name === 'save');
    for (let i = 0; i < 100 && !saved(); i++) await Bun.sleep(20);
    assert.deepEqual(saved()?.action.context.input.contact, [
      { ...c.retry.profile, name: 'Edited' },
    ]);
  }

  function orderForm(controls, children, dataModel, path) {
    create({
      dataModel,
      components: [
        ...controls,
        { id: 'root', component: 'Column', children: [...children, 'save'] },
        {
          id: 'save',
          component: 'Button',
          child: 'label',
          action: {
            event: { name: 'save', context: { input: { '@path': path } } },
          },
        },
        { id: 'label', component: 'Text', text: 'Save all' },
      ],
    });
  }

  // The selection lives outside the row. A transient duplicate still
  // invalidates its owner, even though no patch writes the selection.
  const selection = delivery.transitions.find(
    (c) => c.source === 'sparseMapSelection' && c.loading === 0,
  );
  {
    const rec = new Reconciler([], '1.0');
    const root = delivery.views[selection.source].root;
    const show = (data) => rec.render({ ...declaration, root, data });
    const initial = show(selection.before).find((m) => m.updateComponents);
    const controls = initial.updateComponents.components;
    const children = controls.find((n) => n.id === 'root').children;
    orderForm(
      controls.filter((n) => n.id !== 'root'),
      children,
      selection.before,
      '/form/selection',
    );
    await waitFor(valueAt(1) + " === 'initial'");
    await enter(1, 'DRAFT');
    await waitFor(valueAt(2) + " === 'DRAFT'");
    const updates = show(selection.retry);
    assert.equal(updates.length, selection.patches.length);
    for (const [step, message] of updates.entries()) {
      send(message);
      assert.equal((await clickSave('Selection ' + step)).input, 'DRAFT');
    }
  }

  // Read the live projection after *each* SDK update. A transient
  // duplicate would otherwise be invisible in the final server model.
  for (const [index, c] of delivery.rows
    .filter((c) => c.saveEachStep)
    .entries()) {
    const rec = new Reconciler([], '1.0');
    const renderRows = (rows) =>
      rec.render({ ...declaration, root: views.rowNames, data: { rows } });
    const initial = structuredClone(renderRows(c.before));
    const controls = initial.find((m) => m.updateComponents).updateComponents
      .components;
    const list = controls.find((n) => n.id === 'root');
    list.id = 'editors';
    orderForm(controls, ['editors'], { rows: c.before }, '/rows');
    await waitFor(
      `document.querySelector('button')?.innerText === 'Save all' && document.querySelectorAll('input').length === ${c.before.length}`,
    );
    await enter(0, 'Tea');
    const expected = structuredClone(c.before);
    expected[0].name = 'Tea';
    const updates = renderRows(c.after);
    assert.deepEqual(
      updates.map(({ updateDataModel: m }) => [m.path, m.value]),
      c.patches,
    );
    for (const [step, message] of updates.entries()) {
      const { path, value } = message.updateDataModel;
      const [, , row, field] = path.split('/');
      if (value === null) delete expected[row][field];
      else expected[row][field] = value;
      send(message);
      assert.deepEqual(
        (await clickSave(`Order ${index} step ${step}`)).input,
        expected,
      );
      assert.equal(await tab.evaluate(valueAt(0)), 'Tea');
    }
  }

  for (const [sample, dataModel, check] of [
    [
      list,
      { items: [{ name: '**plain**' }] },
      "document.querySelector('ol li h2')?.textContent==='**plain**'",
    ],
    [field, { name: 'BAD' }, "document.querySelector('input')?.value==='BAD'"],
  ]) {
    remove();
    send({
      version: '1.0',
      createSurface: {
        ...initialMessages[0].createSurface,
        components: sample.expected,
        dataModel,
      },
    });
    await waitFor(check);
  }
  await tab.command('Emulation.setDeviceMetricsOverride', {
    width: 360,
    height: 640,
    deviceScaleFactor: 1,
    mobile: true,
  });
  const row = (children) => ({
    component: 'Row',
    id: 'root',
    children,
    '@accessibility': { label: 'Readings' },
  });
  const readings = (components) =>
    send({
      version: '1.0',
      updateComponents: { surfaceId: 'sibling', components },
    });
  readings([
    row(['star', 'tea', 'water', 'star']),
    { component: 'Text', id: 'star', text: '★' },
    { component: 'Text', id: 'tea', text: 'Tea 75 °C', weight: 1 },
    { component: 'Text', id: 'water', text: 'Water 20 °C', weight: 1 },
  ]);
  const group = `document.querySelector('[role="group"][aria-label="Readings"]')`;
  await waitFor(group + '?.textContent === "★Tea 75 °CWater 20 °C★"');
  const widths = await tab.evaluate(
    `Array.from(${group}.querySelectorAll("span"), c => c.getBoundingClientRect().width)`,
  );
  assert.equal(widths.length, 4);
  assert.ok(widths[1] > 0 && Math.abs(widths[1] - widths[2]) < 1);
  if (process.env.OMOCHI_NARROW_SCREENSHOT)
    await writeFile(
      process.env.OMOCHI_NARROW_SCREENSHOT,
      Buffer.from((await tab.command('Page.captureScreenshot')).data, 'base64'),
    );
  readings([row(['star', 'water'])]);
  await waitFor(group + '?.textContent === "★Water 20 °C"');
  assert.equal(
    sent.some((m) => m.error),
    false,
  );
  console.log(
    'Chromium rendered two 1.0 surfaces, sent a 1.0 action and restored inline templates.',
  );
} finally {
  await browser?.close();
  server.stop(true);
  await rm(directory, { recursive: true, force: true });
}
