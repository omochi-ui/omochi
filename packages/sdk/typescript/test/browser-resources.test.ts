import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { ResourceRegistry } from '../src/resources.js';

test('browser resources copy bytes, bound storage, and release on close', () => {
  const registry = new ResourceRegistry(4, 6);
  const data = new Uint8Array([1, 2, 3]);
  const uri = registry.bytes(data, 'image/png');
  data[0] = 9;
  const request = {
    omochi: 'resources/1' as const,
    kind: 'request',
    id: 'read',
    resource: uri.split('/').at(-1),
    op: 'read',
    offset: 0,
    length: 3,
  };
  expect(registry.respond(request).data).toBe('AQID');
  expect(registry.respond({ ...request, length: 4 }).status).toBe(416);
  expect(() => registry.bytes(new Uint8Array(5), 'image/png')).toThrow();
  registry.bytes(new Uint8Array(3), 'image/png');
  expect(() => registry.bytes(new Uint8Array(1), 'image/png')).toThrow();
  registry.release(uri);
  expect(registry.respond(request).status).toBe(404);
  registry.bytes(new Uint8Array(3), 'image/png');
  registry.close();
  expect(() => registry.bytes(data, 'image/png')).toThrow();
});
