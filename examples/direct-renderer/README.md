# SDK + renderer, without a Hub

From the repository root:

```sh
bun install
bun run --filter @omochi-ui/core build
bun run --filter @omochi-ui/sdk build
bun run --filter @omochi-ui/renderer build
bun run example:direct
```

Open http://127.0.0.1:5178/. The default mode runs the TypeScript SDK and renderer
in the browser. CallbackTransport exchanges cloned A2UI messages with the
renderer; the renderer never receives an App or Runtime.

For the other mode, start `bun run example:direct:server` in a second terminal
and select **WebSocket**. Vite proxies the SDK server on loopback port 5558.
No Hub, gateway, service discovery, or native adapter build is required.

Try Increment, move the temperature slider and Apply temperature, and Toggle
details to remove and recreate a second A2UI surface. Restart the SDK server in WebSocket mode to check disconnection and
snapshot replay. Both servers bind to loopback. Stop them with Ctrl+C.
