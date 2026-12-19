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
  function visit(value: unknown, behavior: BehaviorNode) {
    if (!value || typeof value !== 'object') return;
    switch (behavior.type) {
      case 'OBJECT':
        for (const [key, item] of Object.entries(value)) {
          const field = Object.hasOwn(behavior.shape, key)
            ? behavior.shape[key]
            : behavior.catchall;
          if (value !== node && key.startsWith('@')) hasOpaqueDirectives = true;
          if (value === node && (key === '@metadata' || key === '@catalogId'))
            continue;
          if (
            value === node &&
            (key === '@checks' ||
              key === '@accessibility' ||
              (!field && (key === 'accessibility' || key === 'checks')))
          )
            visit(item, { type: 'DYNAMIC' });
          else visit(item, field ?? { type: 'STATIC' });
        }
        break;
      case 'ARRAY':
        if (Array.isArray(value))
          for (const item of value) visit(item, behavior.element);
        break;
      case 'DYNAMIC':
      case 'ACTION':
      case 'CHECKABLE':
        expressions.push(value);
        checkCalls(value);
        break;
      case 'STATIC':
        if (containsDirective(value)) hasOpaqueDirectives = true;
    }
  }
  function checkCalls(value: unknown): void {
    if (!value || typeof value !== 'object') return;
    if ('@call' in value && 'catalogId' in value && value.catalogId !== id)
      throw new Error('function catalog mismatch');
    Object.values(value).forEach(checkCalls);
  }
  visit(node, root);
  return { expressions, hasOpaqueDirectives };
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

// Web Core 0.18 performs a second, untyped nested-call scan, even inside
// z.unknown() fields. Its processor has no public hook for that pass. Adapt
// only this processor's validation step, never the wire or published data.
// The ordinary batch, graph, model and action processing stay in Core.
export function installCatalogValidation<T extends ComponentApi>(
  processor: MessageProcessor<T>,
) {
  const validate = processor['validateComponentProperties'].bind(processor);
  processor['validateComponentProperties'] = (
    node: Record<string, unknown>,
    surface: SurfaceModel<T>,
  ) => {
    const catalog = surface.defaultCatalog;
    if (surface.protocolVersion !== '1.0' || !catalog)
      return validate(node, surface);
    const { expressions, hasOpaqueDirectives } = validateComponentCatalog(
      node,
      catalog,
    );
    if (
      !hasOpaqueDirectives ||
      catalog.id ===
        'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json'
    )
      return validate(node, surface);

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
