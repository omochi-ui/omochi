# Renderer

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

A v0.9 data update with an explicit `null` stores that value. Omitting
`value` removes the entry, shifting subsequent array items. A pointer edit can
create up to 100,000 skipped array slots across its path. Each receives JSON
`null`. Editing or appending to a dense array uses no skipped slots. The
TypeScript SDK's local and WebSocket servers apply the same limit before
broadcasting an update.
Hosts that already handle data patches can select
`dataModelUpdates: 'processor'` to delegate those
messages to Web Core unchanged.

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
