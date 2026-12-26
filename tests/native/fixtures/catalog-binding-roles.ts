import { Reconciler, UI } from '@omochi-ui/sdk';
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
void [other, wire, wrongPath, wrongCall];
ui.component('Panel', {
  key: 'a',
  caption,
  label,
  name: 'add',
  targets: false,
  source,
  summary,
});
ui.component('Panel', {
  key: 'b',
  caption: { path: '/name' },
  label,
  name: { path: '/icon' },
  targets: ['a'],
});
ui.component('Panel', {
  key: 'c',
  caption,
  label,
  name: { svgPath: { path: '/svg' } },
  targets: { componentId: 'a', path: '/rows' },
});
const messages = new Reconciler([], '1.0').render(
  ui.build(),
  BINDINGROLES.wireSites,
);
console.log(JSON.stringify(messages[1]!.updateComponents));
