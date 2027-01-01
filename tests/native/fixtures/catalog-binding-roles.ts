import { Expr, Reconciler, UI, type V1CheckRule } from '@omochi-ui/sdk';
import {
  BINDINGROLES,
  type BindingRolesComponentMap,
  type PanelProps,
} from './catalog.js';

const ui = new UI<BindingRolesComponentMap>('main', BINDINGROLES);
const label = { path: '/literal' };
const caption: PanelProps['caption'] = { path: '/title' };
// @ts-expect-error Required binding paths must satisfy the adjacent enum.
const other: PanelProps['caption'] = { path: '/other' };
// @ts-expect-error Bindings use the SDK spelling even with wire constraints.
const wire: PanelProps['caption'] = { '@path': '/title' };
const source: PanelProps['source'] = { path: '/name' };
const summary: PanelProps['summary'] = {
  call: 'getName',
  args: {},
  returnType: 'string',
};
// @ts-expect-error A separate allOf layer narrows the binding path.
const wrongPath: PanelProps['source'] = { path: '/title' };
// @ts-expect-error The adjacent enum restricts the SDK call name.
const wrongCall: PanelProps['summary'] = { ...summary, call: 'other' };
// @ts-expect-error Without args the SDK would send a literal object.
const missingArgs: PanelProps['lookup'] = { call: 'now' };
// @ts-expect-error A call cannot use the path branch to omit its args.
const mixed: PanelProps['lookup'] = { call: 'now', path: '/name' };
// @ts-expect-error A 1.0 CheckRule condition must be a binding or call.
const literalRule: PanelProps['rule'] = { condition: true, message: 'Check' };
const textRule: PanelProps['rule'] = {
  // @ts-expect-error Text references cannot supply a check condition.
  condition: Expr.reference<string>('/title'),
};
const rule: V1CheckRule = {
  condition: Expr.reference<boolean>('/valid'),
  message: 'Check',
};
const voidRule: PanelProps['rule'] = {
  // @ts-expect-error A validation condition cannot return void.
  condition: { call: 'validate', args: {}, returnType: 'void' },
};
const mergeRule: V1CheckRule = {
  condition: {
    call: 'omochiMergeObjects',
    args: { objects: [{ valid: true }] },
    returnType: 'object',
  },
};
const catalogBinding: V1CheckRule = {
  // @ts-expect-error Only a function call can carry a catalog ID.
  condition: { path: '/valid', catalogId: 'urn:probe' },
};
const boundCall: V1CheckRule = {
  // @ts-expect-error A function call cannot also specify a binding.
  condition: { call: 'validate', args: {}, path: '/valid' },
};
const otherObjectRule: V1CheckRule = {
  // @ts-expect-error The object return type belongs to omochiMergeObjects.
  condition: { call: 'validate', args: {}, returnType: 'object' },
};
void [
  literalRule,
  textRule,
  voidRule,
  mergeRule,
  catalogBinding,
  boundCall,
  otherObjectRule,
];

const pathAndCall = { path: '/name', call: 'now', args: {} };
// @ts-expect-error Both expression branches are exclusive even in nested alternatives.
const nestedMixed: PanelProps['details'] = pathAndCall;
// @ts-expect-error A binding cannot carry fields from the closed literal.
const mixedLabel: PanelProps['choice'] = { path: '/name', label: 'Tea' };
// @ts-expect-error The encoder needs a string path even without properties.
const numericPath: PanelProps['lookup'] = { path: 42 };
// @ts-expect-error The encoder needs a string function name.
const numericCall: PanelProps['lookup'] = { call: 42, args: {} };
void [
  numericPath,
  numericCall,
  other,
  wire,
  wrongPath,
  wrongCall,
  missingArgs,
  mixed,
  nestedMixed,
  mixedLabel,
];
ui.component('Panel', {
  key: 'a',
  caption,
  label,
  name: {
    call: 'getIcon',
    args: { icon: { path: '/icon' } },
    returnType: 'string',
  },
  targets: false,
  selection: source,
  source,
  choice: { path: '/name' },
  lookup: { call: 'now', args: {} },
  summary,
});
ui.component('Panel', {
  key: 'b',
  caption: { path: '/name' },
  label,
  name: { path: '/icon' },
  rule,
  targets: ['a'],
  selection: ['abc'],
  choice: { label: 'Tea' },
});
const target = { componentId: 'a', path: '/rows' };
ui.component('Panel', {
  key: 'c',
  details: { label: 'Tea', path: '/url', title: 'One' },
  layout: { filtered: target, single: target, nested: target, shared: target },
  caption,
  label,
  name: { svgPath: { path: '/svg' }, args: { path: '/title' } },
  targets: target,
});
const messages = new Reconciler([], '1.0').render(
  ui.build(),
  BINDINGROLES.wireSites,
);
const second = new UI<BindingRolesComponentMap>('other', BINDINGROLES);
second.component('Panel', {
  key: 'first',
  caption,
  label,
  rule: { condition: { call: 'validate', args: {} } },
  name: { call: 'getText', args: { icon: 'Tea' }, returnType: 'string' },
  targets: false,
});
new Reconciler([], '1.0').render(second.build(), BINDINGROLES.wireSites);
console.log(JSON.stringify(messages[1]!.updateComponents));
