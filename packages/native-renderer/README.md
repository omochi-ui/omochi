# Native A2UI panels

[日本語](README.ja.md)

Embed a Surface in a host-owned window. Feed one A2UI v0.9 JSON object at a time to the panel, render it inside the host layout, and deliver the Action envelope to the producer. The host owns the window, event loop, connection and lifetime. A Hub or Gateway is optional.

Keep a separate panel for each producer. Every Action includes the current models of that producer’s surfaces created with `sendDataModel: true` in `metadata.a2uiClientDataModel.surfaces`.

The initial subset of the Basic Catalog is vertical `Column` layouts, `Text` with a literal or absolute string data reference, and `Button` with a Text child and a named event. The shared Rust core applies component and data deltas with the SDK snapshot materializer. Parents and children may arrive in separate component updates. A missing child appears when its definition arrives. A shared child renders at each reference, with up to 100,000 component visits per panel update. It resolves literal JSON and absolute path references in event context and stamps each click with an RFC 3339 UTC timestamp. A text reference shows an empty label until its value is a string. Buttons stay disabled while a context reference is missing, and a reference to an explicit JSON null sends null. Buttons with nonempty `checks` are rejected because this subset cannot evaluate their conditions. The panel validates Basic Catalog component fields, including optional presentation attributes. Accessibility labels and descriptions accept literals and absolute data references. Each host uses its own styling. A malformed message returns an error and leaves the previous panel usable. Delete a Surface with `deleteSurface` or drop the panel when its source exits.

## Linux examples

Run the commands from the repository root on a Linux x86_64 desktop. The Rust examples require a current stable Rust toolchain, a C/C++ toolchain, `pkg-config`, and Linux windowing/graphics development libraries. GPUI 0.2.2 additionally uses Vulkan, fontconfig/FreeType, libxkbcommon, Wayland and XCB. The lockfile pins the dependencies used for these examples.

```sh
manifest=packages/native-renderer/Cargo.toml
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-egui --example panel
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-gpui --example gpui_panel
```

Each example accepts the same [input and expected Action](../../spec/fixtures/native-renderer.json). Click the host button to increment its own count. Click **Run** to emit a single Action to stdout; the host applies the fixture's `updateDataModel` to change **Ready** to **Done**.

The Linux x86_64 window captures below show each host before and after one host click and one panel click. Each run printed one v0.9 Action with source component `run`.

![The egui, GPUI, Qt Widgets and Dear ImGui examples each show Ready and count 0 before clicking, then Done and count 1.](evidence/linux-hosts.png)

- **egui 0.37** — depend on the path crate `packages/native-renderer/egui`. Own an `omochi_renderer_egui::Panel`, call `panel.apply(&message)?` and pass your existing `&mut egui::Ui` to `show(ui, &panel, "main")`. Forward each returned JSON object to the producer. [eframe host](egui/examples/panel.rs)
- **GPUI 0.2.2** — use the path crate `packages/native-renderer/gpui`. Add `view(&panel, "main", "producer-panel", on_button)` as a child of an existing view. Give each mounted panel a stable ID unique among its siblings, including when producers use the same surface and component IDs. Resolve clicks against the current panel with `panel.action("main", id)`, apply replies, then notify the view's context. [GPUI host](gpui/examples/gpui_panel.rs)

## C++ hosts

Install CMake 3.19+, a C++17 compiler and Qt 6 Widgets for the Qt example. For Dear ImGui, install GLFW 3 and OpenGL development files, and point `IMGUI_DIR` at a Dear ImGui checkout.

```sh
cargo build --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-ffi
git clone --depth 1 --branch v1.92.5 https://github.com/ocornut/imgui.git /tmp/omochi-imgui
cmake -S packages/native-renderer/cpp -B /tmp/omochi-cpp \
  -DOMOCHI_RENDERER_FFI="$PWD/packages/native-renderer/target/debug/libomochi_renderer_ffi.so" \
  -DIMGUI_DIR=/tmp/omochi-imgui
cmake --build /tmp/omochi-cpp --parallel
(cd /tmp/omochi-cpp && ctest --output-on-failure)
/tmp/omochi-cpp/qt-panel
/tmp/omochi-cpp/imgui-panel
```

Omit `IMGUI_DIR` to build only Qt. Set `-DBUILD_QT=OFF` for an ImGui-only build. Set `OMOCHI_RENDERER_FFI` to the actual library path if using a custom Cargo target directory.

To embed in an existing application, link the Rust shared library, include [panel.hpp](cpp/panel.hpp), and keep an `omochi::Panel` per producer. Call `apply(json)` once per incoming message; catch `std::invalid_argument` to report rejected input. Ship the shared library on the target's dynamic loader path.

- **Qt 6 Widgets** — add [QtPanel](cpp/qt_panel.hpp) to your layout with the panel, surface ID and an Action callback. Call `refresh()` after a successful update. This uses native QWidget labels and buttons, so the host only needs Qt Widgets. [Qt example](cpp/qt.cpp)
- **Dear ImGui** — include [imgui_panel.hpp](cpp/imgui_panel.hpp) and call `omochi::draw(panel, "main")` inside an active ImGui window each frame. If the optional contains JSON, forward it to the source. The host owns the context, GLFW/OpenGL backends and frame rendering. [ImGui example](cpp/imgui.cpp)

When showing the same panel and Surface twice in one ImGui window, give each mount its own stable ID so clicks reach the corresponding button.

```cpp
for (const char *mount : {"sidebar", "inspector"}) {
  ImGui::PushID(mount);
  auto action = omochi::draw(panel, "main");
  ImGui::PopID();
  if (action)
    send_to_producer(*action);
}
```

## Rust SDK → egui → SDK

```sh
cargo run --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-egui --example sdk
cargo test --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-core -p omochi-renderer-egui
```

The [SDK app](egui/examples/support/sdk.rs) declares a string local and binds it to **Run**. The real egui click returns `sourceComponentId: "action:run"` and `context.input: "Done"`; the SDK handler updates state and emits a component delta for the same Surface. The [recorded messages and Action](../../spec/fixtures/native-renderer-sdk.json) are the integration fixture for plugin and Wasm hosts. The headless round-trip test sends a pointer press and release to egui, checks displayed text and compares the entire exchange (normalizing only the timestamp). The common panel test covers the static fixture, invalid input, retained actions and recovery.
