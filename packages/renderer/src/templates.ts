import {
  computed,
  createFunctionImplementation,
  getValue,
  scrapeComponentBehavior,
  V10_CHILD_REF_OPTIONS,
  type Catalog,
  type ComponentApi,
  type DataContext,
} from '@a2ui/web_core';
import {
  A2uiRow,
  A2uiColumn,
  A2uiList,
} from '@a2ui/web_core/catalogs/basic/v1';
import { IndexImplementation } from '@a2ui/web_core/v1_0';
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
// React wraps its views in a second host. Only the semantic element inside
// owns the name and description. Leave live/hidden on the host for inertness.
export const innerView = Symbol('innerView');

export function bindInnerLabels(
  api: ComponentApi | undefined,
  node: Record<string, unknown>,
) {
  const value = node['@accessibility'];
  if (!api || !(innerView in api) || !value || typeof value !== 'object')
    return node;
  const { label, description, ...host } = value as Record<string, unknown>;
  return {
    ...node,
    '@accessibility': {
      ...host,
      ...(label !== undefined && { innerLabel: label }),
      ...(description !== undefined && { innerDescription: description }),
    },
  };
}

function addInnerLabels(behavior: ReturnType<typeof scrapeComponentBehavior>) {
  if (behavior.type !== 'OBJECT') throw new Error('missing component behavior');
  const attrs = behavior.shape['@accessibility'];
  if (attrs?.type !== 'OBJECT')
    throw new Error('missing accessibility behavior');
  behavior.shape['@accessibility'] = {
    ...attrs,
    shape: {
      ...attrs.shape,
      innerLabel: { type: 'DYNAMIC' },
      innerDescription: { type: 'DYNAMIC' },
    },
  };
}

export function adaptCatalogBindings<T extends ComponentApi>(
  catalog: Catalog<T>,
): Catalog<T> {
  if (catalog.protocolVersion !== '1.0') return catalog;
  let adapted = false;
  const components = Array.from(catalog.components.values(), (api) => {
    const layout = basicLayouts.has(api.schema);
    if (!layout && !(innerView in api)) return api;
    const schema = api.schema.describe(api.schema.description ?? '');
    const behavior = scrapeComponentBehavior(schema, V10_CHILD_REF_OPTIONS);
    if (layout) {
      if (behavior.type !== 'OBJECT')
        throw new Error('missing layout behavior');
      behavior.shape.children = { type: 'DYNAMIC' };
      layouts.add(schema);
    }
    if (innerView in api) addInnerLabels(behavior);
    adapted = true;
    return { ...api, schema };
  });
  if (!adapted) return catalog;
  const invoker: typeof catalog.invoker = (name, args, context, signal) => {
    const scope =
      name === 'formatString' &&
      typeof args.value === 'string' &&
      args.value.includes('@index')
        ? indexedContext(context)
        : context;
    return scope && catalog.invoker(name, args, scope, signal);
  };
  return Object.assign(catalog.copyWith({ components }), { invoker });
}

// Web Core infers @index from a numeric last path segment. Map keys
// identify the row but never encode its display position. Cache one lookup
// per collection signal value, which Web Core replaces on every update.
const positions = new WeakMap<object, Map<string, number>>();
function indexedContext(context: DataContext) {
  if (context.path === '/' || context.explicitIndex !== undefined)
    return context;
  const row = pointer(context.path);
  const base = row.slice(0, row.lastIndexOf('/'));
  const rows = getValue(context.dataModel.getSignal(base || '/'));
  // A removed row's passive labels can re-evaluate before NodeResolver
  // unmounts them. There is no current index for these labels.
  if (
    context.parent &&
    context.isPassiveEvaluation &&
    context.dataModel.get(row) === undefined &&
    !(Array.isArray(rows) && /^\d+$/.test(row.slice(base.length + 1)))
  )
    return;
  if (!rows || typeof rows !== 'object' || Array.isArray(rows)) return context;
  let order = positions.get(rows);
  if (!order) {
    order = new Map();
    for (const path of templateRows(base, rows)) order.set(path, order.size);
    positions.set(rows, order);
  }
  const index = order.get(row);
  return index === undefined ? context : context.nested('.', index);
}

// System calls bypass the catalog invoker. Forward direct uses to the same
// implementation with the same scope as formatString's embedded calls.
export const templateIndex = {
  ...IndexImplementation,
  name: 'omochiTemplateIndex',
  execute(
    args: Record<string, unknown>,
    context: DataContext,
    signal?: AbortSignal,
  ) {
    const scope = indexedContext(context);
    return scope && IndexImplementation.execute(args, scope, signal);
  },
};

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
