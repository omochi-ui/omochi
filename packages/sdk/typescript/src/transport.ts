import {
  assertMessageSurfaceId,
  type ResourceFrame,
} from '@omochi-ui/core/browser';
import { type ResourceStore, resourceMessages } from './resources.js';
import type { A2UIMessage, JsonObject } from './types.js';

export interface Transport extends AsyncIterable<JsonObject> {
  resources?: ResourceStore;
  readonly capabilities: ReadonlySet<string>;
  send(message: A2UIMessage | ResourceFrame): Promise<void>;
  /** Optional runtime lifecycle hook. Stop reads and release owned listeners. */
  stopReceiving?(): void | Promise<void>;
}

export interface WebSocketLike extends AsyncIterable<string | Uint8Array> {
  send(data: string): unknown | Promise<unknown>;
}

export class WebSocketTransport implements Transport {
  private readonly stop = new AbortController();
  resources?: ResourceStore;
  readonly capabilities: ReadonlySet<string>;

  constructor(
    private readonly socket: WebSocketLike,
    capabilities: Iterable<string> = [],
  ) {
    this.capabilities = new Set(capabilities);
  }

  async send(message: A2UIMessage | ResourceFrame): Promise<void> {
    assertMessageSurfaceId(message);
    await this.socket.send(JSON.stringify(message));
  }

  async *[Symbol.asyncIterator](): AsyncIterator<JsonObject> {
    const socket = this.socket;
    const input = (async function* () {
      for await (const message of socket) {
        const text =
          typeof message === 'string'
            ? message
            : new TextDecoder().decode(message);
        yield JSON.parse(text) as JsonObject;
      }
    })();
    yield* resourceMessages(
      input,
      (frame) => this.send(frame),
      this.resources,
      this.stop.signal,
    );
  }
  stopReceiving(): void {
    this.stop.abort();
  }
}

export class CallbackTransport implements Transport {
  private readonly stop = new AbortController();
  resources?: ResourceStore;
  readonly capabilities: ReadonlySet<string>;

  constructor(
    private readonly sender: (
      message: A2UIMessage | ResourceFrame,
    ) => Promise<void>,
    private readonly receiver: () => AsyncIterable<JsonObject>,
    capabilities: Iterable<string> = [],
  ) {
    this.capabilities = new Set(capabilities);
  }

  async send(message: A2UIMessage | ResourceFrame): Promise<void> {
    assertMessageSurfaceId(message);
    return this.sender(message);
  }

  [Symbol.asyncIterator](): AsyncIterator<JsonObject> {
    return resourceMessages(
      this.receiver(),
      (frame) => this.send(frame),
      this.resources,
      this.stop.signal,
    )[Symbol.asyncIterator]();
  }
  stopReceiving(): void {
    this.stop.abort();
  }
}
