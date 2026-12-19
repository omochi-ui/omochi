import {
  scrapeComponentBehavior,
  V10_CHILD_REF_OPTIONS,
  type BehaviorNode,
  type Catalog,
  type ComponentApi,
} from '@a2ui/web_core';
import { validateCatalog } from '@omochi-ui/core/browser';

/** Follow the same typed expression sites as Web Core's component binder.
 * A static JSON field can contain objects shaped like calls. */
export function validateComponentCatalog<T extends ComponentApi>(
  node: Record<string, unknown>,
  catalog: Catalog<T> | null | undefined,
) {
  if (!catalog) throw new Error('missing surface catalog');
  const { id } = catalog;
  validateCatalog(node, id);
  const api =
    typeof node.component === 'string'
      ? catalog.components.get(node.component)
      : undefined;
  const root = scrapeComponentBehavior(api?.schema, V10_CHILD_REF_OPTIONS);
  if (
    'catalogId' in node &&
    (root.type !== 'OBJECT' ||
      !Object.hasOwn(root.shape, 'catalogId') ||
      // Web Core interprets a string catalogId declared beside id as an
      // inlined ComponentCommon. It can route to another catalog unless
      // the standard @catalogId already pins the component to this one.
      (typeof node.catalogId === 'string' &&
        Object.hasOwn(root.shape, 'id') &&
        node['@catalogId'] !== id))
  )
    throw new Error('legacy component catalog');

  function visit(value: unknown, behavior: BehaviorNode) {
    if (!value || typeof value !== 'object') return;
    switch (behavior.type) {
      case 'OBJECT':
        for (const [key, item] of Object.entries(value)) {
          const field = Object.hasOwn(behavior.shape, key)
            ? behavior.shape[key]
            : behavior.catchall;
          if (field) visit(item, field);
        }
        break;
      case 'ARRAY':
        if (Array.isArray(value))
          for (const item of value) visit(item, behavior.element);
        break;
      case 'DYNAMIC':
      case 'ACTION':
      case 'CHECKABLE':
        if ('@call' in value && 'catalogId' in value && value.catalogId !== id)
          throw new Error('function catalog mismatch');
        for (const item of Object.values(value)) visit(item, behavior);
    }
  }
  visit(node, root);
}
