# SDK and renderer separation

The TypeScript SDK's default entrypoint is browser-safe. `App.start` and
`Runtime.start` require an explicit transport. Import `CallbackTransport` and
`WebSocketTransport` from `@omochi-ui/sdk`. Import `LocalServerTransport`,
`WebSocketServerTransport`, and `StdioTransport` from `@omochi-ui/sdk/node`.
Replace implicit stdio startup in your Node or Bun entrypoint:

```ts
import { App } from '@omochi-ui/sdk';
import { StdioTransport } from '@omochi-ui/sdk/node';
const app = new App({});
app.surface('main', (ui) => ui.text('Hello'));
await app.start(new StdioTransport());
```

`ResourceRegistry` now stores immutable byte copies in memory. For large server
resources and file registration, import `FileResourceRegistry` from
`@omochi-ui/sdk/node` and pass it as the App constructor's third argument.
The file implementation preserves bounded private temporary storage and cleanup.
Both stores support bytes, release, respond, and close.

The new `@omochi-ui/renderer/a2ui` entrypoint consumes A2UI directly. See the
[direct renderer example](../../examples/direct-renderer/README.md) for
in-browser and WebSocket compositions.
The renderer root now exports the same A2UI interface, plus catalogs and rendering
helpers. `useA2uiSession`, `useA2uiSource`, `createA2uiSession`,
`createLocalHubSession`, and `A2uiWebSocketClient` are no longer public renderer
APIs. Their Hub lifecycle implementation belongs to the dashboard application.
`SurfaceView` accepts `processor` instead of a Hub session; `RendererSurface`
accepts a renderer controller and subscribes to its snapshots automatically.
For the Omochi development preview, use `useA2uiSession` from
`@omochi-ui/hub-ui/preview`.

For media, pass a URI resolver and optional scoped-image loader to the view.
`createResourceCatalog` now takes `url` or `scoped`, independent of Hub topology.

Agent approval moved from examples to
[exporters/agent-approval](../../exporters/agent-approval/README.md), with its
own package and `omochi-agent-approval serve|hook <agent>|demo` command.
Replace checkout-based hook paths with that command and OpenCode imports with
`@omochi-ui/exporter-agent-approval/opencode`.
