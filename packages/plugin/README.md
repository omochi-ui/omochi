# Embed a plugin's A2UI surfaces in a Rust host

The [egui host](examples/host/src/main.rs) launches a [Rust SDK plugin](examples/worker/src/main.rs). The host owns the window and process. The plugin describes two surfaces using A2UI v0.9 Basic Catalog. Each connection carries the plugin's updates in one direction and the renderer's Actions in the other.

## Run the example

From the repository root on a Linux desktop with the [egui build prerequisites](../native-renderer/README.md):

```sh
cargo build --workspace --locked --manifest-path packages/plugin/Cargo.toml
cargo run --locked --manifest-path packages/plugin/Cargo.toml -p omochi-plugin-host
```

The host starts the sibling executable `omochi-example-plugin`. The first panel displays **Ready** and **Run**. The second panel advances from **Progress: 0/10** to **10/10** on a timer, without an Action. Click **Run** once to see **Done** in the first panel and one `plugin received Run` line on stderr. **Stop plugin** removes both panels. **Host button** continues counting.

![Plugin host before and after Run, showing the independent progress surface](evidence/plugin-roundtrip.png)

Pass a different executable after `--` to select it. For example, append `-- ./missing-plugin` to the second command to see the path and launch error inside the window.

## Implement a plugin

1. Declare surfaces with `App::surface` and their controls with `Text` and `Button`. Register handlers with `App::action`. This example uses the same Column/Text/Button subset as the [renderer–SDK fixture](../../spec/fixtures/native-renderer-sdk.json).
2. For a plugin driven by Actions, call `app.start().await` to run the SDK's stdio loop. The connection consumes the SDK's resource announcement before delivering the first surface to the panel.
3. For a plugin that also pushes background updates, follow the example's event loop. Send the initial messages from `Runtime::render` through `StdioTransport::send`. Pass incoming Actions to `Runtime::handle` and call `Runtime::update` for background changes. Send each update in order and exit on stdin EOF.

To try changing the layout, move the `Button` declaration before the status text in the plugin's `main` surface, returning `Ok(())` after adding both controls. Rebuild just the plugin with `cargo build --locked --manifest-path packages/plugin/Cargo.toml -p omochi-example-plugin`, then relaunch the existing host binary. The plugin crate depends on the SDK and Tokio. Diagnostics go to stderr because stdout carries A2UI.

## Embed the host side

Add path dependencies on `packages/plugin` and `packages/native-renderer/egui`. Within a Tokio runtime, create one `Connection` and one `Panel` per producer:

```rust
let mut connection = Connection::attach(reader, writer, move || ctx.request_repaint());
let mut panel = Panel::default();
```

Supply an owned `AsyncRead` for updates and an owned `AsyncWrite` for Actions. The adapter uses one JSON object per line in each direction, with a 4 MiB limit and bounded queues. On a wakeup, drain `connection.next_update()` and pass the messages to `panel.apply(&message)`. Draw each surface with `omochi_renderer_egui::show`; send each returned envelope to **that producer's** `connection.send_action(&action)`. When integrating several producers, scope each one's egui widgets by producer ID, since surface IDs are local to their connection.

If `send_action` returns `WouldBlock`, keep the Action and retry it when the queue has room. The example temporarily disables plugin controls while it retries pending Actions in order. The host button and incoming surface updates remain active.

The example monitors the child as well as the streams. Process exit, a broken stream, or an invalid update retires its connection and panel together. Dropping the connection cancels its reader/writer task and pending Actions. A new process gets fresh pipes and panel state. The host reports the affected executable and error, including when launch fails.

## Execution and trust

This host executes a trusted local binary directly with the user's OS permissions and inherited environment. Its private pipes provide message routing. A host that runs untrusted code must supply its own launch policy and OS sandbox. The reusable adapter accepts host-provided I/O and has no executable discovery, installation, or process-launch policy.

## Verify

```sh
cargo test --workspace --locked --manifest-path packages/plugin/Cargo.toml
```

The process test starts the actual SDK executable, observes an unsolicited progress update, sends a single Action, checks **Done**, terminates the child, and checks that the closed connection rejects further Actions. Other tests exercise startup failure and discarding queued updates after a framing/JSON error.
