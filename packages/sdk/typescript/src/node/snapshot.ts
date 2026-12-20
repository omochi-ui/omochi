import { A2uiSnapshot as SharedSnapshot, isV1Client } from '@omochi-ui/core';
import type { ReceiveQueue } from '../receive-queue.js';
import type { A2UIMessage, JsonObject } from '../types.js';

export class A2uiSnapshot {
  private readonly snapshot = new SharedSnapshot();

  private readonly generations = new Map<string, number>();
  private readonly pending = new WeakMap<object, number | undefined>();
  private epoch = 0;

  get deletionEpoch(): number {
    return this.epoch;
  }
  isCurrent(message: object & { action?: unknown }) {
    const id = (message.action as Record<string, unknown> | undefined)
      ?.surfaceId;
    return (
      typeof id === 'string' &&
      this.pending.get(message) === this.generations.get(id)
    );
  }
  apply(
    message: A2UIMessage,
    received?: ReceiveQueue<JsonObject>,
  ): ReturnType<SharedSnapshot['apply']> {
    const applied = this.snapshot.apply(message);
    if ('createSurface' in applied)
      this.generations.set(applied.createSurface.surfaceId, this.epoch);
    if ('deleteSurface' in applied) {
      if (this.generations.delete(applied.deleteSurface.surfaceId))
        this.epoch++;
      received?.retain((item) => this.isCurrent(item));
    }
    return applied;
  }
  messages(): A2UIMessage[] {
    return this.snapshot.messages() as A2UIMessage[];
  }
  checkClient(value: unknown, acknowledged = this.epoch): boolean {
    if (!value || typeof value !== 'object')
      throw new Error('invalid client frame');
    const frame = value as Record<string, unknown>;
    const payload = (frame.action ?? frame.error) as
      Record<string, unknown> | undefined;
    const id = payload?.surfaceId;
    if (typeof id !== 'string') throw new Error('missing surface ID');
    const generation = this.generations.get(id);
    const stale = generation !== undefined && generation > acknowledged;
    if (stale && frame.version === '1.0') {
      // Validate stale frames without consulting the replacement catalog.
      if (!isV1Client(value)) throw new Error('invalid client frame');
      return false;
    }
    const version = this.snapshot.version(id);
    if (version && version !== frame.version)
      throw new Error('invalid client frame');
    if (frame.version === '1.0') {
      if (
        (!id && !('error' in frame)) ||
        !isV1Client(value, undefined, this.snapshot.catalog(id))
      )
        throw new Error('invalid client frame');
      if (!version) return false;
      if (
        'action' in value &&
        !this.snapshot.hasComponent(id, value.action.sourceComponentId)
      )
        throw new Error('unknown action source');
    }
    if (stale) return false;
    this.pending.set(value, generation);
    return true;
  }
}
