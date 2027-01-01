import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import {
  copyFile,
  mkdtemp,
  readFile,
  rm,
  symlink,
  writeFile,
} from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';

const scopedCatalog = 'catalog-scoped-values';
const wireFixtures = [
  'catalog-binding-roles',
  'catalog-call-constraints',
  scopedCatalog,
];

for (const fixture of [
  'catalog-nested-key',
  'catalog-component-names',
  'catalog-annotation-data',
  'catalog-reference-documents',
  'catalog-arrays',
  'catalog-enums',
  'catalog-property-names',
  'catalog-python-keys',
  'catalog-allof',
  'catalog-required',
  'catalog-required-only',
  'catalog-intersections',
  'catalog-component-allof',
  'catalog-overlapping-properties',
  'catalog-ref-siblings',
  'catalog-adjacent-constraints',
  'catalog-symbolic-siblings',
  ...wireFixtures,
]) {
  test(
    `native ${fixture} bindings preserve JSON types`,
    {
      skip: !process.env.OMOCHI_NATIVE_TEST,
    },
    async (t) => {
      const root = await mkdtemp(join(tmpdir(), 'omochi-catalog-'));
      t.after(() => rm(root, { recursive: true, force: true }));
      const workspace = resolve(import.meta.dir, '../..');
      const pythonBindings =
        fixture !== 'catalog-arrays' &&
        fixture !== 'catalog-required' &&
        fixture !== 'catalog-intersections';
      const profile = process.env.OMOCHI_NATIVE_PROFILE ?? 'debug';
      if (profile !== 'debug' && profile !== 'release')
        throw new Error('invalid native profile');
      const generate = Bun.spawn(
        [
          join(workspace, 'crates/target', profile, 'omochi-ui'),
          'generate',
          'catalog',
          '--catalog',
          fixture === scopedCatalog
            ? join(workspace, `spec/fixtures/${fixture}/catalog.json`)
            : fixture !== 'catalog-arrays'
              ? join(workspace, `spec/fixtures/${fixture}.json`)
              : join(import.meta.dir, 'fixtures/catalog-arrays.json'),
          '--typescript',
          join(root, 'catalog.ts'),
          ...(pythonBindings ? ['--python', join(root, 'catalog.py')] : []),
        ],
        { stdout: 'pipe', stderr: 'pipe' },
      );
      const generationError = await new Response(generate.stderr).text();
      expect(await generate.exited, generationError).toBe(0);

      await copyFile(
        join(import.meta.dir, `fixtures/${fixture}.ts`),
        join(root, 'usage.ts'),
      );
      await symlink(
        join(workspace, 'node_modules'),
        join(root, 'node_modules'),
      );
      await writeFile(
        join(root, 'tsconfig.json'),
        JSON.stringify({
          compilerOptions: {
            target: 'ES2023',
            module: 'Preserve',
            moduleResolution: 'Bundler',
            strict: true,
            noEmit: true,
            skipLibCheck: true,
            types: [],
          },
          files: ['catalog.ts', 'usage.ts'],
        }),
      );
      const compile = Bun.spawn(
        [
          process.execPath,
          join(workspace, 'node_modules/typescript/bin/tsc'),
          '--project',
          join(root, 'tsconfig.json'),
          '--pretty',
          'false',
        ],
        { stdout: 'pipe', stderr: 'pipe' },
      );
      const [stdout, stderr, status] = await Promise.all([
        new Response(compile.stdout).text(),
        new Response(compile.stderr).text(),
        compile.exited,
      ]);
      expect(status, stdout + stderr).toBe(0);
      if (pythonBindings) {
        await copyFile(
          join(import.meta.dir, `fixtures/${fixture}.py`),
          join(root, 'usage.py'),
        );
        const python = Bun.spawn(['python3', '-B', join(root, 'usage.py')], {
          env: {
            ...process.env,
            PYTHONPATH: join(workspace, 'packages/sdk/python/src'),
          },
          stdout: 'pipe',
          stderr: 'pipe',
        });
        const [pythonOut, pythonError, pythonStatus] = await Promise.all([
          new Response(python.stdout).text(),
          new Response(python.stderr).text(),
          python.exited,
        ]);
        expect(pythonStatus, pythonOut + pythonError).toBe(0);
        if (
          wireFixtures.includes(fixture) ||
          fixture === 'catalog-nested-key' ||
          fixture === 'catalog-required-only' ||
          fixture === 'catalog-component-allof' ||
          fixture === 'catalog-overlapping-properties' ||
          fixture === 'catalog-ref-siblings' ||
          fixture === 'catalog-adjacent-constraints'
        ) {
          const typescript = Bun.spawn(
            [process.execPath, join(root, 'usage.ts')],
            {
              stdout: 'pipe',
              stderr: 'pipe',
            },
          );
          const [tsOut, tsError, tsStatus] = await Promise.all([
            new Response(typescript.stdout).text(),
            new Response(typescript.stderr).text(),
            typescript.exited,
          ]);
          expect(tsStatus, tsError).toBe(0);
          if (wireFixtures.includes(fixture)) {
            const expected = JSON.parse(
              await readFile(
                join(workspace, `spec/fixtures/${fixture}.expected.json`),
                'utf8',
              ),
            );
            expect(
              JSON.parse(tsOut).components.slice(0, expected.length),
            ).toEqual(expected);
            expect(
              JSON.parse(pythonOut).components.slice(0, expected.length),
            ).toEqual(expected);
            return;
          }
          const expected =
            fixture === 'catalog-nested-key'
              ? [
                  {
                    component: 'Shortcut',
                    key: 'shortcut',
                    props: { details: { key: 'Enter' } },
                  },
                ]
              : fixture === 'catalog-required-only'
                ? [
                    { label: 'label', metadata: { enabled: true } },
                    {
                      label: 'label',
                      parentData: null,
                      nestedData: [1, 'two'],
                    },
                    { payload: false },
                  ]
                : fixture === 'catalog-adjacent-constraints'
                  ? [
                      {
                        choice: 'allowed',
                        details: { label: 'label', count: 2 },
                        typed: 'allowed',
                        both: 'label',
                        items: ['allowed'],
                        objects: [{ label: 'label', count: 2 }],
                        array: ['allowed'],
                      },
                    ]
                  : fixture === 'catalog-ref-siblings'
                    ? [
                        {
                          choice: 'b',
                          reverse: 'b',
                          annotated: 'label',
                          details: { label: 'label', count: 2, enabled: true },
                          requiredOnly: { label: 'label', count: 2 },
                          array: ['b'],
                          arrayType: ['label'],
                          objectType: { label: 'label' },
                          typed: 'b',
                          union: 'label',
                          combined: 'b',
                          requiredInAllOf: { label: 'label', count: 2 },
                        },
                      ]
                    : fixture === 'catalog-overlapping-properties'
                      ? Array.from({ length: 4 }, () => ({
                          value: 'b',
                          details: { label: 'label', enabled: true, count: 2 },
                        }))
                      : [
                          { label: 'label', count: 2 },
                          { label: 'label', count: 2, isValid: true },
                          { label: 'label' },
                          {
                            label: 'label',
                            count: 2,
                            isValid: true,
                            note: 'note',
                            accessibility: { label: 'accessible' },
                            '@checks': [],
                            validationErrors: ['error'],
                          },
                        ];
          expect(JSON.parse(tsOut)).toEqual(expected);
          expect(JSON.parse(pythonOut)).toEqual(expected);
        }
        if (fixture === 'catalog-component-names') {
          const typescript = Bun.spawn(
            [process.execPath, join(root, 'usage.ts')],
            {
              stdout: 'pipe',
              stderr: 'pipe',
            },
          );
          const [tsOut, tsError, tsStatus] = await Promise.all([
            new Response(typescript.stdout).text(),
            new Response(typescript.stderr).text(),
            typescript.exited,
          ]);
          expect(tsStatus, tsError).toBe(0);
          const expected = {
            Card2: { label: 'card' },
            Self: { label: 'self' },
            _Badge: { label: 'badge' },
            class: { label: 'keyword' },
          };
          expect(JSON.parse(tsOut)).toEqual(expected);
          expect(JSON.parse(pythonOut)).toEqual(expected);
        }
        if (
          fixture === 'catalog-property-names' ||
          fixture === 'catalog-python-keys'
        ) {
          const typescript = Bun.spawn(
            [process.execPath, join(root, 'usage.ts')],
            {
              stdout: 'pipe',
              stderr: 'pipe',
            },
          );
          const [tsOut, tsError, tsStatus] = await Promise.all([
            new Response(typescript.stdout).text(),
            new Response(typescript.stderr).text(),
            typescript.exited,
          ]);
          expect(tsStatus, tsError).toBe(0);
          const expected =
            fixture === 'catalog-python-keys'
              ? {
                  class: 'button',
                  async: true,
                  'data-label': 'label',
                  '1st': 1,
                  '': 'empty',
                  __private: 'private',
                  K: 'kelvin',
                  'quote"line\n': 'escaped',
                }
              : {
                  sourceURL: 'source',
                  data_key: 'data',
                  type: 'type',
                  match: 'match',
                  self: 'self',
                  crate: 'crate',
                  super: 'super',
                  gen: 'gen',
                };
          const expectedProps = [
            expected,
            fixture === 'catalog-python-keys'
              ? { ...expected, None: 'none', 'optional key': 'optional' }
              : { ...expected, optionalURL: 'optional' },
          ];
          expect(JSON.parse(tsOut)).toEqual(expectedProps);
          expect(JSON.parse(pythonOut)).toEqual(expectedProps);
        }
      }
    },
  );
}

test(
  'native TypeScript rejects builder-reserved key before modifying outputs',
  {
    skip: !process.env.OMOCHI_NATIVE_TEST,
  },
  async (t) => {
    const root = await mkdtemp(join(tmpdir(), 'omochi-catalog-reserved-key-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    const workspace = resolve(import.meta.dir, '../..');
    const profile = process.env.OMOCHI_NATIVE_PROFILE ?? 'debug';
    if (profile !== 'debug' && profile !== 'release')
      throw new Error('invalid native profile');
    const outputs = ['ts', 'py', 'rs'].map((extension) =>
      join(root, `catalog.${extension}`),
    );
    for (const output of outputs) await writeFile(output, 'existing');
    const generate = Bun.spawn(
      [
        join(workspace, 'crates/target', profile, 'omochi-ui'),
        'generate',
        'catalog',
        '--catalog',
        join(workspace, 'spec/fixtures/catalog-builder-key.json'),
        '--typescript',
        outputs[0]!,
        '--python',
        outputs[1]!,
        '--rust',
        outputs[2]!,
      ],
      { stdout: 'pipe', stderr: 'pipe' },
    );
    const error = await new Response(generate.stderr).text();
    expect(await generate.exited).not.toBe(0);
    expect(error).toContain('component "Shortcut", property "key"');
    expect(error).toContain("reserved for the TypeScript builder's node key");
    for (const output of outputs)
      expect(await readFile(output, 'utf8')).toBe('existing');
  },
);

test(
  'native TypeScript imports compile with noUnusedLocals',
  {
    skip: !process.env.OMOCHI_NATIVE_TEST,
  },
  async (t) => {
    const root = await mkdtemp(join(tmpdir(), 'omochi-catalog-imports-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    const workspace = resolve(import.meta.dir, '../..');
    const profile = process.env.OMOCHI_NATIVE_PROFILE ?? 'debug';
    if (profile !== 'debug' && profile !== 'release')
      throw new Error('invalid native profile');
    const reference = (name: string) => ({
      $ref: `https://a2ui.org/specification/v1_0/common_types.json#/$defs/${name}`,
    });
    const symbols = [
      ['AccessibilityAttributes', 'Accessibility'],
      ['DataBinding', 'DataBinding'],
      ['DynamicBoolean', 'DynamicBoolean'],
      ['DynamicNumber', 'DynamicNumber'],
      ['DynamicString', 'DynamicString'],
      ['DynamicStringList', 'DynamicStringList'],
      ['DynamicValue', 'DynamicValue'],
      ['FunctionCall', 'FunctionCall'],
      ['CheckRule', 'V1CheckRule'],
      ['Action', 'WireAction'],
    ] as const;
    const literalNames = symbols.map(([, symbol]) => symbol);
    const cases = [
      ...symbols.map(([name, symbol]) => ({
        name,
        schema: reference(name),
        imports: [symbol],
      })),
      ...['ComponentId', 'ChildList'].map((name) => ({
        name,
        schema: reference(name),
        imports: [],
      })),
      { name: 'Unknown', schema: {}, imports: [] },
      {
        name: 'Literals',
        schema: {
          type: 'object',
          properties: {
            ...Object.fromEntries(
              literalNames.map((name) => [name, { enum: literalNames }]),
            ),
            escaped: {
              enum: [
                '\\"DynamicString',
                '"DynamicStringList"',
                '\\',
                'FunctionCall',
              ],
            },
          },
        },
        imports: [],
      },
      {
        name: 'Nested',
        schema: {
          type: 'object',
          properties: Object.fromEntries(
            symbols.map(([name]) => [
              name,
              {
                type: 'array',
                items: {
                  anyOf: [reference(name), { enum: [null] }],
                },
              },
            ]),
          ),
        },
        imports: literalNames,
      },
    ];
    const files = [];
    for (const { name, schema, imports } of cases) {
      const file = `${name}.ts`;
      files.push(file);
      await writeFile(
        join(root, 'input.json'),
        JSON.stringify({
          components: {
            DynamicStringListCheckRule: { properties: { DataBinding: schema } },
          },
        }),
      );
      const generate = Bun.spawn(
        [
          join(workspace, 'crates/target', profile, 'omochi-ui'),
          'generate',
          'catalog',
          '--catalog',
          join(root, 'input.json'),
          '--typescript',
          join(root, file),
        ],
        { stdout: 'pipe', stderr: 'pipe' },
      );
      const generationError = await new Response(generate.stderr).text();
      expect(await generate.exited, generationError).toBe(0);
      const output = await readFile(join(root, file), 'utf8');
      expect(
        output.split('\n').find((line) => line.startsWith('import type')),
        name,
      ).toBe(
        `import type { ${['CatalogDefinition', ...imports].join(', ')} } from '@omochi-ui/sdk'`,
      );
    }
    await symlink(join(workspace, 'node_modules'), join(root, 'node_modules'));
    await writeFile(
      join(root, 'tsconfig.json'),
      JSON.stringify({
        compilerOptions: {
          target: 'ES2023',
          module: 'Preserve',
          moduleResolution: 'Bundler',
          strict: true,
          noEmit: true,
          noUnusedLocals: true,
          skipLibCheck: true,
          types: [],
        },
        files,
      }),
    );
    const compile = Bun.spawn(
      [
        process.execPath,
        join(workspace, 'node_modules/typescript/bin/tsc'),
        '--project',
        join(root, 'tsconfig.json'),
        '--pretty',
        'false',
      ],
      { stdout: 'pipe', stderr: 'pipe' },
    );
    const [stdout, stderr, status] = await Promise.all([
      new Response(compile.stdout).text(),
      new Response(compile.stderr).text(),
      compile.exited,
    ]);
    expect(status, stdout + stderr).toBe(0);
  },
);

test(
  'native component unions fail with context and preserve all outputs',
  {
    skip: !process.env.OMOCHI_NATIVE_TEST,
  },
  async (t) => {
    const root = await mkdtemp(join(tmpdir(), 'omochi-catalog-unions-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    const workspace = resolve(import.meta.dir, '../..');
    const profile = process.env.OMOCHI_NATIVE_PROFILE ?? 'debug';
    if (profile !== 'debug' && profile !== 'release')
      throw new Error('invalid native profile');
    const outputs = ['ts', 'py', 'rs'].map((extension) =>
      join(root, `catalog.${extension}`),
    );
    for (const keyword of ['anyOf', 'oneOf']) {
      await writeFile(
        join(root, 'input.json'),
        JSON.stringify({
          $defs: {
            choice: {
              [keyword]: [
                {
                  type: 'object',
                  properties: { label: { type: 'string' } },
                  required: ['label'],
                },
                {
                  type: 'object',
                  properties: { count: { type: 'number' } },
                  required: ['count'],
                },
              ],
            },
          },
          components: { Choice: { allOf: [{ $ref: '#/$defs/choice' }] } },
        }),
      );
      await Promise.all(outputs.map((output) => writeFile(output, 'existing')));
      const generate = Bun.spawn(
        [
          join(workspace, 'crates/target', profile, 'omochi-ui'),
          'generate',
          'catalog',
          '--catalog',
          join(root, 'input.json'),
          '--typescript',
          outputs[0]!,
          '--python',
          outputs[1]!,
          '--rust',
          outputs[2]!,
        ],
        { stdout: 'pipe', stderr: 'pipe' },
      );
      const generationError = await new Response(generate.stderr).text();
      expect(await generate.exited).not.toBe(0);
      expect(generationError).toContain('component "Choice"');
      expect(generationError).toContain('allOf[0]');
      expect(generationError).toContain(
        `unsupported component-level ${keyword}`,
      );
      expect(
        await Promise.all(outputs.map((output) => readFile(output, 'utf8'))),
      ).toEqual(['existing', 'existing', 'existing']);
    }
  },
);

test(
  'native empty and conditional allOf bindings compile and annotations evaluate',
  {
    skip: !process.env.OMOCHI_NATIVE_TEST,
  },
  async (t) => {
    const root = await mkdtemp(join(tmpdir(), 'omochi-catalog-allof-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    const workspace = resolve(import.meta.dir, '../..');
    const profile = process.env.OMOCHI_NATIVE_PROFILE ?? 'debug';
    if (profile !== 'debug' && profile !== 'release')
      throw new Error('invalid native profile');
    const common = (name: string) => ({
      $ref: `https://a2ui.org/specification/v1_0/common_types.json#/$defs/${name}`,
    });
    const binding = {
      type: 'object',
      required: ['@path'],
      properties: { '@path': { enum: ['/x'] } },
    };
    const alternatives = {
      oneOf: [common('DataBinding'), common('FunctionCall')],
    };
    const names = ['foo', 'bar'].map((name) => ({
      required: ['@call'],
      properties: { '@call': { enum: [name] } },
    }));
    const fields = {
      type: 'object',
      properties: {
        scalar: {
          type: 'object',
          required: ['args'],
          properties: {
            args: { anyOf: [{ type: 'string' }, { type: 'number' }] },
          },
        },
        info: {
          type: 'object',
          required: ['@@tag'],
          properties: { '@@tag': { type: 'string' } },
        },
        summary: {
          type: 'object',
          required: ['@call', 'args'],
          properties: {
            '@call': { enum: ['summarize'] },
            args: { properties: { subject: binding } },
          },
        },
      },
    };
    await writeFile(
      join(root, 'input.json'),
      JSON.stringify({
        components: {
          Panel: {
            properties: {
              item: {
                ...common('Action'),
                properties: { event: { properties: { context: fields } } },
              },
              lookup: alternatives,
              access: common('AccessibilityAttributes'),
              binding: { ...common('DataBinding'), properties: { label: {} } },
              dynamic: {
                ...common('DynamicString'),
                properties: { label: {} },
              },
              path: {
                ...common('DynamicValue'),
                type: 'object',
                required: ['@path'],
                properties: { '@path': {}, label: {} },
              },
              call: {
                ...common('DynamicValue'),
                type: 'object',
                required: ['@call'],
                properties: { args: {}, label: {} },
              },
              named: { ...common('FunctionCall'), oneOf: names },
              query: {
                ...common('FunctionCall'),
                properties: { args: fields },
              },
              targets: {
                ...common('ChildList'),
                type: 'array',
                items: common('Child'),
              },
              target: {
                anyOf: [
                  { type: 'object', properties: { target: common('Child') } },
                  { enum: [null] },
                ],
                required: ['target'],
              },
            },
          },
          Edge: {
            properties: {
              empty: { allOf: [] },
              conditional: {
                // JSON Schema uses then for the conditional branch.
                // oxlint-disable-next-line unicorn/no-thenable
                allOf: [{ if: { type: 'string' }, then: { minLength: 1 } }],
              },
              array: { type: 'array', items: { allOf: [] } },
              union: { oneOf: [{ allOf: [] }, { type: 'string' }] },
            },
          },
        },
      }),
    );
    const generate = Bun.spawn(
      [
        join(workspace, 'crates/target', profile, 'omochi-ui'),
        'generate',
        'catalog',
        '--catalog',
        join(root, 'input.json'),
        '--python',
        join(root, 'catalog.py'),
        '--typescript',
        join(root, 'catalog.ts'),
      ],
      { stdout: 'pipe', stderr: 'pipe' },
    );
    const generationError = await new Response(generate.stderr).text();
    expect(await generate.exited, generationError).toBe(0);
    await symlink(join(workspace, 'node_modules'), join(root, 'node_modules'));
    await writeFile(
      join(root, 'usage.ts'),
      `
import type { EdgeProps, PanelProps } from "./catalog.js";
const fields = { scalar: { args: 123 }, info: { '@tag': 'red' },
  summary: {call:'summarize', args:{subject:{path:'/x'}}, returnType:'string'} } as const;
const panel: PanelProps = {
  item: {event:{name:'save', context:fields}},
  query: {call:'lookup', args:fields, returnType:'string'},
  targets:['entry'], target:null,
};
const fn = {call:'get', args:{}, returnType:'string'} as const;
panel.access = {label: fn, description: {path:'/title'}};
const mixed = {path:'/title', ...fn};
// @ts-expect-error Accessibility fields encode one expression each.
panel.access = {label: mixed};
const labelled = {path:'/title', label:'tea'};
panel.binding = panel.path = {path:'/title'};
panel.dynamic = fn;
panel.call = {call:'now', args:{n:1}};
// @ts-expect-error A function inside args is not a JSON value.
panel.call = {call:'now', args:{n:()=>true}};
// @ts-expect-error A declared extra field still prevents path conversion.
panel.binding = labelled;
// @ts-expect-error The same rule applies to a dynamic expression.
panel.dynamic = labelled;
// @ts-expect-error An index signature cannot erase a declared extra path key.
panel.path = labelled;
// @ts-expect-error Calls with declared extra keys would also become literals.
panel.call = {call:'now', args:{}, label:'tea'};
// @ts-expect-error Empty property schemas cannot override the encoder's key types.
panel.path = {path:42};
// @ts-expect-error The JSON index signature cannot admit unknown wire keys.
panel.path = {path:'/title', extra:'tea'};
// @ts-expect-error Only encoded call keys can appear in a call literal.
panel.call = {call:'now', args:{}, extra:12};
// @ts-expect-error An undefined path cannot satisfy a required binding with a call.
panel.path = {path:undefined, ...fn};
// @ts-expect-error A function needs a map of arguments.
panel.call = {call:'now',args:123};
panel.lookup = {path:'/title'};
panel.lookup = {call:'get', args:{}, returnType:'string'};
// @ts-expect-error Mixing the two direct references would encode a literal.
panel.lookup = {path:'/title', call:'get', args:{}, returnType:'string'};
panel.named = {call:'foo', args:{}, returnType:'string'};
panel.named = {call:'bar', args:{}, returnType:'string'};
// @ts-expect-error Only the call name is narrowed by these alternatives.
panel.named = {call:'other', args:{}, returnType:'string'};
panel.target = {target:'entry'};
// @ts-expect-error Object-only requirements still apply to objects.
panel.target = {};
// @ts-expect-error Wire escaping must not leak into SDK fields.
panel.item = {event:{name:'save',context:{info:{'@@tag':'red'}}}};
// @ts-expect-error The nested binding must honor the wire enum.
panel.query = {...panel.query!,args:{summary:{call:'summarize',args:{subject:{path:'/y'}},returnType:'string'}}};

const props: EdgeProps = { empty: {}, conditional: 42, array: [true], union: null };
// @ts-expect-error An ignored conditional yields unknown, which requires narrowing.
const value: string = props.conditional;
void value;
`,
    );
    await writeFile(
      join(root, 'tsconfig.json'),
      JSON.stringify({
        compilerOptions: {
          target: 'ES2023',
          module: 'Preserve',
          moduleResolution: 'Bundler',
          strict: true,
          noEmit: true,
          skipLibCheck: true,
          types: [],
        },
        files: ['catalog.ts', 'usage.ts'],
      }),
    );
    const compile = Bun.spawn(
      [
        process.execPath,
        join(workspace, 'node_modules/typescript/bin/tsc'),
        '--project',
        join(root, 'tsconfig.json'),
        '--pretty',
        'false',
      ],
      { stdout: 'pipe', stderr: 'pipe' },
    );
    const [stdout, stderr, status] = await Promise.all([
      new Response(compile.stdout).text(),
      new Response(compile.stderr).text(),
      compile.exited,
    ]);
    expect(status, stdout + stderr).toBe(0);
    const python = Bun.spawn(
      [
        'python3',
        '-B',
        '-c',
        `
from typing import Any, get_type_hints
from catalog import EdgeProps
assert get_type_hints(EdgeProps) == {
    "empty": Any, "conditional": Any, "array": list[Any], "union": Any | str,
}
`,
      ],
      {
        env: {
          ...process.env,
          PYTHONPATH: [root, join(workspace, 'packages/sdk/python/src')].join(
            delimiter,
          ),
        },
        stdout: 'pipe',
        stderr: 'pipe',
      },
    );
    const pythonError = await new Response(python.stderr).text();
    expect(await python.exited, pythonError).toBe(0);
  },
);
