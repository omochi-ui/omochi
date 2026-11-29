import { pointerParts, updateAtPointer } from '@omochi-ui/core/data-model';
import {
  computed,
  getValue,
  MAX_ARRAY_INDEX,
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
    const previous = root;
    root =
      (path === '/' || path === '') && (value === null || value === undefined)
        ? value
        : useModel;
    try {
      return set(path, value, preserveNull);
    } catch (error) {
      root = previous;
      throw error;
    }
  };
}

// JSON replay encodes newly created array gaps as null. Keep Web Core's limit
// when realizing those slots in the live model.
function prepareArrayWrite(array: unknown[], index: number): void {
  if (index > MAX_ARRAY_INDEX)
    throw new RangeError(`Data model array index exceeds ${MAX_ARRAY_INDEX}`);
  if (index > array.length) {
    const start = array.length;
    array.length = index;
    array.fill(null, start);
  }
}

function hasEmptySegment(path: string): boolean {
  return (
    path.startsWith('/') &&
    path !== '/' &&
    (path.endsWith('/') || path.includes('//'))
  );
}

/** Initialize standalone surfaces with the same missing root as the SDK snapshot. */
export function initializeWireModel(model: DataModel): void {
  preserveDataRoot(model);
  model.set('/', undefined);
  // Web Core collapses empty pointer segments when it indexes signals. Resolve
  // these bindings against the root signal so /a/b and /a//b remain distinct.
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
  model.get = <T>(path: string): T =>
    hasEmptySegment(path) ? (read(get('/'), path) as T) : get<T>(path);
  const signals = new Map<string, Signal<unknown>>();
  model.getSignal = <T>(path: string) => {
    if (!hasEmptySegment(path)) return getSignal<T>(path);
    let signal = signals.get(path);
    if (!signal) {
      const root = getSignal('/');
      signal = computed(() => read(getValue(root), path));
      signals.set(path, signal);
    }
    return signal as Signal<T | undefined>;
  };
  model.set = (path, value, preserveNull) =>
    hasEmptySegment(path)
      ? set(
          '/',
          updateAtPointer(
            get('/'),
            path,
            value !== undefined && (value !== null || !!preserveNull),
            value,
            prepareArrayWrite,
          ),
        )
      : set(path, value, preserveNull);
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
      prepareArrayWrite,
    );
    return model.set('/', next);
  };
  try {
    processor.processMessages([message]);
  } finally {
    model.set = set;
  }
}
