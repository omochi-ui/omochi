import { A2uiSnapshot as SharedSnapshot, isV1Client } from '@omochi-ui/core';
import type { ReceiveQueue } from '../receive-queue.js';
import type { A2UIMessage, JsonObject } from '../types.js';

export class A2uiSnapshot {
  private readonly snapshot = new SharedSnapshot();

  private readonly generations = new Map<string, symbol>();
  private readonly pending = new WeakMap<object, symbol | undefined>();
  isCurrent(message: object & { action?: unknown }) {
    const id = (message.action as Record<string, unknown> | undefined)
      ?.surfaceId;
    return (
      typeof id === 'string' &&
      this.pending.get(message) === this.generations.get(id)
    );
  }
  apply(message: A2UIMessage, received?: ReceiveQueue<JsonObject>): void {
    const applied = this.snapshot.apply(message);
    if ('createSurface' in applied)
      this.generations.set(applied.createSurface.surfaceId, Symbol());
    if ('deleteSurface' in applied) {
      this.generations.delete(applied.deleteSurface.surfaceId);
      received?.retain((item) => this.isCurrent(item));
    }
  }
  messages(): A2UIMessage[] {
    return this.snapshot.messages() as A2UIMessage[];
  }
  checkClient(value: unknown): boolean {
    if (!value || typeof value !== 'object')
      throw new Error('invalid client frame');
    const frame = value as Record<string, unknown>;
    const payload = (frame.action ?? frame.error) as
      Record<string, unknown> | undefined;
    const id = payload?.surfaceId;
    if (typeof id !== 'string') throw new Error('missing surface ID');
    const version = this.snapshot.version(id);
    if (version && version !== frame.version)
      throw new Error('invalid client frame');
    if (frame.version === '1.0') {
      if (!id || !isV1Client(value, undefined, this.snapshot.catalog(id)))
        throw new Error('invalid client frame');
      if (!version) return false;
      if (
        'action' in value &&
        !this.snapshot.hasComponent(id, value.action.sourceComponentId)
      )
        throw new Error('unknown action source');
    }
    this.pending.set(value, this.generations.get(id));
    return true;
  }
}
