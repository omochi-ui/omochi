# SDK and renderer separation

The SDK's default entrypoint is browser-safe. Both App.start and Runtime.start
now require an explicit transport. Replace implicit stdio startup with:

```ts
import { App } from '@omochi-ui/sdk';
import { StdioTransport } from '@omochi-ui/sdk/node';
await new App({}).start(new StdioTransport());
```

`ResourceRegistry` now stores immutable byte copies in memory. For large server
resources and file registration, import `FileResourceRegistry` from
`@omochi-ui/sdk/node` and pass it as the App constructor's third argument.
The file implementation preserves bounded private temporary storage and cleanup.
Both stores support bytes, release, respond, and close.

The new `@omochi-ui/renderer/a2ui` entrypoint consumes A2UI directly. See
`examples/direct-renderer` for in-browser and WebSocket compositions.
The renderer root now exports the same A2UI interface, plus catalogs and rendering
helpers. `useA2uiSession`, `useA2uiSource`, `createA2uiSession`,
`createLocalHubSession`, and `A2uiWebSocketClient` are no longer public renderer
APIs. Their Hub lifecycle implementation belongs to the dashboard application.
`SurfaceView` accepts `processor` instead of a Hub session; `RendererSurface`
accepts a renderer controller and subscribes to its snapshots automatically.

For media, pass a URI resolver and optional scoped-image loader to the view.
`createResourceCatalog` now takes `url` or `scoped`, independent of Hub topology.

Agent approval moved from examples to `exporters/agent-approval`, with its own
package and `omochi-agent-approval serve|hook <agent>|demo` command. Replace
checkout-based hook paths with that command and OpenCode imports with
`@omochi-ui/exporter-agent-approval/opencode`.
