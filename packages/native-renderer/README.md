# Native A2UI panels

[日本語](README.ja.md)

Embed a Surface in a host-owned window. Feed one A2UI 1.0 JSON object at a time to the panel, render it inside the host layout, and deliver the Action envelope to the producer. The host owns the window, event loop, connection and lifetime. A Hub or Gateway is optional.

Keep a separate panel for each producer. Actions send the event context. Bind the fields the handler needs in the event declaration. The panel never attaches the full data model.

## Basic Catalog 1.0

egui, GPUI, Qt Widgets and Dear ImGui consume the same catalog and resolved tree. The [catalog fixture](../../spec/fixtures/native-renderer-1.0.json) combines all 18 components in a two-contact form with tabs, a dialog and media.

| Purpose | Components |
| --- | --- |
| Content and media | Text, Image, Icon, Video, AudioPlayer |
| Layout and navigation | Row, Column, List, Card, Tabs, Modal, Divider |
| Actions and inputs | Button, TextField, CheckBox, ChoicePicker, Slider, DateTimeInput |

Each template occurrence resolves relative paths within its own array element. Input edits immediately update the model, dependent properties, validation messages and button availability. A button emits one resolved event or executes a local function. The core implements all 14 Basic Catalog functions, including nested string interpolation, locale-sensitive formatting and URL opening. Configure the host origin with `panel.set_base_url(...)` for relative URLs. Use `panel.set_locale(...)` to override the system locale. [Upstream catalog and implementation guide](https://github.com/google/A2UI/tree/43b758dfc0a0b8da2b394d3e7a37301b651eedfa/catalogs/basic/v1)

The Rust host can advertise `Panel::capabilities()` in A2A metadata. `Panel::tree` returns the current hierarchy. Pass a node's instance key to `edit_instance` or `activate_instance` when writing a custom adapter. `items` is a compatibility projection of the last applied server message. A malformed update preserves the previous surface. Forward references resolve as definitions arrive.

After a component update, a root replacement, or a change of row owner, read the new tree and bind callbacks to its current keys. Discard a rejected callback. Retrying by component ID can target a different row. When a shared handle edits an input, call `panel.refresh_items(surface)` to refresh the borrowed compatibility rows. The C interface refreshes them on each successful edit.

The [draft tests](core/tests/drafts.rs) cover row changes, rejected updates, hidden editors and the values sent from a confirmation screen. Run them from the repository root.

```sh
cargo test --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-core --test drafts
```

Audio and video use Qt Multimedia in Qt Widgets. Install libmpv ABI 2 on the runtime library path for playback in egui, GPUI and Dear ImGui. The available codecs depend on the installed media backend. GPUI 0.2.2 and Dear ImGui expose accessibility labels and descriptions as tooltips. Qt Widgets and egui also set accessibility metadata on native controls.

Qt Widgets and egui keep `@accessibility.hidden` content on screen while hiding the entire subtree from assistive technology. egui forwards `live` to AccessKit. Qt 6.8 and later announce changed text, labels and descriptions with the requested politeness. Qt announcements omit editable values.

## Linux examples

Run the commands from the repository root on a Linux x86_64 desktop. The Rust examples require a current stable Rust toolchain, a C/C++ toolchain, `pkg-config`, and Linux windowing/graphics development libraries. GPUI 0.2.2 additionally uses Vulkan, fontconfig/FreeType, libxkbcommon, Wayland and XCB. The lockfile pins the dependencies used for these examples.

```sh
manifest=packages/native-renderer/Cargo.toml
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-egui --example panel
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-gpui --example gpui_panel
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-egui --example panel -- --catalog
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-gpui --example gpui_panel -- spec/fixtures/native-renderer-1.0.json
```

The default examples use the same [input and expected Action](../../spec/fixtures/native-renderer.json). Click the host button to increment its own count. Click **Run** to emit a single Action to stdout. The host applies the fixture's `updateDataModel` to change **Ready** to **Done**.

The Linux x86_64 window captures below show each host before and after one host click and one panel click. Each recorded run printed one v0.9 Action with source component `run`.

![The egui, GPUI, Qt Widgets and Dear ImGui examples each show Ready and count 0 before clicking, then Done and count 1.](evidence/linux-hosts.png)

- **egui 0.37** — depend on the path crate `packages/native-renderer/egui`. Own an `omochi_renderer_egui::Panel`, call `panel.apply(&message)?` and pass your existing `&mut egui::Ui` to `show(ui, &panel, "main")`. Forward each returned JSON object to the producer. [eframe host](egui/examples/panel.rs)
- **GPUI 0.2.2** — initialize `gpui_component`, install its assets and wrap the host in `Root`. Mount `show(&panel, "main", "producer-panel", on_message)` and forward the JSON callback. The example also installs the dialog layer. Give sibling mounts distinct stable IDs. [GPUI host](gpui/examples/gpui_panel.rs)

## C++ hosts

Install CMake 3.19+, a C++17 compiler, pkg-config, JsonCpp and the Qt 6 Widgets, Concurrent and Multimedia development packages for the Qt example. For Dear ImGui, install GLFW 3 and OpenGL development files, and point `IMGUI_DIR` at a Dear ImGui checkout.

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
/tmp/omochi-cpp/qt-panel --catalog
/tmp/omochi-cpp/imgui-panel --catalog
```

Omit `IMGUI_DIR` to build only Qt. Set `-DBUILD_QT=OFF` for an ImGui-only build. Set `OMOCHI_RENDERER_FFI` to the actual library path if using a custom Cargo target directory.

To embed in an existing application, link the Rust shared library, include [panel.hpp](cpp/panel.hpp), and keep an `omochi::Panel` per producer. Call `apply(json)` once per incoming message; catch `std::invalid_argument` to report rejected input. Ship the shared library on the target's dynamic loader path.

- **Qt Widgets** — add `QtPanel` to the host layout and call `refresh()` after server updates. [Qt example](cpp/qt.cpp)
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

The [SDK app](egui/examples/support/sdk.rs) declares a string local and binds it to **Run**. The real egui click returns `sourceComponentId: "x616374696f6e3a72756e"` and `context.input: "Done"`; the SDK handler updates state and emits a component delta for the same Surface. The [recorded messages and Action](../../spec/fixtures/native-renderer-sdk.json) are the integration fixture for plugin and Wasm hosts. The headless round-trip test sends a pointer press and release to egui, checks displayed text and compares the entire exchange (normalizing only the timestamp). The common panel test covers the static fixture, invalid input, retained actions and recovery.
