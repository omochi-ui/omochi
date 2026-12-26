import {
  computed,
  createFunctionImplementation,
  getValue,
  scrapeComponentBehavior,
  V10_CHILD_REF_OPTIONS,
  type Catalog,
  type ComponentApi,
} from '@a2ui/web_core';
import {
  A2uiRow,
  A2uiColumn,
  A2uiList,
} from '@a2ui/web_core/catalogs/basic/v1';
import { z } from 'zod';
import { pointer } from './drafts.js';

/** Keep the expansion budget and the mounted tree on the same row paths. */
export function* templateRows(path: string, rows: unknown, maps = true) {
  const prefix = path.endsWith('/') ? path : path + '/';
  if (Array.isArray(rows)) {
    for (let i = 0; i < rows.length; i++) yield prefix + i;
  } else if (maps && rows && typeof rows === 'object') {
    // An empty segment cannot identify a v1 row. Append a literal escaped
    // key so even "." is a child rather than the enclosing scope.
    for (const key of Object.keys(rows))
      if (key) yield prefix + key.replaceAll('~', '~0').replaceAll('/', '~1');
  }
}

// Web Core 0.18 only expands arrays in its structural binder. Give our
// layout implementations their own schema and cached binding behavior.
// Keep the child-list reference metadata for NodeResolver and validation.
const basicLayouts = new Set<z.ZodTypeAny>([
  A2uiRow.schema,
  A2uiColumn.schema,
  A2uiList.schema,
]);
const layouts = new WeakSet<z.ZodTypeAny>();
export function withTemplateRows<T extends ComponentApi>(
  catalog: Catalog<T>,
): Catalog<T> {
  if (catalog.protocolVersion !== '1.0') return catalog;
  let adapted = false;
  const components = Array.from(catalog.components.values(), (api) => {
    if (!basicLayouts.has(api.schema)) return api;
    const schema = api.schema.describe(api.schema.description ?? '');
    const behavior = scrapeComponentBehavior(schema, V10_CHILD_REF_OPTIONS);
    if (behavior.type !== 'OBJECT') throw new Error('missing layout behavior');
    behavior.shape.children = { type: 'DYNAMIC' };
    layouts.add(schema);
    adapted = true;
    return { ...api, schema };
  });
  if (!adapted) return catalog;
  return Object.assign(catalog.copyWith({ components }), {
    invoker: catalog.invoker,
  });
}

export const templateChildren = createFunctionImplementation(
  {
    name: 'omochiTemplateChildren',
    returnType: 'any',
    schema: z.object({ componentId: z.string(), path: z.string() }),
  },
  ({ componentId, path }, context) => {
    const base = pointer(context.resolvePath(path));
    const rows = context.dataModel.getSignal(base || '/');
    return computed(() =>
      Array.from(templateRows(base, getValue(rows)), (basePath) => ({
        id: componentId,
        basePath,
      })),
    );
  },
);

export function bindTemplateRows(
  api: ComponentApi | undefined,
  node: Record<string, unknown>,
  catalogId: string,
) {
  const { children } = node;
  if (
    !api ||
    !layouts.has(api.schema) ||
    !children ||
    typeof children !== 'object' ||
    Array.isArray(children)
  )
    return node;
  // Preserve the original reference for traversal and template ownership.
  return {
    ...node,
    children: {
      ...children,
      '@call': templateChildren.name,
      catalogId,
      args: children,
    },
  };
}
