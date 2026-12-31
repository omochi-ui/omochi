import { Reconciler, UI } from '@omochi-ui/sdk';
import {
  SCOPEDVALUES,
  type PanelProps,
  type ScopedValuesComponentMap,
} from './catalog.js';

type Options = PanelProps['options'];
const named = { call: 'foo', args: {}, returnType: 'string' } as const;
const lookup = {
  call: 'lookup',
  args: { q: 'x' },
  returnType: 'string',
} as const;
const partial: Partial<Options> = {};
for (const key of ['dynamicFirst', 'callFirst'] as const) {
  partial[key] = named;
  // @ts-expect-error Both intersection orders must keep the call restriction.
  partial[key] = { ...named, call: 'other' };
}
const mixed = { path: '/name', ...named } as const;
// @ts-expect-error A permitted path cannot also contain a call.
partial.dynamic = mixed;
// @ts-expect-error A narrowed call must still encode as a call.
partial.dynamicFirst = mixed;
// @ts-expect-error The order of the references cannot change exclusivity.
partial.callFirst = mixed;
for (const key of ['constrained', 'dynamicConstraint'] as const) {
  partial[key] = { path: '/x' };
  partial[key] = lookup;
}
// A constraint on an optional call argument also admits a binding.
partial.optionalArgs = { path: '/x' };
const annotatedPath = { path: '/x', returnType: 'string' } as const;
// @ts-expect-error An annotated path would be encoded as literal data.
partial.constrained = annotatedPath;
// @ts-expect-error The partial args constraint still requires q.
partial.constrained = { ...lookup, args: {} };
// @ts-expect-error A path cannot be combined with a call.
partial.constrained = { path: '/x', ...lookup };
// @ts-expect-error DynamicString also requires a single expression.
partial.dynamicConstraint = { path: '/x', ...lookup };
const dynamic: Options['dynamic'] = { path: '/name' };
// @ts-expect-error DynamicString still enforces the narrowed binding path.
const otherDynamic: Options['dynamic'] = { path: '/bad' };
void [dynamic, otherDynamic];
const validCall: Options['expression'] = {
  call: 'getName',
  args: {},
  returnType: 'string',
};
const forbiddenCall: Options['expression'] = {
  // @ts-expect-error Both branches must enforce their own SDK key constraint.
  call: 'invalid',
  args: {},
  returnType: 'string',
};
// @ts-expect-error A binding shares the union with calls but excludes other paths.
const forbiddenPath: Options['expression'] = { path: '/bad' };
// @ts-expect-error Narrowing to objects still restricts the selected binding.
const forbiddenNarrowed: Options['narrowed'] = { path: '/bad' };
const forbiddenItem: Options['choice'] = {
  mode: 'b',
  // @ts-expect-error Project the item constraint through either object branch.
  items: [{ path: '/bad' }],
};
void [
  validCall,
  forbiddenCall,
  forbiddenPath,
  forbiddenNarrowed,
  forbiddenItem,
];

const ui = new UI<ScopedValuesComponentMap>('main', SCOPEDVALUES);
const binding = { path: '/name' } satisfies PanelProps['binding'];
const summary: PanelProps['summary'] = {
  call: 'required',
  args: { value: binding },
  returnType: 'boolean',
};
const maybe: PanelProps['maybe'] = { path: '/maybe' };
// @ts-expect-error The binding constraint excludes null.
const badNull: PanelProps['binding'] = null;
// @ts-expect-error The allowed path is enforced even with a nullable reference.
const badPath: PanelProps['binding'] = { path: '/other' };
// @ts-expect-error The call name is constrained by the preceding layer.
const badName: PanelProps['summary'] = { ...summary, call: 'other' };
// @ts-expect-error The SDK expects its own names, including inside arrays.
const badNested: PanelProps['options']['pick.*~'] = [{ '@path': '/nested' }];
const badEntry: PanelProps['options']['byName'] = {
  // @ts-expect-error Entry constraints apply to every value in the dictionary.
  a: { ...summary, call: 'other' },
};
// @ts-expect-error Ordinary data must keep the declared wire-looking key.
const badData: PanelProps['checks'] = { path: '/literal' };
type Dictionary = PanelProps['options']['dictionary'];
// @ts-expect-error Required-only keys still use the dictionary value type.
const badChosen: Dictionary = { chosen: 1 };
// @ts-expect-error An undeclared key also requires a binding.
const badExtra: Dictionary = { chosen: binding, extra: 2 };
// @ts-expect-error A required dictionary key cannot be omitted.
const badMissing: Dictionary = { extra: binding };
const alternative: PanelProps['options']['either'] = { path: '/b' };
// @ts-expect-error Both applicable alternatives restrict the SDK path.
const badAlternative: PanelProps['options']['either'] = { path: '/c' };
void [badChosen, badExtra, badMissing, alternative, badAlternative];
void [maybe, badNull, badPath, badName, badNested, badEntry, badData];

ui.component('Leaf', { key: 'a', text: 'A' });
ui.component('Panel', {
  key: 'b',
  direct: 'a',
  bundled: 'a',
  pointer: 'a',
  plain: 'a',
  binding,
  summary,
  maybe: null,
  options: {
    choice: { mode: 'a', items: [binding] },
    narrowed: binding,
    expression: validCall,
    dynamicFirst: named,
    callFirst: named,
    constrained: lookup,
    dynamicConstraint: lookup,
    dictionary: { chosen: binding },
    either: { path: '/a' },
    'pick.*~': [{ path: '/nested' }],
    byName: { chosen: summary },
  },
  checks: { '@path': '/ordinary', path: '/literal' },
});
const messages = new Reconciler([], '1.0').render(
  ui.build(),
  SCOPEDVALUES.wireSites,
);
console.log(JSON.stringify(messages[1]!.updateComponents));
