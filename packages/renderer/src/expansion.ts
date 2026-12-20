import {
  DataContext,
  DataModel,
  extractRefFields,
  MAX_GLOBAL_DEPTH,
  V10_CHILD_REF_OPTIONS,
  V09_CHILD_REF_OPTIONS,
  type ComponentApi,
  type RefFields,
  type SurfaceModel,
} from '@a2ui/web_core';
import { SessionFault } from '@omochi-ui/core/browser';

const maxSurfaceInstances = 10_000;

type Definition = Record<string, unknown>;

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function forEachChild(
  props: Definition,
  fields: RefFields,
  child: (value: unknown) => void,
) {
  for (const [key, ref] of fields) {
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
}

function sameChildren(
  fields: RefFields,
  before: Definition,
  after: Definition,
) {
  if (!fields.size) return true;
  const previous: unknown[] = [];
  forEachChild(before, fields, (value) => previous.push(value));
  let index = 0;
  let same = true;
  forEachChild(after, fields, (value) => {
    const old = previous[index++];
    if (value === old) return;
    if (
      !record(value) ||
      !record(old) ||
      value.componentId !== old.componentId ||
      value.path !== old.path
    )
      same = false;
  });
  return same && index === previous.length;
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
  const legacy = surface.protocolVersion === 'v0.9';
  const options = legacy ? V09_CHILD_REF_OPTIONS : V10_CHILD_REF_OPTIONS;
  const changes = new Map<string, Definition>();
  const ancestors = new Set<string>();
  let instances = 0;
  let model: DataModel | undefined;
  function visit(id: string, path: string) {
    // Reject this message before mutation. This is not a session-wide
    // allocation failure: other surfaces and their drafts remain usable.
    if (
      ++instances > maxSurfaceInstances ||
      ancestors.size > MAX_GLOBAL_DEPTH ||
      ancestors.has(id)
    )
      throw new SessionFault('ProtocolError');

    const change = changes.get(id);
    const current = surface.componentsModel.get(id);
    const type = change?.component ?? current?.type;
    if (typeof type !== 'string') return;
    const catalog =
      legacy && typeof change?.catalogId === 'string'
        ? surface.availableCatalogs.get(change.catalogId)
        : (current?.catalog ?? surface.defaultCatalog);
    const api = catalog?.components.get(type);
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
    forEachChild(props, extractRefFields(api.schema, options), child);
    ancestors.delete(id);
  }
  // Core notifies mounted resolvers as each definition is installed, even
  // inside batchWrite. Check the prefix before any change that can remove
  // edges. Between such changes expansion can only grow, so a batch of new
  // definitions or edits with unchanged child references needs one traversal.
  for (const update of updates) {
    if (typeof update.id !== 'string') throw new SessionFault('ProtocolError');
    const old = surface.componentsModel.get(update.id);
    const fields =
      old &&
      extractRefFields(old.catalog.components.get(old.type)?.schema, options);
    // Legacy batches can replace an ID twice. In that case the original
    // definition no longer describes the currently staged edges.
    const repeated = changes.has(update.id);
    if (
      !repeated &&
      old &&
      fields &&
      (update.component ?? old.type) === old.type &&
      (!legacy ||
        typeof update.catalogId !== 'string' ||
        update.catalogId === old.catalog.id) &&
      sameChildren(fields, old.properties, update)
    )
      continue;
    if (repeated || (changes.size && fields?.size)) {
      visit(surface.rootId, '/');
      instances = 0;
    }
    changes.set(update.id, update);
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
