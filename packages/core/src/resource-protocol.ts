export const RESOURCE_PROTOCOL = 'resources/1';
export const RESOURCE_CHUNK = 24 * 1024;
export type ResourceFrame = {
  omochi: typeof RESOURCE_PROTOCOL;
  kind: string;
  id?: string;
  op?: string;
  resource?: string;
  offset?: number;
  length?: number;
  status?: number;
  size?: number;
  mime?: string;
  etag?: string;
  data?: string;
  service?: string;
};
export function isResourceFrame(value: unknown): value is ResourceFrame {
  return (
    !!value &&
    typeof value === 'object' &&
    (value as ResourceFrame).omochi === RESOURCE_PROTOCOL
  );
}
export const resourceHello = (): ResourceFrame => ({
  omochi: RESOURCE_PROTOCOL,
  kind: 'hello',
});
export class ResourceError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}
export type ResourceRequest = {
  op: 'stat' | 'read';
  resource: string;
  offset?: number;
  length?: number;
  service?: string;
};
export function validResourceRequest(frame: ResourceFrame): boolean {
  return (
    frame.kind === 'request' &&
    typeof frame.id === 'string' &&
    /^[\w-]{1,80}$/.test(frame.id) &&
    typeof frame.resource === 'string' &&
    /^[a-f0-9]{32}$/.test(frame.resource) &&
    (frame.op === 'stat' ||
      (frame.op === 'read' &&
        Number.isSafeInteger(frame.offset) &&
        Number(frame.offset) >= 0 &&
        Number.isSafeInteger(frame.length) &&
        Number(frame.length) > 0 &&
        Number(frame.length) <= RESOURCE_CHUNK))
  );
}
