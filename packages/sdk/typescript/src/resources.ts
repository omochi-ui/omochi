import { ReceiveQueue, ReceiveQueueOverflowError } from './receive-queue.js';
import {
  isResourceFrame,
  validResourceRequest,
  RESOURCE_PROTOCOL,
  type ResourceFrame,
} from '@omochi-ui/core/browser';

export interface ResourceStore {
  bytes(data: Uint8Array, mimeType: string): string;
  release(uri: string): void;
  respond(frame: ResourceFrame): ResourceFrame;
  close(): void;
}

/** Immutable, bounded byte resources for browser and server runtimes. */
export class ResourceRegistry implements ResourceStore {
  private entries = new Map<string, { data: Uint8Array; mime: string }>();
  private total = 0;
  private closed = false;
  constructor(
    readonly maxFileBytes = 1024 ** 3,
    readonly maxTotalBytes = 4 * 1024 ** 3,
  ) {}
  bytes(data: Uint8Array, mime: string): string {
    if (this.closed) throw new Error('resource registry closed');
    if (!/^(image|audio|video)\/[a-zA-Z0-9.+-]+$/.test(mime))
      throw new Error('explicit media MIME type required');
    if (
      data.byteLength > this.maxFileBytes ||
      this.total + data.byteLength > this.maxTotalBytes
    )
      throw new Error('resource storage limit exceeded');
    const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
      byte.toString(16).padStart(2, '0'),
    ).join('');
    this.entries.set(id, { data: new Uint8Array(data), mime });
    this.total += data.byteLength;
    return `omochi://resources/${id}`;
  }
  release(uri: string): void {
    const id = /^omochi:\/\/resources\/([a-f0-9]{32})$/.exec(uri)?.[1];
    const entry = id ? this.entries.get(id) : undefined;
    if (entry && id) {
      this.total -= entry.data.byteLength;
      this.entries.delete(id);
    }
  }
  close(): void {
    this.entries.clear();
    this.total = 0;
    this.closed = true;
  }
  respond(frame: ResourceFrame): ResourceFrame {
    const response: ResourceFrame = {
      omochi: RESOURCE_PROTOCOL,
      kind: 'response',
      id: frame.id,
      status: 200,
    };
    if (!validResourceRequest(frame)) return { ...response, status: 400 };
    const entry = this.entries.get(String(frame.resource));
    if (!entry) return { ...response, status: 404 };
    if (frame.op === 'stat')
      return {
        ...response,
        size: entry.data.byteLength,
        mime: entry.mime,
        etag: `"${frame.resource}"`,
      };
    const offset = Number(frame.offset),
      length = Number(frame.length);
    if (offset + length > entry.data.byteLength)
      return { ...response, status: 416 };
    return {
      ...response,
      data: btoa(
        String.fromCharCode(...entry.data.subarray(offset, offset + length)),
      ),
    };
  }
}
/** Keep reading while an action executes, serving resource RPC independently. */
export async function* resourceMessages<T>(
  input: AsyncIterable<T>,
  send: (frame: ResourceFrame) => Promise<void>,
  registry?: ResourceStore,
  signal?: AbortSignal,
): AsyncIterable<T> {
  const queue = new ReceiveQueue<T>();
  let done = false;
  let stopped = false;
  let failure: unknown;
  let wake: (() => void) | undefined;
  const source = input[Symbol.asyncIterator]();
  let sourceClosed = false;
  const closeSource = async () => {
    if (sourceClosed) return;
    sourceClosed = true;
    try {
      await source.return?.();
    } catch {
      /* Cleanup must not mask the receive or handler failure. */
    }
  };
  const stop = () => {
    stopped = true;
    done = true;
    queue.clear();
    wake?.();
    void closeSource();
  };
  signal?.addEventListener('abort', stop, { once: true });
  if (signal?.aborted) stop();
  const pump = (async () => {
    try {
      while (!stopped) {
        const result = await source.next();
        if (result.done) {
          sourceClosed = true;
          break;
        }
        if (stopped) break;
        const value = result.value;
        if (registry && isResourceFrame(value)) {
          if (value.kind === 'request') await send(registry.respond(value));
        } else {
          try {
            queue.push(value);
          } catch (error) {
            if (error instanceof ReceiveQueueOverflowError) {
              // Discard queued actions as soon as the receive limit is exceeded.
              failure = error;
              queue.clear();
              done = true;
              wake?.();
            }
            throw error;
          }
          wake?.();
        }
      }
    } catch (error) {
      failure ??= error;
    } finally {
      void closeSource();
      done = true;
      wake?.();
    }
  })();
  try {
    while (!done || queue.length) {
      if (queue.length) yield queue.shift()!;
      else
        await new Promise<void>((resolve) => {
          wake = resolve;
        });
    }
    if (failure) throw failure;
  } finally {
    signal?.removeEventListener('abort', stop);
    stopped = true;
    queue.clear();
    // Request cleanup even if next() is blocked. Neither it nor return() is
    // guaranteed to settle, and outer transport cleanup may be needed to unblock it.
    void closeSource();
    void pump;
  }
}
