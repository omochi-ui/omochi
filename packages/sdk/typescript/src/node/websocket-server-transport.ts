import {
  isResourceFrame,
  ResourceError,
  resourceHello,
  resourceOriginAllowed,
  serveResources,
  type ResourceFrame,
} from '@omochi-ui/core';
import { type ResourceStore } from '../resources.js';
import { createServer, type Server } from 'node:http';

import { A2uiClientMessageSchema } from '@a2ui/web_core/v0_9';
import { WebSocket, WebSocketServer } from 'ws';

import { ReceiveQueue, ReceiveQueueOverflowError } from '../receive-queue.js';
import type { Transport } from '../transport.js';
import type { A2UIMessage, JsonObject } from '../types.js';
import { A2uiSnapshot } from './snapshot.js';
import { encodeReplay, OutboundWriter } from './outbound-writer.js';

export interface WebSocketServerTransportOptions {
  port: number;
  host?: string;
  path?: string;
  capabilities?: Iterable<string>;
}

interface PendingReceive {
  resolve(result: IteratorResult<JsonObject>): void;
  reject(error: unknown): void;
}

function closeSocket(socket: WebSocket, code: number, reason: string): void {
  if (
    socket.readyState !== WebSocket.OPEN &&
    socket.readyState !== WebSocket.CONNECTING
  )
    return;
  let safeReason = '';
  for (const character of reason) {
    if (Buffer.byteLength(safeReason + character) > 123) break;
    safeReason += character;
  }
  socket.close(code, safeReason);
}

function displayHost(host: string): string {
  return host.includes(':') && !host.startsWith('[') ? `[${host}]` : host;
}

export class WebSocketServerTransport implements Transport {
  resources?: ResourceStore;
  readonly capabilities: ReadonlySet<string>;
  readonly ready: Promise<void>;

  private readonly host: string;
  private readonly path: string;
  private readonly httpServer: Server;
  private readonly webSocketServer = new WebSocketServer({ noServer: true });
  private readonly clients = new Set<WebSocket>();
  private readonly outbound = new WeakMap<WebSocket, OutboundWriter>();
  private readonly fences = new WeakMap<WebSocket, (epoch: number) => void>();
  private readonly snapshot = new A2uiSnapshot();
  private readonly received = new ReceiveQueue<JsonObject>();
  private readonly waiting: PendingReceive[] = [];
  private closed = false;
  private receiveError: unknown = null;
  private closePromise: Promise<void> | null = null;
  private resolvedUrl: string | null = null;

  constructor(options: WebSocketServerTransportOptions) {
    if (
      !Number.isInteger(options.port) ||
      options.port < 0 ||
      options.port > 65535
    ) {
      throw new RangeError('port must be an integer between 0 and 65535');
    }
    this.host = options.host ?? '127.0.0.1';
    this.path = options.path ?? '/ws';
    if (!this.path.startsWith('/'))
      throw new TypeError('path must start with /');
    this.capabilities = new Set(options.capabilities ?? []);
    this.httpServer = createServer((request, response) => {
      if (
        serveResources(request, response, async (route, query) => {
          if (route !== '_')
            throw new ResourceError(404, 'unknown resource route');
          const result = this.resources?.respond({
            omochi: 'resources/1',
            kind: 'request',
            id: 'http',
            ...query,
          });
          if (!result || result.status !== 200)
            throw new ResourceError(
              Number(result?.status ?? 503),
              'resource unavailable',
            );
          return result;
        })
      )
        return;
      response.writeHead(404).end('Not found');
    });

    this.httpServer.on('upgrade', (request, socket, head) => {
      let pathname: string;
      try {
        pathname = new URL(request.url ?? '/', 'http://localhost').pathname;
      } catch {
        socket.end(
          'HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n',
        );
        return;
      }
      if (this.closed || pathname !== this.path) {
        socket.destroy();
        return;
      }
      // WebSocket upgrades bypass CORS; enforce the HTTP resource policy here too.
      if (!resourceOriginAllowed(request)) {
        socket.end(
          'HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n',
        );
        return;
      }
      this.webSocketServer.handleUpgrade(request, socket, head, (webSocket) => {
        this.webSocketServer.emit('connection', webSocket, request);
      });
    });
    this.webSocketServer.on('connection', (socket) => this.accept(socket));

    this.ready = new Promise<void>((resolve, reject) => {
      const onError = (error: Error) => {
        this.receiveError = error;
        this.flushReceivers();
        reject(error);
      };
      this.httpServer.once('error', onError);
      this.httpServer.listen(options.port, this.host, () => {
        this.httpServer.off('error', onError);
        const address = this.httpServer.address();
        if (!address || typeof address === 'string') {
          const error = new Error('failed to resolve WebSocket server address');
          this.receiveError = error;
          this.flushReceivers();
          reject(error);
          return;
        }
        this.resolvedUrl = `ws://${displayHost(this.host)}:${address.port}${this.path}`;
        resolve();
      });
    });
  }

  get url(): string | null {
    return this.resolvedUrl;
  }

  async send(message: A2UIMessage | ResourceFrame): Promise<void> {
    const before = this.snapshot.deletionEpoch;
    if (!isResourceFrame(message)) {
      this.snapshot.apply(message, this.received);
    }
    const epoch = this.snapshot.deletionEpoch;
    const encoded = JSON.stringify(message);
    for (const client of this.clients) {
      if (client.readyState === WebSocket.OPEN)
        this.outbound.get(client)?.send(
          encoded,
          epoch === before
            ? undefined
            : () => {
                // The peer's pong is ordered after clicks already in flight when
                // this deletion arrived. Do not infer delivery from send() alone.
                this.fences.get(client)?.(epoch);
              },
        );
    }
  }

  async *[Symbol.asyncIterator](): AsyncIterator<JsonObject> {
    await this.ready;
    while (true) {
      const result = await this.nextMessage();
      if (result.done) return;
      if (this.snapshot.isCurrent(result.value)) yield result.value;
    }
  }

  stopReceiving(): Promise<void> {
    return this.close();
  }

  close(): Promise<void> {
    if (this.closePromise) return this.closePromise;
    this.closed = true;
    this.received.clear();
    this.flushReceivers();
    this.closePromise = (async () => {
      // A pending listen can still succeed even while server.listening is false.
      await this.ready.catch(() => {});
      for (const client of this.clients) {
        this.outbound.get(client)?.close();
        closeSocket(client, 1001, 'server shutting down');
      }
      await Promise.all([
        new Promise<void>((resolve) =>
          this.webSocketServer.close(() => resolve()),
        ),
        new Promise<void>((resolve) => {
          if (!this.httpServer.listening) {
            resolve();
            return;
          }
          this.httpServer.close(() => resolve());
        }),
      ]);
    })();
    return this.closePromise;
  }

  private accept(socket: WebSocket): void {
    if (this.closed) {
      socket.terminate();
      return;
    }
    this.clients.add(socket);
    const disconnect = () => {
      this.clients.delete(socket);
      this.outbound.get(socket)?.close();
      socket.terminate();
    };
    socket.on('close', () => {
      this.clients.delete(socket);
      this.outbound.get(socket)?.close();
    });
    socket.on('error', disconnect);
    // A fresh connection cannot have callbacks from before its frozen replay.
    const prefix = crypto.randomUUID() + '/';
    let acknowledged = this.snapshot.deletionEpoch;
    let sent = acknowledged;
    this.fences.set(socket, (epoch) => {
      if (socket.readyState !== WebSocket.OPEN) return;
      sent = epoch;
      try {
        socket.ping(prefix + epoch);
      } catch {
        disconnect();
      }
    });
    socket.on('pong', (data) => {
      const token = data.toString();
      if (!token.startsWith(prefix)) return;
      const epoch = Number(token.slice(prefix.length));
      if (Number.isSafeInteger(epoch) && epoch > acknowledged && epoch <= sent)
        acknowledged = epoch;
    });
    const outbound = new OutboundWriter((text, complete) => {
      socket.send(text, complete);
    }, disconnect);
    this.outbound.set(socket, outbound);
    outbound.start(
      encodeReplay(
        this.snapshot.messages(),
        this.resources ? resourceHello() : undefined,
        '',
      ),
    );
    socket.on('message', (data, isBinary) => {
      if (this.closed || !this.clients.has(socket)) return;
      if (isBinary) {
        closeSocket(socket, 1003, 'expected a text JSON message');
        return;
      }
      try {
        const value: unknown = JSON.parse(data.toString());
        if (this.resources && isResourceFrame(value)) {
          if (value.kind === 'request')
            outbound.send(JSON.stringify(this.resources.respond(value)));
          return;
        }
        if (!this.snapshot.checkClient(value, acknowledged)) return;
        const message = value as JsonObject;
        if (message.version !== '1.0') {
          const parsed = A2uiClientMessageSchema.safeParse(value);
          if (
            !parsed.success ||
            parsed.data.version !== 'v0.9' ||
            ('error' in message &&
              ('action' in message ||
                !('error' in parsed.data) ||
                !('code' in parsed.data.error)))
          )
            throw new Error('invalid client frame');
        }
        if ('error' in message) return;
        // Never dispatch legacy commands from client extensions.
        delete message.type;
        this.enqueue(message);
      } catch (error) {
        if (error instanceof ReceiveQueueOverflowError) {
          this.failReceive(error);
          return;
        }
        const detail = error instanceof Error ? error.message : String(error);
        closeSocket(socket, 1007, `invalid JSON: ${detail}`);
      }
    });
  }

  private enqueue(message: JsonObject): void {
    const waiter = this.waiting.shift();
    if (waiter) waiter.resolve({ value: message, done: false });
    else this.received.push(message);
  }

  private failReceive(error: ReceiveQueueOverflowError): void {
    this.receiveError = error;
    // Abort immediately: queued actions must not run after an action was lost.
    for (const client of this.clients) client.terminate();
    void this.close().catch(() => {});
  }

  private nextMessage(): Promise<IteratorResult<JsonObject>> {
    const message = this.received.shift();
    if (message) return Promise.resolve({ value: message, done: false });
    if (this.receiveError) return Promise.reject(this.receiveError);
    if (this.closed) return Promise.resolve({ value: undefined, done: true });
    return new Promise((resolve, reject) =>
      this.waiting.push({ resolve, reject }),
    );
  }

  private flushReceivers(): void {
    for (const waiter of this.waiting.splice(0)) {
      if (this.receiveError) waiter.reject(this.receiveError);
      else waiter.resolve({ value: undefined, done: true });
    }
  }
}
