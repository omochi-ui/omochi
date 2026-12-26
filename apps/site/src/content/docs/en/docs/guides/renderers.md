---
title: "Embed an A2UI renderer"
description: "Render A2UI in a React app or native window, connect a plugin, or package a Wasm GUI app."
sidebar:
  order: 8
---

Embed a Surface in your own browser or desktop application by sending A2UI updates to a renderer and routing Actions back to the producer. These examples run from a source checkout without a Hub or Gateway. For a quick browser preview of a single stdio app, use [`omochi-ui dev`](../../reference/cli/#dev).

## Render in a React app

From the repository root, build and run the direct-renderer example:

```sh
bun install --frozen-lockfile
bun run --filter @omochi-ui/core build
bun run --filter @omochi-ui/sdk build
bun run --filter @omochi-ui/renderer build
bun run example:direct
```

Open **http://127.0.0.1:5178/** and press **Increment**. In the default mode, the TypeScript SDK and renderer run in the browser and exchange messages through `CallbackTransport`. To try the same UI over a connection, run `bun run example:direct:server` in a second terminal and select **WebSocket**. The browser connects through Vite to the SDK's WebSocket server on loopback port 5558. **Toggle details** removes and recreates a second Surface in either mode.

In your React app, create a renderer once for the connection. Apply incoming A2UI batches in order and send each client message back over the same connection. For example, with a connection that provides `send` and delivers batches to your receive handler:

```tsx
import { createA2uiRenderer, RendererSurface } from "@omochi-ui/renderer/a2ui";
import { resourceCatalog } from "@omochi-ui/renderer";
import "@omochi-ui/renderer/styles.css";

const renderer = createA2uiRenderer({
  catalogs: [resourceCatalog],
  onMessage: (message) => connection.send(message),
});

// In your receive handler:
renderer.apply(messages);

// In your React tree:
<RendererSurface renderer={renderer} surfaceId="main" />;
```

If the connection drops or `apply` throws during replay, call `renderer.reset()` and wait for a fresh snapshot before accepting interactions. Call `renderer.close()` at final teardown. For `omochi://resources/…` URIs, pass a `resolveResource` callback that maps each URI to a URL the view can load. See the [complete example](https://github.com/omochi-ui/omochi/tree/main/examples/direct-renderer) and the [SDK and renderer migration guide](https://github.com/omochi-ui/omochi/blob/main/docs/migrations/sdk-renderer-separation.md).

## Preserve edits while data changes

Each Surface keeps the latest accepted server values separate from local drafts. Both the view and the Action use the combined values. A replay contains only server values. Sending an Action leaves the drafts in place.

For example, edit row A from `[a,b]` to `[a,c]`. If the server updates the first choice to `d`, both the view and the Action use `[d,c]`. If row B takes the same position, the renderer drops A's edit and uses `[d,b]`. Give each row a stable `id`.

Update the changed leaf to preserve sibling edits. Replacing a parent clears the drafts below it. A delayed server write to the same path still takes precedence. To move to a confirmation screen, replace the components and leave the input data in place.

## Embed a panel in a native window

egui, GPUI, Qt Widgets, and Dear ImGui render the A2UI 1.0 Basic Catalog. The host owns the window, event loop, and connection. Keep one panel per producer, apply JSON updates in order, and route each Action to the producer that owns the Surface.

On a Linux x86_64 desktop with the documented graphics build dependencies, try the egui example below. Open the full catalog demo by replacing `--example sdk` with `--example panel -- --catalog`.

```sh
cargo run --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-egui --example sdk
```

Click **Run** to send an Action to the Rust SDK and see **Ready** change to **Done**. Audio and video use Qt Multimedia in Qt Widgets and libmpv ABI 2 in the other three hosts. See the [native renderer guide](https://github.com/omochi-ui/omochi/tree/main/packages/native-renderer) for dependencies, catalog support, and Rust and C++ embedding examples.

## Display a plugin's surfaces

Use the Rust plugin adapter when your host owns a plugin's streams. The example launches a local Rust SDK executable, reads A2UI JSONL updates, and writes Actions back to its stdin. On a Linux desktop with the egui build dependencies, run from the repository root:

```sh
cargo build --workspace --locked --manifest-path packages/plugin/Cargo.toml
cargo run --locked --manifest-path packages/plugin/Cargo.toml -p omochi-plugin-host
```

Click **Run** in the first panel and watch the second panel advance on its own. **Stop plugin** removes both panels and leaves the host running. The [plugin integration guide](https://github.com/omochi-ui/omochi/tree/main/packages/plugin) describes attaching your own streams and handling backpressure and process exit.

## Package a Wasm GUI app

Build a Rust SDK app with the `embedded` feature for `wasm32-wasip2`. A native egui host loads the same Wasm component on Linux x86_64, Windows x86_64, or macOS arm64. The component implements `omochi:app@0.1.0`, returning the initial A2UI messages from `initialize` and updates from `action`.

```sh
rustup target add wasm32-wasip2
cargo build --locked --release --manifest-path examples/wasm-counter/Cargo.toml --target wasm32-wasip2
```

The resulting component is `examples/wasm-counter/target/wasm32-wasip2/release/omochi_wasm_counter.wasm`. Follow the [Wasm counter walkthrough](https://github.com/omochi-ui/omochi/tree/main/examples/wasm-counter) to build a matching host and package the component with [`omochi pack`](../../reference/cli/#package-a-standalone-wasm-gui-application). Launch the bundled app and click **Increment** to check that the count changes from 0 to 1. Distribute the whole bundle so the host can find `app.wasm`. For media in a packaged app, embed the bytes as data URIs.
