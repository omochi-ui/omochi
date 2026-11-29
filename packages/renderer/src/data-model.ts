import { pointerParts, updateAtPointer } from '@omochi-ui/core/data-model';
import {
  computed,
  getValue,
  type A2uiMessage,
  type DataModel,
  type Signal,
} from '@a2ui/web_core/v0_9';
import type { Processor } from './a2ui.js';

const adaptedModels = new WeakSet<DataModel>();
/** Preserve v0.9 missing/null roots through the upstream model's public API. */
export function preserveDataRoot(model: DataModel): void {
  if (adaptedModels.has(model)) return;
  adaptedModels.add(model);
  const useModel = Symbol('use upstream root');
  let root: typeof useModel | null | undefined = useModel;
  const get = model.get.bind(model);
  const set = model.set.bind(model);
  model.get = <T>(path: string): T =>
    root !== useModel
      ? ((path === '/' || path === '' ? root : undefined) as T)
      : get<T>(path);
  model.set = (path, value, preserveNull) => {
    const isRoot = path === '/' || path === '';
    const removes = value === undefined || (value === null && !preserveNull);
    if (!isRoot && root !== useModel && removes)
      return set(path, value, preserveNull);
    const previous = root;
    root = isRoot && (value === null || value === undefined) ? value : useModel;
    try {
      return set(path, value, preserveNull);
    } catch (error) {
      root = previous;
      throw error;
    }
  };
}

/** Web Core collapses empty segments and rejects these literal JSON keys. */
function literalPointer(path: string): string | undefined {
  if (!path || path === '/') return;
  if (
    path.endsWith('/') ||
    path.includes('//') ||
    /(?:^|\/)(?:__proto__|constructor|prototype)(?:\/|$)/.test(path)
  )
    return path.startsWith('/') ? path : `/${path}`;
}

/** Initialize standalone surfaces with the same missing root as the SDK snapshot. */
export function initializeWireModel(model: DataModel): void {
  preserveDataRoot(model);
  model.set('/', undefined);
  // Resolve literal JSON keys against owned data and subscribe via the root.
  const get = model.get.bind(model);
  const getSignal = model.getSignal.bind(model);
  const set = model.set.bind(model);
  const read = (root: unknown, path: string): unknown => {
    for (const key of pointerParts(path)) {
      if (
        !root ||
        typeof root !== 'object' ||
        !Object.prototype.propertyIsEnumerable.call(root, key)
      )
        return undefined;
      root = (root as Record<string, unknown>)[key];
    }
    return root;
  };
  model.get = <T>(path: string): T => {
    const pointer = literalPointer(path);
    return pointer ? (read(get('/'), pointer) as T) : get<T>(path);
  };
  const signals = new Map<string, Signal<unknown>>();
  model.getSignal = <T>(path: string) => {
    const pointer = literalPointer(path);
    if (!pointer) return getSignal<T>(path);
    let signal = signals.get(pointer);
    if (!signal) {
      const root = getSignal('/');
      signal = computed(() => read(getValue(root), pointer));
      signals.set(pointer, signal);
    }
    return signal as Signal<T | undefined>;
  };
  model.set = (path, value, preserveNull) => {
    const pointer = literalPointer(path);
    if (!pointer) return set(path, value, preserveNull);
    const root = get('/');
    const hasValue = value !== undefined && (value !== null || !!preserveNull);
    if (!hasValue && read(root, pointer) === undefined) return model;
    return set('/', updateAtPointer(root, pointer, hasValue, value));
  };
}

/** Validate the original wire message, then commit its edit to the current live root. */
export function applyDataModelUpdate(
  processor: Processor,
  message: Extract<A2uiMessage, { updateDataModel: unknown }>,
): void {
  const model = processor.model.getSurface(
    message.updateDataModel.surfaceId,
  )?.dataModel;
  if (!model) {
    processor.processMessages([message]);
    return;
  }
  const set = model.set;
  // Restore the ordinary setter before publishing to local form subscribers.
  model.set = (path, value) => {
    model.set = set;
    const next = updateAtPointer(
      model.get('/'),
      path,
      Object.hasOwn(message.updateDataModel, 'value'),
      value,
    );
    return model.set('/', next);
  };
  try {
    processor.processMessages([message]);
  } finally {
    model.set = set;
  }
}
