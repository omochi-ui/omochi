import {
  assertMessageSurfaceId,
  type ResourceFrame,
} from '@omochi-ui/core/browser';
import { resourceMessages, type ResourceStore } from '../resources.js';
import { JsonlFramer } from './jsonl-framer.js';
import type { Transport } from '../transport.js';
import type { A2UIMessage, JsonObject } from '../types.js';
export class StdioTransport implements Transport {
  private readonly stop = new AbortController();
  resources?: ResourceStore;
  readonly capabilities: ReadonlySet<string>;

  constructor(capabilities: Iterable<string> = []) {
    this.capabilities = new Set(capabilities);
  }

  async send(message: A2UIMessage | ResourceFrame): Promise<void> {
    assertMessageSurfaceId(message);
    await new Promise<void>((resolve, reject) => {
      process.stdout.write(`${JSON.stringify(message)}\n`, (error) =>
        error ? reject(error) : resolve(),
      );
    });
  }

  async *[Symbol.asyncIterator](): AsyncIterator<JsonObject> {
    const stdin = process.stdin;
    let closed = this.stop.signal.aborted;
    let ended = stdin.readableEnded;
    let failure: unknown;
    let wake: (() => void) | undefined;
    let line: string | undefined;
    const framer = new JsonlFramer((value) => {
      line = value;
      return true;
    });
    const takeLine = (): string | undefined => {
      const value = line;
      line = undefined;
      return value;
    };
    const readable = () => {
      wake?.();
    };
    const end = () => {
      ended = true;
      wake?.();
    };
    const error = (value: Error) => {
      failure = value;
      end();
    };
    const close = () => {
      closed = true;
      stdin.off('readable', readable);
      stdin.off('end', end);
      stdin.off('error', error);
      stdin.pause();
      framer.close();
      end();
    };
    this.stop.signal.addEventListener('abort', close, { once: true });
    if (!closed) {
      stdin.on('end', end);
      stdin.on('error', error);
      stdin.on('readable', readable);
    }
    const input = (async function* () {
      try {
        // Pull from the stream's bounded buffer instead of toggling flowing mode:
        // Bun can lose the EOF notification when paused between complete lines.
        while (!closed) {
          const bytes = stdin.read() as Buffer | string | null;
          if (bytes === null) {
            if (ended) break;
            await new Promise<void>((resolve) => {
              wake = resolve;
            });
            continue;
          }
          const current =
            typeof bytes === 'string' ? Buffer.from(bytes) : bytes;
          for (let offset = 0; offset < current.length;) {
            const newline = current.indexOf(0x0a, offset);
            const next = newline === -1 ? current.length : newline + 1;
            if (!framer.write(current.subarray(offset, next))) return;
            const value = takeLine();
            if (value?.trim()) yield JSON.parse(value) as JsonObject;
            offset = next;
          }
        }
        if (failure) throw failure;
        if (closed) return;
        framer.end();
        const value = takeLine();
        if (value?.trim()) yield JSON.parse(value) as JsonObject;
      } finally {
        close();
      }
    })();
    try {
      yield* resourceMessages(
        input,
        (frame) => this.send(frame),
        this.resources,
        this.stop.signal,
      );
    } finally {
      this.stop.signal.removeEventListener('abort', close);
      close();
    }
  }
  stopReceiving(): void {
    this.stop.abort();
  }
}
