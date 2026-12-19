import { isV1Client } from './client-frame.js';
/**
 * A2UI 1.0 carries no service envelope, so every aggregation layer namespaces surface
 * ids as `<channelId>/<surfaceId>` on the way out and strips the prefix on the way back.
 *
 * A gateway namespaces by service id. A hub receives an already-namespaced stream and
 * re-namespaces it by `<nodeId>~<serviceId>`, which is what keeps two machines running
 * the same service from colliding.
 */
import {
  isValidChannelId,
  isValidSurfaceId,
  joinRouteId,
} from './service-id.js';

import { SERVER_SURFACE_KEYS } from './surface-message.js';

/**
 * Surface id carriers in A2UI 1.0 client messages. `A2uiClientMessageSchema` is
 * `{version} & ({action} | {error})` and both error variants carry a surfaceId too.
 */
const CLIENT_SURFACE_KEYS = ['action', 'error'] as const;

export function joinSurfaceId(channelId: string, surfaceId: string): string {
  return `${channelId}/${surfaceId}`;
}

export function splitSurfaceId(
  prefixed: string,
): { channelId: string; surfaceId: string } | null {
  const separator = prefixed.indexOf('/');
  if (separator <= 0 || separator === prefixed.length - 1) return null;
  const channelId = prefixed.slice(0, separator);
  if (
    !isValidChannelId(channelId) ||
    !isValidSurfaceId(prefixed.slice(separator + 1))
  )
    return null;
  return { channelId, surfaceId: prefixed.slice(separator + 1) };
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** Namespaces the surface id of one backend message before it reaches a renderer. */
export function prefixServerMessage(
  channelId: string,
  message: unknown,
): unknown {
  const record = asRecord(message);
  if (!record) return message;
  for (const key of SERVER_SURFACE_KEYS) {
    const body = asRecord((record as Record<string, unknown>)[key]);
    if (!body || typeof body.surfaceId !== 'string') continue;
    return {
      ...record,
      [key]: { ...body, surfaceId: joinSurfaceId(channelId, body.surfaceId) },
    };
  }
  return message;
}

/**
 * Widens an already-namespaced server message from a gateway's channel to a hub's.
 *
 * Returns null when the message carries a surface id the gateway failed to namespace:
 * forwarding it would let one node's surface collide with another's.
 */
export function readdressServerMessage(
  nodeId: string,
  message: unknown,
): unknown | null {
  const record = asRecord(message);
  if (!record) return message;
  for (const key of SERVER_SURFACE_KEYS) {
    const body = asRecord((record as Record<string, unknown>)[key]);
    if (!body || typeof body.surfaceId !== 'string') continue;
    const split = splitSurfaceId(body.surfaceId);
    if (!split) return null;
    const surfaceId = joinSurfaceId(
      joinRouteId(nodeId, split.channelId),
      split.surfaceId,
    );
    return { ...record, [key]: { ...body, surfaceId } };
  }
  return message;
}

export interface RoutedClientMessage {
  channelId: string;
  message: Record<string, unknown>;
}

/** Resolves the target channel and rewrites the message into that backend's namespace. */
export function routeClientMessage(
  message: unknown,
): RoutedClientMessage | null {
  const record = asRecord(message);
  if (!record || !isV1Client(record)) return null;
  for (const key of CLIENT_SURFACE_KEYS) {
    const body = asRecord((record as Record<string, unknown>)[key]);
    if (!body || typeof body.surfaceId !== 'string') continue;
    const split = splitSurfaceId(body.surfaceId);
    if (!split) return null;
    const routed: Record<string, unknown> = {
      ...record,
      [key]: { ...body, surfaceId: split.surfaceId },
    };
    return { channelId: split.channelId, message: routed };
  }
  return null;
}

/**
 * The inverse of `routeClientMessage`, for a hub handing one gateway a message that the
 * gateway will route again under its own bare service ids.
 */
export function prefixClientMessage(
  channelId: string,
  message: Record<string, unknown>,
): Record<string, unknown> {
  if (!isV1Client(message)) throw new Error('invalid client message');
  for (const key of CLIENT_SURFACE_KEYS) {
    const body = asRecord((message as Record<string, unknown>)[key]);
    if (!body || typeof body.surfaceId !== 'string') continue;
    const prefixed: Record<string, unknown> = {
      ...message,
      [key]: { ...body, surfaceId: joinSurfaceId(channelId, body.surfaceId) },
    };
    return prefixed;
  }
  return message;
}
