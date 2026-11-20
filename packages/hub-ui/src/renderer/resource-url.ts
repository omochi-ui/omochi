import { splitRouteId } from '@omochi-ui/core/browser';
export function resolveResourceUrl(
  value: string,
  endpoint: string,
  surfaceId: string,
  baseUrl?: string,
): string {
  if (typeof value !== 'string') return '';
  if (!value.startsWith('omochi:')) return value;
  const id = /^omochi:\/\/resources\/([a-f0-9]{32})$/.exec(value)?.[1];
  if (!id) return '';
  const url = new URL(
    baseUrl ?? endpoint,
    globalThis.location?.href ?? 'http://localhost',
  );
  url.protocol =
    url.protocol === 'wss:'
      ? 'https:'
      : url.protocol === 'ws:'
        ? 'http:'
        : url.protocol;
  const channel = surfaceId.split('/')[0]!;
  const route = splitRouteId(channel) ? channel : '_';
  url.pathname = `/resources/${encodeURIComponent(route)}/${id}`;
  url.search = '';
  url.hash = '';
  return url.href;
}
