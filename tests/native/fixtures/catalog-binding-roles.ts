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
void [other, wire];
ui.component('Panel', {
  key: 'a',
  caption,
  label,
  name: 'add',
  targets: false,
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
