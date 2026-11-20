#!/usr/bin/env bun
const command = process.argv[2];
switch (command) {
  case 'serve':
    await (await import('./app.ts')).main();
    break;
  case 'hook':
    await (await import('./hook.ts')).main(process.argv[3]);
    break;
  case 'demo':
    await import('./demo.ts');
    break;
  default:
    console.error('Usage: omochi-agent-approval serve|hook <agent>|demo');
    process.exitCode = 1;
}
export {};
