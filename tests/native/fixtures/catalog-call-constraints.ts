import { DeclarationError, Reconciler, UI } from '@omochi-ui/sdk';
import {
  CALLCONSTRAINTS,
  type CallConstraintsComponentMap,
} from './catalog.js';

const ui = new UI<CallConstraintsComponentMap>('main', CALLCONSTRAINTS);
const boundIcon = {
  call: 'getIcon',
  args: { icon: { path: '/icon' } },
  returnType: 'string',
} as const;
ui.component('Panel', {
  key: 'a',
  strict: boundIcon,
  nullable: { ...boundIcon, args: { icon: null } },
  wrapped: { ...boundIcon, call: 'getText', args: { icon: 'Tea' } },
  pruned: { ...boundIcon, args: { icon: 'Tea' } },
  factored: boundIcon,
});
const declaration = ui.build();
const messages = new Reconciler([], '1.0').render(
  declaration,
  CALLCONSTRAINTS.wireSites,
);
for (const field of ['strict', 'wrapped', 'factored']) {
  const invalid = structuredClone(declaration);
  invalid.root.slots![0]!.nodes[0]!.props[field] = {
    call: 'getIcon',
    args: { icon: null },
  };
  try {
    new Reconciler([], '1.0').render(invalid, CALLCONSTRAINTS.wireSites);
    throw new Error(`${field} accepted a null argument`);
  } catch (error) {
    if (!(error instanceof DeclarationError)) throw error;
  }
}
console.log(JSON.stringify(messages[1]!.updateComponents));
