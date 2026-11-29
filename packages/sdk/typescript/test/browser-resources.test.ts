import { expect } from 'bun:test';
import { test } from '@omochi-ui/core/testing';
import { ResourceRegistry } from '../src/resources.js';

test('resource IDs encode all 16 random bytes on an HTTP origin', (t) => {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, 'crypto')!;
  t.after(() => Object.defineProperty(globalThis, 'crypto', descriptor));
  Object.defineProperty(globalThis, 'crypto', {
    configurable: true,
    value: {
      getRandomValues(bytes: Uint8Array) {
        bytes.set(Array.from({ length: 16 }, (_, i) => i));
        return bytes;
      },
    },
  });
  const registry = new ResourceRegistry();
  t.after(() => registry.close());
  expect(registry.bytes(new Uint8Array([1]), 'image/png')).toBe(
    'omochi://resources/000102030405060708090a0b0c0d0e0f',
  );
});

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
