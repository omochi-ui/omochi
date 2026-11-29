import type { A2uiMessage, DataModel } from '@a2ui/web_core/v0_9';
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

/** Apply a wire edit through the processor so validation and error reporting stay intact. */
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
  preserveDataRoot(model);
  const set = model.set;
  // Web Core 0.15 omits preserveNull on v0.9 wire updates. Intercept just
  // this write and restore set before it notifies any local subscribers.
  model.set = (path, value) => {
    model.set = set;
    if (value === undefined) {
      const slash = path.lastIndexOf('/');
      const key = path.slice(slash + 1);
      if (/^(0|[1-9]\d*)$/.test(key)) {
        const parentPath = path.slice(0, slash) || '/';
        const parent = model.get(parentPath);
        const index = Number(key);
        if (Array.isArray(parent) && index < parent.length)
          return model.set(parentPath, parent.toSpliced(index, 1));
      }
    }
    return model.set(path, value, true);
  };
  try {
    processor.processMessages([message]);
  } finally {
    model.set = set;
  }
}
