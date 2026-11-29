import assert from 'node:assert/strict';
import { cp, mkdir, mkdtemp, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { distributionManifest, loadRelease, root } from './release.ts';

async function run(args: string[], cwd: string) {
  const child = Bun.spawn(args, { cwd, stdout: 'pipe', stderr: 'pipe' });
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ]);
  assert.equal(code, 0, `${args.join(' ')}\n${stderr}\n${stdout}`);
  return stdout;
}
const temporary = await mkdtemp(
  path.join(tmpdir(), 'omochi-exporter-package-'),
);
const children: ReturnType<typeof Bun.spawn>[] = [];
let socket: WebSocket | undefined;
try {
  const release = await loadRelease();
  const versions = new Map(
    release.packages.map((p) => [p.manifest.name, p.manifest.version]),
  );
  const dependencies: Record<string, string> = {};
  async function pack(directory: string, name: string) {
    const files = JSON.parse(
      await run(
        [
          'npm',
          'pack',
          '--ignore-scripts',
          '--json',
          '--pack-destination',
          temporary,
        ],
        directory,
      ),
    ) as { filename: string }[];
    dependencies[name] = `file:${path.join(temporary, files[0]!.filename)}`;
  }
  for (const name of ['@omochi-ui/core', '@omochi-ui/sdk']) {
    const source = release.packages.find((p) => p.manifest.name === name)!;
    const stage = path.join(temporary, name.split('/')[1]!);
    await mkdir(stage);
    for (const file of source.manifest.files ?? [])
      await cp(
        path.join(root, source.directory, file),
        path.join(stage, file),
        { recursive: true },
      );
    await writeFile(
      path.join(stage, 'package.json'),
      JSON.stringify(distributionManifest(source.manifest, versions)),
    );
    await cp(path.join(root, 'LICENSE'), path.join(stage, 'LICENSE'));
    await pack(stage, name);
  }
  const target = (await run(['rustc', '-vV'], root)).match(
    /^host: (.+)$/m,
  )![1]!;
  const native = path.join(root, 'artifacts/local-dev', target);
  const nativeManifest = await Bun.file(
    path.join(native, 'package.json'),
  ).json();
  await pack(native, nativeManifest.name);
  await pack(
    path.join(root, 'exporters/agent-approval'),
    '@omochi-ui/exporter-agent-approval',
  );
  const consumer = path.join(temporary, 'consumer');
  await mkdir(consumer);
  await writeFile(
    path.join(consumer, 'package.json'),
    JSON.stringify({ private: true, type: 'module', dependencies }),
  );
  await run(
    ['npm', 'install', '--ignore-scripts', '--no-audit', '--no-fund'],
    consumer,
  );
  const installed = path.join(
    consumer,
    'node_modules/@omochi-ui/exporter-agent-approval',
  );
  assert.equal((await readdir(installed)).includes('test'), false);
  const runtime = path.join(temporary, 'runtime');
  await mkdir(runtime, { mode: 0o700 });
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    XDG_RUNTIME_DIR: runtime,
    XDG_CONFIG_HOME: path.join(temporary, 'config'),
  };
  delete env.OMOCHI_LOCAL_NODE;
  delete env.OMOCHI_CONFIG_DIR;
  delete env.OMOCHI_SERVICE;
  delete env.OMOCHI_APPROVAL_SOCKET;
  const bin = path.join(consumer, 'node_modules/.bin/omochi-agent-approval');
  const service = Bun.spawn([bin, 'serve'], {
    cwd: consumer,
    env,
    stdout: 'pipe',
    stderr: 'pipe',
  });
  children.push(service);
  let serviceLog = '';
  void (async () => {
    for await (const chunk of service.stderr)
      serviceLog += Buffer.from(chunk).toString();
  })();
  async function until(
    check: () => boolean | Promise<boolean>,
    detail: () => string,
  ) {
    const deadline = Date.now() + 15000;
    while (!(await check())) {
      if (Date.now() > deadline) throw new Error(detail());
      await Bun.sleep(25);
    }
  }
  await until(
    () => serviceLog.includes('listening on'),
    () => serviceLog,
  );
  const hub = Bun.spawn(
    [path.join(root, 'crates/target/debug/omochi-ui'), 'hub', '--port', '0'],
    { cwd: consumer, env, stdout: 'pipe', stderr: 'pipe' },
  );
  children.push(hub);
  let hubLog = '';
  void (async () => {
    for await (const chunk of hub.stderr)
      hubLog += Buffer.from(chunk).toString();
  })();
  await until(
    () => /http:\/\/127\.0\.0\.1:\d+/.test(hubLog),
    () => hubLog,
  );
  const url = hubLog.match(/http:\/\/127\.0\.0\.1:\d+/)![0];
  socket = new WebSocket(`${url.replace('http:', 'ws:')}/ws`);
  let surfaceId = '';
  const requests = new Map<string, string>();
  socket.onmessage = (event) => {
    const message = JSON.parse(String(event.data));
    if (message.createSurface) surfaceId = message.createSurface.surfaceId;
    for (const component of message.updateComponents?.components ?? []) {
      const input = component.action?.event?.context?.input;
      if (input?.outcome === 'approve') requests.set(input.id, component.id);
    }
  };
  await until(
    () => !!surfaceId,
    () => hubLog + serviceLog,
  );
  const demo = Bun.spawn([bin, 'demo'], {
    cwd: consumer,
    env,
    stdout: 'pipe',
    stderr: 'pipe',
  });
  children.push(demo);
  await until(
    () => requests.size === 4,
    () => 'Packaged demo did not publish four requests',
  );
  for (const [id, component] of requests)
    socket.send(
      JSON.stringify({
        version: 'v0.9',
        action: {
          name: 'decide',
          surfaceId,
          sourceComponentId: component,
          timestamp: new Date().toISOString(),
          context: { input: { id, outcome: 'approve', note: '' } },
        },
      }),
    );
  assert.equal(await demo.exited, 0);
  const output = await new Response(demo.stdout).text();
  assert.equal(output.match(/"outcome":"approve"/g)?.length, 4);
  const hook = Bun.spawn([bin, 'hook', 'codex'], {
    cwd: consumer,
    env: {
      ...env,
      OMOCHI_APPROVAL_SOCKET: path.join(temporary, 'absent.sock'),
    },
    stdin: 'pipe',
    stdout: 'pipe',
    stderr: 'pipe',
  });
  children.push(hook);
  hook.stdin.write(
    JSON.stringify({
      hook_event_name: 'PreToolUse',
      tool_name: 'Bash',
      tool_input: { command: 'true' },
      cwd: consumer,
    }),
  );
  hook.stdin.end();
  assert.equal(await hook.exited, 0);
  assert.equal(await new Response(hook.stdout).text(), '');
  await run(
    [
      process.execPath,
      '-e',
      "const { default: plugin } = await import('@omochi-ui/exporter-agent-approval/opencode'); const hooks = await plugin({directory: process.cwd()}); if (typeof hooks['tool.execute.before'] !== 'function') throw new Error('missing hook');",
    ],
    consumer,
  );
  console.log(
    'Installed Exporter CLI, hook, OpenCode export and Hub decisions pass outside the checkout.',
  );
} finally {
  socket?.close();
  for (const child of children.reverse()) {
    if (child.exitCode === null) child.kill('SIGTERM');
    const timeout = setTimeout(() => child.kill('SIGKILL'), 3000);
    await child.exited;
    clearTimeout(timeout);
  }
  await rm(temporary, { recursive: true, force: true });
}
