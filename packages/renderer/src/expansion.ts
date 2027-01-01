import { currentAction, renewButtons } from './expressions.js';
import { templateRows } from './templates.js';
import { draftsFor, pointer, type DraftOwner } from './drafts.js';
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
    // ComponentCommon describes the envelope id with the same schema as a
    // child reference. Nested ids below this level may still be real edges.
    if (key === 'id') continue;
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

class ExpansionCycle extends SessionFault {}

/** Preserve wire order unless a prefix is cyclic. In that case inspect the
 * completed graph first, then install its children before their parents.
 * Check all prefixes again in the actual installation order before publishing. */
export function orderComponentUpdates<
  T extends ComponentApi,
  U extends Definition,
>(surface: SurfaceModel<T>, updates: U[]): U[] {
  try {
    validateExpansion(surface, updates);
    return updates;
  } catch (error) {
    if (!(error instanceof ExpansionCycle) || updates.length < 2) throw error;
  }
  const order = new Set<string>();
  validateExpansion(surface, updates, undefined, order);
  const pending = new Map(updates.map((node) => [node.id, node]));
  const sorted: U[] = [];
  for (const id of order) {
    const update = pending.get(id);
    if (update) {
      sorted.push(update);
      pending.delete(id);
    }
  }
  for (const node of pending.values()) sorted.push(node);
  validateExpansion(surface, sorted);
  return sorted;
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
  finalOrder?: Set<string>,
  onTemplate?: (binding: string) => void,
  onTemplateInstance?: (
    id: string,
    owners: readonly DraftOwner[],
    path: string,
  ) => void,
  visibleLayout?: (
    id: string,
    path: string,
    owners: readonly DraftOwner[],
  ) => ReadonlySet<number | boolean> | undefined,
): number {
  const legacy = surface.protocolVersion === 'v0.9';
  const options = legacy ? V09_CHILD_REF_OPTIONS : V10_CHILD_REF_OPTIONS;
  const changes = new Map<string, Definition>();
  const ancestors = new Set<string>();
  let instances = 0;
  let model: DataModel | undefined;
  function visit(id: string, path: string, owners: readonly DraftOwner[] = []) {
    // Reject this message before mutation. This is not a session-wide
    // allocation failure: other surfaces and their drafts remain usable.
    if (ancestors.has(id)) throw new ExpansionCycle('ProtocolError');
    if (++instances > maxSurfaceInstances || ancestors.size > MAX_GLOBAL_DEPTH)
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
        visit(value, path, owners);
      } else if (record(value) && typeof value.componentId === 'string') {
        if (typeof value.path !== 'string') {
          visit(value.componentId, path, owners);
          return;
        }
        model ??= candidate();
        const modern = surface.protocolVersion === '1.0';
        const resolved = new DataContext(model, path).resolvePath(value.path);
        const base = modern ? pointer(resolved) : resolved;
        onTemplate?.(base === '/' ? '' : base);
        onTemplateInstance?.(id, owners, base === '/' ? '' : base);
        const rows = model.get<unknown>(base || '/');
        for (const row of templateRows(base, rows, modern))
          visit(
            value.componentId,
            modern ? pointer(row) : row,
            onTemplateInstance
              ? [...owners, { template: id, binding: base || '/', row }]
              : owners,
          );
      }
    }
    let selected = props;
    if (visibleLayout && api.name === 'Tabs' && Array.isArray(props.tabs)) {
      const count = props.tabs.length;
      const choices = visibleLayout(id, path, owners);
      const indices = new Set(
        Array.from(choices ?? [0], (index) =>
          typeof index === 'number' && index < count ? index : 0,
        ),
      );
      selected = {
        ...props,
        tabs: props.tabs.filter((_, index) => indices.has(index)),
      };
    } else if (
      visibleLayout &&
      api.name === 'Modal' &&
      !visibleLayout(id, path, owners)?.has(true)
    ) {
      selected = { ...props, content: undefined };
    }
    forEachChild(selected, extractRefFields(api.schema, options), child);
    ancestors.delete(id);
    finalOrder?.add(id);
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
    if (!finalOrder && (repeated || (changes.size && fields?.size))) {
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
  if (surface.protocolVersion === '1.0') {
    // Consume the private marker before Web Core notifies any listener,
    // including processors installed directly by a host.
    const dispatch = surface.dispatchAction.bind(surface);
    surface.dispatchAction = (payload, id, metadata) => {
      const context = payload?.event?.context ?? payload?.context;
      const button =
        surface.componentsModel.get(id)?.properties.action?.event?.context?.[0]
          ?.args;
      if (
        !draftsFor(model).ready ||
        (context && !currentAction(context, button))
      )
        return Promise.resolve();
      return dispatch(payload, id, metadata);
    };
  }
  const set = model.set.bind(model);
  model.set = (path, value, preserveNull) => {
    const apply = (
      replacement?: unknown,
      remount = false,
      target = path.startsWith('/') ? path : '/' + path,
    ) => {
      if (replacement !== undefined) {
        path = '/';
        value = replacement;
      }
      validateExpansion(
        surface,
        [],
        () => {
          const candidate = new DataModel(
            path === '/' || path === '' ? {} : model.get('/'),
          );
          return candidate.set(path, value, preserveNull);
        },
        undefined,
        (binding) => {
          // Map templates also lose their row identity when replaced through
          // a parent. Editing a field inside a row keeps its button live.
          remount ||=
            binding === target ||
            binding.startsWith(target + '/') ||
            (target.startsWith(binding + '/') &&
              !target.slice(binding.length + 1).includes('/'));
        },
      );
      const updated = set(path, value, preserveNull);
      if (remount) renewButtons(surface.componentsModel.values);
      return updated;
    };
    return surface.protocolVersion === '1.0'
      ? draftsFor(model).write(path, value, preserveNull, apply)
      : apply();
  };
}
