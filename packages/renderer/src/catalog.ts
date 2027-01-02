import {
  PayloadValidator,
  type MessageProcessor,
  type SurfaceModel,
  scrapeComponentBehavior,
  V10_CHILD_REF_OPTIONS,
  type BehaviorNode,
  Catalog,
  type ComponentApi,
} from '@a2ui/web_core';
import {
  bindTemplateRows,
  bindInnerLabels,
  templateChildren,
  templateIndex,
} from './templates.js';
import { validateCatalog } from '@omochi-ui/core/browser';
import {
  actionBinding,
  actionVersion,
  guardActionInput,
} from './expressions.js';

/** Follow the same typed expression sites as Web Core's component binder.
 * A static JSON field can contain objects shaped like calls. */
export function validateComponentCatalog<T extends ComponentApi>(
  node: Record<string, unknown>,
  catalog: Catalog<T> | null | undefined,
  bindingCatalogId: string,
) {
  if (!catalog) throw new Error('missing surface catalog');
  const { id, functions } = catalog;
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
  let validation = node;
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
      case 'CHECKABLE': {
        const checked =
          behavior.type === 'ACTION' ? validationAction(value) : value;
        if (checked !== value) {
          hasOpaqueDirectives = true;
          if (value === node.action) validation = { ...node, action: checked };
        }
        expressions.push(checked);
        const adapted = checkExpressions(checked);
        return behavior.type === 'ACTION'
          ? guardActionInput(
              value,
              bindingCatalogId,
              functions,
              node.component === 'Button' && node.action === value,
            )
          : adapted;
      }
      case 'STATIC':
        if (containsDirective(value)) hasOpaqueDirectives = true;
    }
    return value;
  }
  function checkExpressions(value: unknown): unknown {
    if (!value || typeof value !== 'object') return value;
    if (
      '@path' in value &&
      (typeof value['@path'] !== 'string' || Object.keys(value).length !== 1)
    )
      throw new Error('invalid input reference');
    if ('@call' in value) {
      if (typeof value['@call'] !== 'string' || !value['@call'])
        throw new Error('invalid input function');
      if ('catalogId' in value && value.catalogId !== id)
        throw new Error('function catalog mismatch');
      // Function argument names are not expression markers either.
      const args =
        'args' in value && value.args && typeof value.args === 'object'
          ? value.args
          : undefined;
      const next = args && checkFields(args);
      if (value['@call'] === '@index' && !('catalogId' in value))
        return {
          '@call': templateIndex.name,
          catalogId: bindingCatalogId,
          args: { offset: 0, ...next },
        };
      if (args) return next === args ? value : { ...value, args: next };
    }
    return checkFields(value);
  }
  function checkFields(value: object) {
    let copy: object | undefined;
    for (const [key, item] of Object.entries(value)) {
      const next = checkExpressions(item);
      if (next !== item) {
        copy ??= Array.isArray(value) ? [...value] : { ...value };
        Reflect.set(copy, key, next);
      }
    }
    return copy ?? value;
  }
  const guarded = visit(node, root) as Record<string, unknown>;
  return {
    expressions,
    hasOpaqueDirectives,
    guarded: bindTemplateRows(
      api,
      bindInnerLabels(api, guarded),
      bindingCatalogId,
    ),
    validation,
  };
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

// Core 0.18 scans the context map itself for directives and interprets bare
// path/call keys in its values as legacy expressions. Use neutral keys and
// wrap those literals for validation only, keeping all nested values visible.
function validationAction(action: object) {
  const { event } = action as { event?: { context?: Record<string, unknown> } };
  const context = event?.context;
  if (!context || typeof context !== 'object' || Array.isArray(context))
    return action;
  let changed = false;
  const values = Object.entries(context).map(([key, value], index) => {
    const literal =
      value &&
      typeof value === 'object' &&
      !Array.isArray(value) &&
      !('@path' in value) &&
      !('@call' in value) &&
      ('path' in value || 'call' in value);
    if (literal || key.startsWith('@')) changed = true;
    return [index, literal ? [value] : value];
  });
  if (!changed) return action;
  return {
    ...action,
    event: { ...event, context: Object.fromEntries(values) },
  };
}

const adaptedProcessors = new WeakSet<object>();

// Web Core 0.18 performs a second, untyped nested-call scan, even inside
// z.unknown() fields. Its processor has no public hook for that pass. Adapt
// this processor only. Validate the original expressions, then give the
// binder a guarded copy for action-time binding and expression depth checks.
export function installCatalogValidation<T extends ComponentApi>(
  processor: MessageProcessor<T>,
) {
  if (adaptedProcessors.has(processor)) return;
  // Keep the adapter local to the processor's surfaces. Caller-owned
  // catalogs (including their function maps and invokers) remain unchanged.
  let id = 'urn:omochi-ui:action-bindings';
  while (processor.catalogs.some((catalog) => catalog.id === id))
    id += ':local';
  const bindings = new Catalog<T>(
    id,
    '1.0',
    [],
    [actionBinding, actionVersion, templateChildren, templateIndex],
  );
  const guardedNodes = new WeakMap<object, Record<string, unknown>>();
  const apply = processor['applyComponentUpdate'].bind(processor);
  processor['applyComponentUpdate'] = (
    node: Record<string, unknown>,
    surface: SurfaceModel<T>,
  ) => {
    const guarded = guardedNodes.get(node);
    if (guarded && surface.availableCatalogs instanceof Map)
      surface.availableCatalogs.set(id, bindings);
    return apply(guarded ?? node, surface);
  };
  const validate = processor['validateComponentProperties'].bind(processor);
  processor['validateComponentProperties'] = (
    node: Record<string, unknown>,
    surface: SurfaceModel<T>,
  ) => {
    guardedNodes.delete(node);
    const catalog = surface.defaultCatalog;
    if (surface.protocolVersion !== '1.0' || !catalog)
      return validate(node, surface);
    const { expressions, hasOpaqueDirectives, guarded, validation } =
      validateComponentCatalog(node, catalog, id);
    if (guarded !== node) guardedNodes.set(node, guarded);
    if (
      catalog.id ===
      'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json'
    )
      return validate(validation, surface);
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
  adaptedProcessors.add(processor);
}
