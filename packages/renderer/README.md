# Renderer

[日本語](README.ja.md)

The `@omochi-ui/renderer` entrypoint accepts A2UI messages without importing
an Omochi SDK, Hub connection, discovery client, or dashboard. Supply React
catalogs and a callback for client messages:

```tsx
import { createA2uiRenderer, RendererSurface } from '@omochi-ui/renderer';

const renderer = createA2uiRenderer({
  catalogs,
  onMessage: message => connection.send(message),
});
connection.onMessages(messages => renderer.apply(messages));
// Render <RendererSurface renderer={renderer} surfaceId="main" />.
// On disconnect: renderer.reset(); on final teardown: renderer.close().
```

`apply` is synchronous and propagates processor errors. It does not guarantee
transactional rollback of a partially applied batch. The connection owner must
reset after a failed replay before accepting interactions. The standalone
renderer requires nonempty surface IDs and preserves each ID verbatim.

A failed A2UI 1.0 inline create leaves the surface ID available for retry.
Each surface can expand to 10,000 component instances, including the root,
repeated children and template rows. The renderer checks the resulting tree
before applying a create, component update or data patch.

A2UI 1.0 updates require a `value`. The root must be an object. A null
patch deletes an object entry. Replace its parent object to retain a null
field, or replace the entire array to remove an item. Array indices are
limited to 10,000 and a patch can create up to 100,000 skipped slots across
its path. These slots contain JSON null. Numeric object keys are not indices.

Pass each update to `renderer.apply()` once. It applies data patches to the
live model, including unsent edits. When migrating a host that used to handle
patches, remove that handler and its delegation option to avoid applying each
update twice.

The supplied resource catalog supports Omochi object and null inputs on Basic
Catalog buttons. Components in custom catalogs retain the action properties
defined by their schemas.

Supply `resolveResource` to RendererSurface or SurfaceView when media URIs need
application-specific resolution. Supply an imageScope and scopedImages for
restricted bitmap loading. The renderer does not construct service URLs or own
network connections. `createResourceCatalog('url' | 'scoped')` selects normal
media elements or restricted image rendering; applications own authorization.

Hub-specific session wrappers now live inside `packages/hub-ui/src/renderer`.
The old URL hook, LiveSession controller and WebSocket client are no longer
renderer exports. Own a connection in the application and feed its A2UI messages
to createA2uiRenderer; see `examples/direct-renderer` and the migration guide.
