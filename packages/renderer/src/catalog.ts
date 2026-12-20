import {
  PayloadValidator,
  type MessageProcessor,
  type SurfaceModel,
  scrapeComponentBehavior,
  V10_CHILD_REF_OPTIONS,
  type BehaviorNode,
  type Catalog,
  type ComponentApi,
} from '@a2ui/web_core';
import { validateCatalog } from '@omochi-ui/core/browser';
import { guardActionInput } from './expressions.js';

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

  const expressions: unknown[] = [];
  let hasOpaqueDirectives = false;
  function visit(value: unknown, behavior: BehaviorNode): unknown {
    if (!value || typeof value !== 'object') return value;
    switch (behavior.type) {
      case 'OBJECT': {
        let guarded: Record<string, unknown> | undefined;
        for (const [key, item] of Object.entries(value)) {
          const field = Object.hasOwn(behavior.shape, key)
            ? behavior.shape[key]
            : behavior.catchall;
          if (value !== node && key.startsWith('@')) hasOpaqueDirectives = true;
          if (value === node && (key === '@metadata' || key === '@catalogId'))
            continue;
          const dynamic =
            value === node &&
            (key === '@checks' ||
              key === '@accessibility' ||
              (!field && (key === 'accessibility' || key === 'checks')));
          const next = visit(
            item,
            dynamic ? { type: 'DYNAMIC' } : (field ?? { type: 'STATIC' }),
          );
          if (next !== item) {
            guarded ??= { ...value };
            guarded[key] = next;
          }
        }
        return guarded ?? value;
      }
      case 'ARRAY': {
        if (!Array.isArray(value)) return value;
        let guarded: unknown[] | undefined;
        for (const [i, item] of value.entries()) {
          const next = visit(item, behavior.element);
          if (next !== item) {
            guarded ??= [...value];
            guarded[i] = next;
          }
        }
        return guarded ?? value;
      }
      case 'DYNAMIC':
      case 'ACTION':
      case 'CHECKABLE':
        expressions.push(value);
        checkExpressions(value);
        return behavior.type === 'ACTION' ? guardActionInput(value) : value;
      case 'STATIC':
        if (containsDirective(value)) hasOpaqueDirectives = true;
    }
    return value;
  }
  function checkExpressions(value: unknown): void {
    if (!value || typeof value !== 'object') return;
    if (
      '@path' in value &&
      (typeof value['@path'] !== 'string' || Object.keys(value).length !== 1)
    )
      throw new Error('invalid input reference');
    if ('@call' in value && 'catalogId' in value && value.catalogId !== id)
      throw new Error('function catalog mismatch');
    Object.values(value).forEach(checkExpressions);
  }
  const guarded = visit(node, root) as Record<string, unknown>;
  return { expressions, hasOpaqueDirectives, guarded };
}

function containsDirective(value: unknown): boolean {
  return (
    !!value &&
    typeof value === 'object' &&
    Object.entries(value).some(
      ([key, item]) => key.startsWith('@') || containsDirective(item),
    )
  );
}

// Web Core 0.18's DynamicValue union accepts arrays but still treats any
// object with a bare path or call key as a legacy expression. Validate such
// 1.0 objects inside an array so the nested-call walk still sees every field.
// The model and its action binder receive the original object.
function basicValidationPayload(node: Record<string, unknown>) {
  if (node.component !== 'Button') return node;
  const action = node.action as {
    event?: { context?: Record<string, unknown> };
  };
  const context = action.event?.context;
  if (!context) return node;
  const values = Object.entries(context).map(([key, value]) => {
    const literal =
      value &&
      typeof value === 'object' &&
      !Array.isArray(value) &&
      !('@path' in value) &&
      !('@call' in value) &&
      ('path' in value || 'call' in value);
    return [key, literal ? [value] : value];
  });
  return {
    ...node,
    action: {
      ...action,
      event: { ...action.event, context: Object.fromEntries(values) },
    },
  };
}

// Web Core 0.18 performs a second, untyped nested-call scan, even inside
// z.unknown() fields. Its processor has no public hook for that pass. Adapt
// this processor only. Validate the original expressions, then give the
// binder a guarded copy only for nodes containing an over-deep action.
export function installCatalogValidation<T extends ComponentApi>(
  processor: MessageProcessor<T>,
) {
  const guardedNodes = new WeakMap<object, Record<string, unknown>>();
  const apply = processor['applyComponentUpdate'].bind(processor);
  processor['applyComponentUpdate'] = (
    node: Record<string, unknown>,
    surface: SurfaceModel<T>,
  ) => apply(guardedNodes.get(node) ?? node, surface);
  const validate = processor['validateComponentProperties'].bind(processor);
  processor['validateComponentProperties'] = (
    node: Record<string, unknown>,
    surface: SurfaceModel<T>,
  ) => {
    guardedNodes.delete(node);
    const catalog = surface.defaultCatalog;
    if (surface.protocolVersion !== '1.0' || !catalog)
      return validate(node, surface);
    const { expressions, hasOpaqueDirectives, guarded } =
      validateComponentCatalog(node, catalog);
    if (guarded !== node) guardedNodes.set(node, guarded);
    if (
      catalog.id ===
      'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json'
    )
      return validate(basicValidationPayload(node), surface);
    if (!hasOpaqueDirectives) return validate(node, surface);

    // First check all original properties against the real schema. Then run
    // the same validator's recursive call checks over just the binder sites.
    // An empty component map permits any container without bypassing function
    // argument, caller, or identifier checks.
    new PayloadValidator(catalog).validateComponent(node, undefined, {
      skipNestedFunctions: true,
    });
    new PayloadValidator(
      catalog.copyWith({ components: [] }),
    ).validateComponent({
      id: 'root',
      component: 'Expressions',
      expressions,
    });
  };
}
