# Package a Rust SDK counter as a native GUI app

Build the application component once. Each OS supplies a native host that loads the same component with Wasmtime and WASI Preview 2. It renders A2UI v0.9 through the shared [egui Renderer](../../packages/native-renderer/egui) and sends button Actions back into the running instance. Hub and Gateway are optional for this standalone application.

## Build the component once

From the repository root, using stable Rust with the WASIp2 target:

```sh
rustup target add wasm32-wasip2
cargo build --locked --release --manifest-path examples/wasm-counter/Cargo.toml --target wasm32-wasip2
```

The result is `examples/wasm-counter/target/wasm32-wasip2/release/omochi_wasm_counter.wasm`. Copy that file to each packaging machine as `counter.wasm`. Record its SHA-256 once and compare it with the bundled `app.wasm` on each OS.

The [counter](src/lib.rs) uses the Rust SDK's `embedded` feature. `App`, `Ui` and `Runtime` provide the same declarations, reconciliation and Action handling used by native SDK applications. `Runtime::render` returns the initial batch, and `Runtime::handle` returns the updates for an incoming Action. The component keeps the runtime across calls. The native `runtime` feature still provides stdio and local IPC for existing applications.

## Check the WIT round trip without a window

```sh
cargo run --locked --no-default-features --manifest-path packages/wasm-app/host/Cargo.toml --example check_counter -- counter.wasm
```

The host instantiates the component, reads the SDK-generated button ID and input, and delivers one Action. It verifies that the text on surface `main` changes from `0` to `1`.

Components in other languages can implement [omochi:app@0.1.0](../../spec/wit/app.wit). Each instance exports two synchronous functions:

| Call | Result |
| --- | --- |
| `initialize()` once per instance | Initial A2UI messages in display order |
| `action(message)` for each interaction | A2UI updates in application order |

Each successful result is a list of strings containing individual JSON message objects. A guest can return an error string. The host's WASI context has no preopened directories, inherited environment or network access. The first renderer supports Basic Catalog Column, Text and Button. See the [SDK-to-egui fixture](../../spec/fixtures/native-renderer-sdk.json) for the corresponding native contract.

## Pack and launch

Build a matching host on each target with a native Rust toolchain and the normal eframe graphics prerequisites. On Ubuntu install `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libgl1-mesa-dev`. Install the packaging command on the machine doing the packing:

```sh
cargo install --locked --path packages/wasm-app/pack
cargo build --locked --release --manifest-path packages/wasm-app/Cargo.toml -p omochi-app-host
```

| Target | Pack command from the repository root | Launch |
| --- | --- | --- |
| Linux x86_64 | `omochi pack counter.wasm --target linux-x86-64 --host packages/wasm-app/target/release/omochi-app-host --output Counter` | `./Counter/omochi-app` |
| Windows x86_64 | `omochi pack counter.wasm --target windows-x86-64 --host packages/wasm-app/target/release/omochi-app-host.exe --output Counter` | Open `Counter/omochi-app.exe` |
| macOS arm64 | `omochi pack counter.wasm --target macos-arm64 --host packages/wasm-app/target/release/omochi-app-host --output Counter.app` | `open Counter.app` |

The packer checks the component’s WASI imports and WIT export signatures without running the guest. It checks the host executable format, architecture and available platform metadata. For Linux this includes the ELF OS/ABI, known platform-specific interpreter paths and ABI notes. A static System V executable can omit all OS-specific markers, so use a host built for the intended Linux target.

The new directory contains the executable and unchanged component bytes. Distribute the whole directory, preserving executable permissions. Local macOS builds produce a runnable app bundle. Distributing to other machines through Gatekeeper also requires signing and notarization by the distributor. Use a native OS or a POSIX archiver that preserves permissions when preparing Unix bundles.

For a macOS release, pass a stable reverse-DNS identifier such as `--bundle-id com.example.counter`. By default, the packer derives the identifier from the output’s `.app` name. Rebuilding in a different directory preserves it. Renaming the output changes the default identifier.

Click **Increment** once. A2UI updates the count from 0 to 1. Passing `--trace` to the executable prints the accepted updates and dispatched Actions as JSON lines.

| Initial Linux window | After one click |
| --- | --- |
| ![Counter at zero](counter-0.png) | ![Counter at one](counter-1.png) |

## Platform verification

The [Wasm GUI app workflow](../../.github/workflows/wasm-app.yml) builds one guest on Linux. It sends the same artifact and expected SHA-256 to Linux x86_64, Windows x86_64 and macOS arm64 runners. Each runner checks the packed bytes, launches the native window, locates the rendered button and sends one pointer press and release through egui. It requires one Action and screenshots showing 0 and 1. The workflow publishes the packaged archive, both full-window screenshots, the Action trace and the component digest for each passing platform.

The Linux screenshots above are crops from a local x86_64 run with Xvfb. The component digest was `8944f04e4cd7d2f960ed0f493c87bd5518abe7045ba92521e174e6d3a931470e` (Rust 1.100.0). A new build can produce a different digest. Check all three artifacts from the **same** workflow run when comparing platforms.
