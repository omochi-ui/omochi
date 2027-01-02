import { BASIC_V1 } from './v1.js';
import { Schema } from './schema.js';
import { A2uiClientErrorSchema } from '@a2ui/web_core/v0_9';
import { encodeInput, type InputExpr } from './expression.js';
import { resourceHello, isV1Client } from '@omochi-ui/core/browser';
import { ResourceRegistry, type ResourceStore } from './resources.js';
import { UI } from './builder.js';
import {
  BASIC_CATALOG,
  type BasicComponentMap,
  type CatalogDefinition,
  type ComponentMap,
} from './catalog.js';
import {
  assertDeclarationSurfaceId,
  DeclarationError,
  ProtocolError,
} from './errors.js';
import { Reconciler } from './reconcile.js';
import { type Transport } from './transport.js';
import type {
  A2UIMessage,
  WireVersion,
  ActionCall,
  ActionContext,
  ActionHandler,
  Declaration,
  JsonObject,
  JsonValue,
} from './types.js';

class InputValidationError extends ProtocolError {}

type ActionSource = { surfaceId: string; sourceComponentId: string };

type RegisteredAction<State> = (
  input: JsonValue,
  context: ActionContext<State>,
) => unknown | Promise<unknown>;
type View<State, Components extends ComponentMap> = (
  ui: UI<Components>,
  state: State,
) => void;

export class Action<Input = JsonValue> {
  constructor(readonly name: string) {}
  call(input: InputExpr<Input>): ActionCall {
    return Object.freeze({ action: this.name, input: encodeInput(input) });
  }
}

export class App<State, Components extends ComponentMap = BasicComponentMap> {
  private readonly views = new Map<string, View<State, Components>>();
  private readonly actions = new Map<string, RegisteredAction<State>>();
  private built = false;
  constructor(
    readonly state: State,
    readonly catalog: CatalogDefinition<Components> = BASIC_CATALOG as CatalogDefinition<Components>,
    readonly resources: ResourceStore = new ResourceRegistry(),
    readonly version: WireVersion = 'v0.9',
  ) {}
  surface(surfaceId: string, view: View<State, Components>): this {
    if (this.built) throw new DeclarationError('app is already built');
    assertDeclarationSurfaceId(surfaceId);
    if (this.views.has(surfaceId))
      throw new DeclarationError(
        `surface already registered: ${JSON.stringify(surfaceId)}`,
      );
    this.views.set(surfaceId, view);
    return this;
  }
  action<Input>(
    name: string,
    schema: Schema<Input>,
    handler: ActionHandler<Input, State>,
  ): Action<Input> {
    if (this.built) throw new DeclarationError('app is already built');
    if (this.actions.has(name))
      throw new DeclarationError(
        `action already registered: ${JSON.stringify(name)}`,
      );
    this.actions.set(name, (input, context) => {
      let parsed: Input;
      try {
        parsed = schema.parse(input);
      } catch (error) {
        if (error instanceof ProtocolError)
          throw new InputValidationError(error.message);
        throw error;
      }
      return handler(parsed, context);
    });
    return new Action<Input>(name);
  }
  build(): Runtime<State, Components> {
    if (this.built) throw new DeclarationError('app is already built');
    this.built = true;
    return new Runtime(
      this.state,
      this.catalog,
      this.views,
      this.actions,
      this.resources,
      this.version,
    );
  }
  async start(transport: Transport): Promise<void> {
    await this.build().start(transport);
  }
}

export class Runtime<
  State,
  Components extends ComponentMap = BasicComponentMap,
> {
  private reconciler: Reconciler;
  private transport: Transport | null = null;
  private queue: Promise<unknown> = Promise.resolve();
  // A2UI retains sent definitions until the entire surface is deleted.
  private readonly published = new Map<string, Set<string>>();
  private revision = 0;
  private started = false;
  private closed = false;
  private shutdownPromise: Promise<void> | null = null;
  private readonly stop = new AbortController();
  private readyResolve!: () => void;
  private closedResolve!: () => void;
  private readonly readyPromise = new Promise<void>((resolve) => {
    this.readyResolve = resolve;
  });
  private readonly closedPromise = new Promise<void>((resolve) => {
    this.closedResolve = resolve;
  });
  private readonly tasks = new Set<Promise<unknown>>();
  private readonly taskControllers = new Set<AbortController>();
  private pendingUpdates: Array<{
    mutator: (state: State) => void | Promise<void>;
    resolve: (messages: A2UIMessage[]) => void;
    reject: (error: unknown) => void;
  }> = [];
  private updateScheduled = false;
  constructor(
    private readonly state: State,
    private readonly catalog: CatalogDefinition<Components>,
    private readonly views: Map<string, View<State, Components>>,
    private readonly actions: Map<string, RegisteredAction<State>>,
    readonly resources: ResourceStore = new ResourceRegistry(),
    readonly version: WireVersion = 'v0.9',
  ) {
    this.reconciler = new Reconciler([], version);
  }
  get appRevision(): number {
    return this.revision;
  }
  declaration(surfaceId: string): Declaration {
    const view = this.views.get(surfaceId);
    if (!view)
      throw new DeclarationError(
        `unknown surface: ${JSON.stringify(surfaceId)}`,
      );
    const ui = new UI(surfaceId, this.catalog);
    view(ui, this.state);
    return ui.build();
  }
  render(surfaceId = 'main'): A2UIMessage[] {
    return this.reconciler.render(
      this.declaration(surfaceId),
      this.catalog.wireSites,
    );
  }
  surface(surfaceId = 'main'): A2UIMessage[] {
    return new Reconciler(this.reconciler.capabilities, this.version).render(
      this.declaration(surfaceId),
      this.catalog.wireSites,
    );
  }
  private enqueue<T>(work: () => Promise<T>): Promise<T> {
    const current = this.queue.then(work, work);
    this.queue = current.then(
      () => undefined,
      () => undefined,
    );
    return current;
  }
  private async renderAllAndSend(): Promise<A2UIMessage[]> {
    const all: A2UIMessage[] = [];
    for (const surfaceId of this.views.keys()) {
      const messages = this.render(surfaceId);
      all.push(...messages);
      if (this.transport)
        for (const message of messages) {
          await this.transport.send(message);
          if (message.version !== '1.0') continue;
          if ('createSurface' in message)
            this.published.set(surfaceId, new Set());
          if ('deleteSurface' in message) this.published.delete(surfaceId);
          const update = message.updateComponents as
            { components: { id: string }[] } | undefined;
          for (const { id } of update?.components ?? [])
            this.published.get(surfaceId)?.add(id);
        }
    }
    return all;
  }
  async update(
    mutator: (state: State) => void | Promise<void>,
  ): Promise<A2UIMessage[]> {
    return new Promise<A2UIMessage[]>((resolve, reject) => {
      this.pendingUpdates.push({ mutator, resolve, reject });
      if (this.updateScheduled) return;
      this.updateScheduled = true;
      queueMicrotask(() => {
        void this.enqueue(async () => {
          const batch = this.pendingUpdates.splice(0);
          this.updateScheduled = false;
          try {
            for (const item of batch) {
              await item.mutator(this.state);
              this.revision++;
            }
            const messages = await this.renderAllAndSend();
            for (const item of batch) item.resolve(messages);
          } catch (error) {
            for (const item of batch) item.reject(error);
          }
        });
      });
    });
  }
  async invoke(name: string, input: JsonValue): Promise<A2UIMessage[]> {
    return this.invokeChecked(name, input);
  }

  private async invokeChecked(
    name: string,
    input: JsonValue,
    source?: ActionSource,
    received = false,
  ): Promise<A2UIMessage[]> {
    return this.enqueue(async () => {
      if (source) {
        const { surfaceId, sourceComponentId } = source;
        let exists = this.reconciler.matchesAction(
          surfaceId,
          sourceComponentId,
          name,
        );
        if (exists === undefined) {
          // Before the first render, inspect the view without consuming its initial diff.
          const preview = new Reconciler(
            this.reconciler.capabilities,
            this.version,
          );
          preview.render(this.declaration(surfaceId), this.catalog.wireSites);
          exists = preview.matchesAction(surfaceId, sourceComponentId, name);
        }
        if (!exists) {
          if (received && this.published.get(surfaceId)?.has(sourceComponentId))
            return [];
          throw new ProtocolError('unknown action source');
        }
      }
      const action = this.actions.get(name);
      if (!action)
        throw new ProtocolError(`unknown action: ${JSON.stringify(name)}`);
      const messages: A2UIMessage[] = [];
      let updates: Promise<void> = Promise.resolve();
      let active = true;
      const context: ActionContext<State> = {
        update: (mutator) => {
          if (!active)
            return Promise.reject(
              new DeclarationError('action has already completed'),
            );
          // Use an action-local queue: entering the Runtime queue again would deadlock.
          const current = updates.then(async () => {
            await mutator(this.state);
            this.revision++;
            messages.push(...(await this.renderAllAndSend()));
          });
          updates = current.then(
            () => undefined,
            () => undefined,
          );
          return current;
        },
      };
      try {
        await action(structuredClone(input), context);
      } finally {
        active = false;
        await updates;
      }
      return messages;
    });
  }
  async handle(message: JsonObject): Promise<A2UIMessage[]> {
    return this.handleChecked(message, false);
  }
  private async handleChecked(
    message: JsonObject,
    received: boolean,
  ): Promise<A2UIMessage[]> {
    if ('version' in message && message.version !== this.version)
      throw new ProtocolError('A2UI version mismatch');
    let source: ActionSource | undefined;
    if (message.version === '1.0') {
      const frame: unknown = message;
      if (
        !isV1Client(
          frame,
          this.views,
          this.catalog.id === BASIC_CATALOG.id ? BASIC_V1 : this.catalog.id,
        )
      )
        throw new ProtocolError('invalid A2UI 1.0 client message');
      if ('error' in frame) return [];
      const { surfaceId, sourceComponentId } = frame.action;
      source = { surfaceId, sourceComponentId };
    }
    if (message.type === 'getSurface') {
      if (typeof message.surface !== 'string')
        throw new ProtocolError('getSurface must contain string surface');
      return this.surface(message.surface);
    }
    if (message.type === 'invoke') {
      if (typeof message.action !== 'string')
        throw new ProtocolError('invoke must contain string action');
      return this.invoke(message.action, message.input ?? null);
    }
    if ('error' in message) {
      const error = objectValue(message.error);
      if (
        message.version !== 'v0.9' ||
        'action' in message ||
        !error ||
        !('code' in error) ||
        !A2uiClientErrorSchema.safeParse(error).success
      )
        throw new ProtocolError('invalid client error report');
      // Client reports describe renderer failures; they do not invoke an action.
      return [];
    }
    const payload = objectValue(message.action);
    if (
      !payload ||
      message.version !== this.version ||
      typeof payload.surfaceId !== 'string' ||
      !this.views.has(payload.surfaceId)
    )
      throw new ProtocolError('invalid action surface or version');
    if (typeof payload.name !== 'string')
      throw new ProtocolError('action must contain string name');
    const context = objectValue(payload.context) ?? {};
    return this.invokeChecked(
      payload.name,
      Object.hasOwn(context, 'input')
        ? (context.input ?? null)
        : (payload.input ?? null),
      source,
      received,
    );
  }
  dispatch(message: JsonObject): Promise<A2UIMessage[]> {
    return this.handle(message);
  }
  ready(): Promise<void> {
    return this.readyPromise;
  }
  spawn(
    task: Promise<unknown> | ((signal: AbortSignal) => Promise<unknown>),
  ): void {
    const controller = new AbortController();
    this.taskControllers.add(controller);
    let running: Promise<unknown>;
    try {
      running = typeof task === 'function' ? task(controller.signal) : task;
    } catch (error) {
      this.taskControllers.delete(controller);
      throw error;
    }
    this.tasks.add(running);
    const cleanup = () => {
      this.tasks.delete(running);
      this.taskControllers.delete(controller);
    };
    void running.then(cleanup, cleanup);
  }
  /** Request shutdown without waiting for cleanup, including on the first call.
   * Spawned tasks may await this request; external callers use waitClosed() for completion.
   */
  shutdown(): Promise<void> {
    if (this.closed) return Promise.resolve();
    this.closed = true;
    this.stop.abort();
    for (const controller of this.taskControllers) controller.abort();
    this.shutdownPromise = (async () => {
      try {
        await this.transport?.stopReceiving?.();
      } finally {
        await Promise.allSettled(this.tasks);
        this.resources.close();
      }
    })();
    // Observe detached cleanup failures until start() or waitClosed() reports them.
    void this.shutdownPromise.then(this.closedResolve, this.closedResolve);
    return Promise.resolve();
  }
  /** Wait for task and resource cleanup, rejecting on cleanup failure.
   * Call outside spawned tasks: completion includes those tasks finishing.
   */
  async waitClosed(): Promise<void> {
    await this.closedPromise;
    await this.shutdownPromise;
  }
  async start(transport: Transport): Promise<void> {
    if (this.started)
      throw new DeclarationError('runtime has already been started');
    if (this.closed)
      throw new DeclarationError('runtime has already been shut down');
    this.started = true;
    let failed = false;
    try {
      await this.enqueue(async () => {
        this.transport = transport;
        this.reconciler = new Reconciler(transport.capabilities, this.version);
        transport.resources = this.resources;
        await transport.send(resourceHello());
        await this.renderAllAndSend();
      });
      this.readyResolve();
      const source = transport[Symbol.asyncIterator]();
      let exhausted = false;
      try {
        while (!this.closed) {
          // A custom transport may have an indefinitely pending next(). Shutdown
          // stops admission without taking ownership of the caller's connection.
          const result = await nextUntilStopped(source, this.stop.signal);
          if (this.closed || !result) break;
          if (result.done) {
            exhausted = true;
            break;
          }
          const message = result.value;
          let responses: A2UIMessage[];
          try {
            responses = await this.handleChecked(message, true);
          } catch (error) {
            if (error instanceof InputValidationError) continue;
            throw error;
          }
          if (message.type === 'getSurface')
            for (const response of responses) await transport.send(response);
        }
      } finally {
        // Async generators can queue return() behind a blocked next(). Request
        // cleanup, but do not make start depend on caller-owned I/O settling.
        if (!exhausted)
          void Promise.resolve()
            .then(() => source.return?.())
            .catch(() => {});
      }
    } catch (error) {
      failed = true;
      throw error;
    } finally {
      void this.shutdown();
      const closing = this.waitClosed();
      if (failed) await closing.catch(() => {});
      else await closing;
    }
  }
}

function objectValue(value: JsonValue | undefined): JsonObject | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
    ? value
    : null;
}

function nextUntilStopped<T>(
  source: AsyncIterator<T>,
  signal: AbortSignal,
): Promise<IteratorResult<T> | null> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) {
      resolve(null);
      return;
    }
    const stop = () => resolve(null);
    signal.addEventListener('abort', stop, { once: true });
    const cleanup = () => signal.removeEventListener('abort', stop);
    Promise.resolve()
      .then(() => source.next())
      .then(
        (result) => {
          cleanup();
          resolve(result);
        },
        (error) => {
          cleanup();
          reject(error);
        },
      );
  });
}
