import {
  DataContext,
  DataModel,
  extractRefFields,
  MAX_GLOBAL_DEPTH,
  V10_CHILD_REF_OPTIONS,
  type ComponentApi,
  type SurfaceModel,
} from '@a2ui/web_core';
import { SessionFault } from '@omochi-ui/core/browser';

const maxSurfaceInstances = 10_000;

type Definition = Record<string, unknown> & { id: string };

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/**
 * Web Core caps each template separately. Count the edges from the root
 * before the resolver instantiates them, including repeats and placeholders.
 * Only the current ancestry is cyclic; siblings can share a definition.
 */
export function validateExpansion<T extends ComponentApi>(
  surface: SurfaceModel<T>,
  updates: readonly Definition[] = [],
  candidate: () => DataModel = () => surface.dataModel,
): number {
  const changes = new Map(updates.map((item) => [item.id, item]));
  const ancestors = new Set<string>();
  let instances = 0;
  let model: DataModel | undefined;
  function visit(id: string, path: string) {
    if (++instances > maxSurfaceInstances)
      throw new SessionFault('CapacityExceeded');
    if (ancestors.size > MAX_GLOBAL_DEPTH || ancestors.has(id))
      throw new SessionFault('ProtocolError');

    const change = changes.get(id);
    const current = surface.componentsModel.get(id);
    const type = change?.component ?? current?.type;
    if (typeof type !== 'string') return;
    const api = surface.defaultCatalog?.components.get(type);
    const props = change ?? current?.properties;
    if (!api || !props) return;

    ancestors.add(id);
    function child(value: unknown) {
      if (typeof value === 'string') {
        visit(value, path);
      } else if (record(value) && typeof value.componentId === 'string') {
        if (typeof value.path !== 'string') {
          visit(value.componentId, path);
          return;
        }
        model ??= candidate();
        const base = new DataContext(model, path).nested(value.path);
        const rows = model.get<unknown>(base.path);
        if (Array.isArray(rows)) {
          for (let i = 0; i < rows.length; i++)
            visit(value.componentId, base.resolvePath(String(i)));
        }
      }
    }
    for (const [key, ref] of extractRefFields(
      api.schema,
      V10_CHILD_REF_OPTIONS,
    )) {
      const value: unknown = props[key];
      if (!Array.isArray(value)) {
        child(value);
        continue;
      }
      for (const entry of value) {
        if (ref.kind === 'nested' && record(entry)) {
          for (const key of ref.keys) {
            const nested = entry[key];
            if (Array.isArray(nested)) nested.forEach(child);
            else child(nested);
          }
        } else child(entry);
      }
    }
    ancestors.delete(id);
  }
  visit(surface.rootId, '/');
  return instances;
}

const guarded = new WeakSet<DataModel>();

/** Form bindings write locally through the same setter as incoming patches.
 * Build a detached candidate only if a reachable template needs its rows. */
export function guardTemplateData<T extends ComponentApi>(
  surface: SurfaceModel<T>,
) {
  const model = surface.dataModel;
  if (guarded.has(model)) return;
  guarded.add(model);
  const set = model.set.bind(model);
  model.set = (path, value, preserveNull) => {
    validateExpansion(surface, [], () => {
      const candidate = new DataModel(
        path === '/' || path === '' ? {} : model.get('/'),
      );
      return candidate.set(path, value, preserveNull);
    });
    return set(path, value, preserveNull);
  };
}
