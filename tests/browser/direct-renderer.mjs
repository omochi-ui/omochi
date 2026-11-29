import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { stripVTControlCharacters } from 'node:util';
import { chromium } from './cdp.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const temp = await mkdtemp('/tmp/omochi-direct-renderer-');
const output =
  process.env.SCREENSHOT_DIR ?? '/tmp/omochi-direct-renderer-screenshots';
await mkdir(output, { recursive: true });
const processes = [];
let browser;
function start(args, env = {}) {
  const child = spawn(args[0], args.slice(1), {
    cwd: root,
    env: { ...process.env, ...env },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const record = { child, log: '' };
  for (const stream of [child.stdout, child.stderr])
    stream.on('data', (data) => {
      record.log += data.toString();
    });
  child.on('error', (error) => {
    record.log += String(error);
  });
  processes.push(record);
  return record;
}
async function stop(record) {
  if (record.child.exitCode !== null || record.child.signalCode !== null)
    return;
  const exit = once(record.child, 'exit');
  record.child.kill('SIGTERM');
  const timer = setTimeout(() => record.child.kill('SIGKILL'), 3000);
  try {
    await exit;
  } finally {
    clearTimeout(timer);
  }
}
async function wait(check, message) {
  const deadline = Date.now() + 15000;
  while (!(await check())) {
    if (Date.now() > deadline)
      throw new Error(
        (typeof message === 'function' ? message() : message) +
          (browser ? '\n' + (await text()) : '') +
          '\n' +
          processes.map((p) => p.log).join('\n'),
      );
    await new Promise((resolve) => setTimeout(resolve, 30));
  }
}
const text = () => browser.evaluate('document.body?.innerText ?? ""');
async function contains(value) {
  await wait(async () => (await text()).includes(value), `Missing ${value}`);
}
async function click(label) {
  await browser.evaluate(
    `[...document.querySelectorAll('button')].find(b => b.textContent.trim() === ${JSON.stringify(label)}).click()`,
  );
}
try {
  let server = start(['bun', 'examples/direct-renderer/server.ts'], {
    PORT: '0',
  });
  await wait(
    () => /Direct SDK: (ws:\/\/\S+)/.test(server.log),
    () => server.log,
  );
  const sdk = server.log.match(/Direct SDK: (ws:\/\/\S+)/)[1];
  const viteBin = 'examples/direct-renderer/node_modules/.bin/vite';
  const dist = path.join(temp, 'dist');
  const build = start([
    viteBin,
    'build',
    'examples/direct-renderer',
    '--outDir',
    dist,
  ]);
  const [buildCode] = await once(build.child, 'exit');
  assert.equal(buildCode, 0, build.log);
  const vite = start(
    [
      viteBin,
      'preview',
      'examples/direct-renderer',
      '--outDir',
      dist,
      '--host',
      '127.0.0.1',
      '--port',
      '0',
    ],
    { SDK_URL: new URL(sdk).origin },
  );
  const viteUrl = () =>
    stripVTControlCharacters(vite.log).match(
      /(http:\/\/127\.0\.0\.1:\d+)\//,
    )?.[1];
  await wait(viteUrl, () => vite.log);
  const url = viteUrl();
  browser = await chromium(path.join(temp, 'profile'));
  const exceptions = [];
  const unsubscribe = browser.onEvent((event) => {
    if (event.method === 'Runtime.exceptionThrown') console.error(event.params);
    if (event.method === 'Runtime.exceptionThrown')
      exceptions.push(event.params);
  });
  await browser.command('Runtime.enable');
  await browser.command('Emulation.setDeviceMetricsOverride', {
    width: 1024,
    height: 900,
    deviceScaleFactor: 1,
    mobile: false,
  });
  for (const mode of ['memory', 'websocket']) {
    await browser.command('Page.navigate', { url: `${url}/?mode=${mode}` });
    await contains('Count: 0');
    await click('Increment');
    await contains('Count: 1');
    await browser.command('Page.navigate', {
      url: `${url}/?mode=memory&history=1`,
    });
    await contains('Count: 0');
    await browser.evaluate('history.back()');
    await contains('Count: 1');
    await browser.evaluate(
      "document.querySelector('input[type=range]').focus()",
    );
    for (const key of ['Home', ...Array(75).fill('ArrowRight')]) {
      const code = key === 'Home' ? 36 : 39;
      await browser.command('Input.dispatchKeyEvent', {
        type: 'keyDown',
        key,
        code: key,
        windowsVirtualKeyCode: code,
      });
      await browser.command('Input.dispatchKeyEvent', {
        type: 'keyUp',
        key,
        code: key,
        windowsVirtualKeyCode: code,
      });
    }
    await click('Apply temperature');
    await contains('Temperature: 75');
    assert.equal(
      await browser.evaluate(
        'document.querySelectorAll(".omochi-surface").length',
      ),
      2,
    );
    await click('Toggle details');
    await wait(
      async () => !(await text()).includes('This UI uses A2UI without a Hub.'),
      'detail was not removed',
    );
    assert.equal(
      await browser.evaluate(
        'document.querySelectorAll(".omochi-surface").length',
      ),
      1,
    );
    await click('Toggle details');
    await contains('This UI uses A2UI without a Hub.');
    const shot = await browser.command('Page.captureScreenshot', {
      format: 'png',
    });
    await writeFile(
      path.join(output, `${mode}.png`),
      Buffer.from(shot.data, 'base64'),
    );
    await browser.command('Emulation.setDeviceMetricsOverride', {
      width: 320,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    });
    assert.equal(
      await browser.evaluate(
        'document.documentElement.scrollWidth <= document.documentElement.clientWidth',
      ),
      true,
      'narrow layout overflows',
    );
    await browser.command('Emulation.setDeviceMetricsOverride', {
      width: 1024,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    });
    if (mode === 'websocket') {
      await stop(server);
      await wait(
        async () =>
          await browser.evaluate(
            'document.querySelectorAll(".omochi-surface").length === 0',
          ),
        'disconnected surface remains interactive',
      );
      server = start(['bun', 'examples/direct-renderer/server.ts'], {
        PORT: new URL(sdk).port,
      });
      await contains('Count: 0');
      await click('Increment');
      await contains('Count: 1');
    }
  }
  unsubscribe();
  assert.deepEqual(exceptions, []);
  console.log(
    `Direct renderer input, updates, removal, replay and reconnect pass. Screenshots: ${output}`,
  );
} finally {
  await browser?.close();
  for (const record of processes.reverse()) await stop(record);
  await rm(temp, { recursive: true, force: true, maxRetries: 5 });
}
