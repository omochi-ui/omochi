import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import path from 'node:path';

for (const [name, entrypoint] of [
  ['SDK', 'packages/sdk/typescript/src/index.ts'],
  ['renderer', 'packages/renderer/src/index.ts'],
] as const) {
  test(`${name} public graph bundles for browsers without native or application imports`, async () => {
    const result = await Bun.build({
      entrypoints: [path.resolve(import.meta.dirname, '..', entrypoint)],
      target: 'browser',
      plugins: [
        {
          name: 'ui-boundary',
          setup(builder) {
            builder.onResolve(
              {
                filter: /^(node:|@omochi-ui\/(hub|cli|utils|local))|\/hub-ui\//,
              },
              (args) => {
                throw new Error(
                  `${name} imports forbidden dependency ${args.path}`,
                );
              },
            );
            if (name === 'renderer')
              builder.onResolve({ filter: /^@omochi-ui\/sdk/ }, (args) => {
                throw new Error(`Renderer imports SDK ${args.path}`);
              });
          },
        },
      ],
    });
    expect(result.success, String(result.logs)).toBe(true);
  });
}
