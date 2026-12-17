import { A2uiClientMessageSchema } from '@a2ui/web_core/v0_9';

import { validMetadata } from './a2ui-snapshot.js';
function timestamp(value: unknown): boolean {
  if (
    typeof value !== 'string' ||
    !/^\d{4}-\d\d-\d\d[Tt]\d\d:\d\d:\d\d(?:\.\d+)?(?:[zZ]|[+-]\d\d:\d\d)$/.test(
      value,
    )
  )
    return false;
  const day = new Date(value.slice(0, 10));
  return (
    Number.isFinite(day.valueOf()) &&
    day.toISOString().slice(0, 10) === value.slice(0, 10) &&
    Number(value.slice(11, 13)) < 24 &&
    Number.isFinite(Date.parse(value))
  );
}
export type ClientFrame =
  | { ok: true; value: unknown }
  | { ok: false; code: 1003 | 1007; reason: string };

/**
 * Validates one inbound WebSocket or unix socket frame as an A2UI client message.
 * The parsed value is intentionally the raw `JSON.parse` result rather than the zod
 * output: `A2uiClientMessageSchema` strips `metadata`, which carries the client data
 * model that every backend needs.
 */
export function parseClientFrame(
  data: { toString(): string },
  isBinary: boolean,
): ClientFrame {
  if (isBinary)
    return { ok: false, code: 1003, reason: 'expected a text JSON message' };
  try {
    const value: unknown = JSON.parse(data.toString());
    if (isV1Client(value)) return { ok: true, value };
    const parsed = A2uiClientMessageSchema.safeParse(value);
    if (!parsed.success || parsed.data.version !== 'v0.9') {
      throw new Error(
        parsed.success
          ? `unsupported version: ${parsed.data.version}`
          : 'expected an A2UI v0.9 client message',
      );
    }
    return { ok: true, value };
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    return { ok: false, code: 1007, reason: `invalid JSON: ${detail}` };
  }
}

export type V1Client = { version: '1.0' } & (
  | {
      action: {
        name: string;
        surfaceId: string;
        sourceComponentId: string;
        timestamp: string;
        context: Record<string, unknown>;
        userMessage?: string;
        catalogId?: string;
        metadata?: { extensions?: Record<string, unknown> };
      };
    }
  | {
      error: {
        code: string;
        surfaceId: string;
        message: string;
        path?: string;
      };
    }
);

export function isV1Client(
  value: unknown,
  views?: { has(id: string): boolean },
  catalog?: string,
): value is V1Client {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const message = value as Record<string, unknown>;
  if (message.version !== '1.0') return false;
  const payload = (message.action ?? message.error) as Record<string, unknown>;
  if (
    Object.keys(message).length !== 2 ||
    !payload ||
    typeof payload !== 'object' ||
    Array.isArray(payload) ||
    typeof payload.surfaceId !== 'string'
  )
    return false;
  if (Object.hasOwn(message, 'error')) {
    if (
      typeof payload.code !== 'string' ||
      typeof payload.message !== 'string' ||
      'functionCallId' in payload
    )
      return false;
    if (
      ['VALIDATION_FAILED', 'UNALLOWED_PARENT', 'UNALLOWED_CHILD'].includes(
        payload.code,
      ) &&
      (typeof payload.path !== 'string' || Object.keys(payload).length !== 4)
    )
      return false;
    return true;
  }
  if (
    (views && !views.has(payload.surfaceId)) ||
    ['name', 'sourceComponentId', 'timestamp'].some(
      (key) => typeof payload[key] !== 'string',
    ) ||
    !timestamp(payload.timestamp) ||
    ('metadata' in payload && !validMetadata(payload.metadata)) ||
    !payload.context ||
    typeof payload.context !== 'object' ||
    Array.isArray(payload.context)
  )
    return false;
  if (
    Object.keys(payload).some(
      (key) =>
        ![
          'name',
          'surfaceId',
          'sourceComponentId',
          'timestamp',
          'context',
          'userMessage',
          'catalogId',
          'metadata',
        ].includes(key),
    )
  )
    return false;
  if (
    ('catalogId' in payload &&
      (typeof payload.catalogId !== 'string' ||
        (catalog !== undefined && payload.catalogId !== catalog))) ||
    ('userMessage' in payload && typeof payload.userMessage !== 'string')
  )
    return false;
  return true;
}
