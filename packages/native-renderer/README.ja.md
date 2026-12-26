# ネイティブアプリに A2UI パネルを組み込む

[English](README.md)

ホストが所有するウィンドウに Surface を表示できます。A2UI 1.0 の JSON オブジェクトを1件ずつパネルに渡し、ホストのレイアウト内に描画します。操作時に返る Action は画面の提供元に渡してください。ウィンドウ、イベントループ、接続、パネルの寿命はホストが管理します。Hub や Gateway は必要に応じて利用できます。

提供元ごとにパネルを分けてください。Action はイベントの context を送信します。ハンドラーで使う値はイベント宣言で指定してください。パネルがデータモデル全体を自動送信することはありません。

## Basic Catalog 1.0

egui、GPUI、Qt Widgets、Dear ImGui は共通のカタログとコンポーネントツリーを使用します。2人分の連絡先フォームにタブ、ダイアログ、メディアを組み込んだ fixture で全18種を試せます。[共通 fixture](../../spec/fixtures/native-renderer-1.0.json)

| 用途 | コンポーネント |
| --- | --- |
| 表示とメディア | Text、Image、Icon、Video、AudioPlayer |
| レイアウトとナビゲーション | Row、Column、List、Card、Tabs、Modal、Divider |
| アクションと入力 | Button、TextField、CheckBox、ChoicePicker、Slider、DateTimeInput |

リストのテンプレート内で使う相対パスは、その行のデータを参照します。入力すると、参照先のモデル、表示、検証メッセージ、ボタンの有効状態が即座に更新されます。ボタンの操作でイベントを送信するか、クライアント関数を実行できます。文字列の入れ子の式展開、ロケールに応じた書式、URL を開く操作を含む全14関数に対応します。相対 URL の基準はホストで `panel.set_base_url(...)` に渡します。ロケールは OS の設定を使用し、`panel.set_locale(...)` で指定できます。[公式カタログと実装ガイド](https://github.com/google/A2UI/tree/43b758dfc0a0b8da2b394d3e7a37301b651eedfa/catalogs/basic/v1)

Rust ホストは `Panel::capabilities()` の値を A2A メタデータに載せられます。独自のアダプターでは `Panel::tree` で現在のツリーを取得し、ノードのインスタンスキーで `edit_instance` と `activate_instance` を呼びます。互換 API の `items` は最後に適用したサーバーメッセージの Text と Button を返します。不正な更新を受け取った場合は直前の状態を保持し、先に参照された子は定義が届いた時点で表示します。

部品の更新、ルートの置換、行の入れ替えがあったら、ツリーを取得し直して新しいキーでコールバックを登録します。旧キーでの操作が拒否されたら、その操作を破棄します。部品 ID で再試行すると別の行を対象にするおそれがあります。共有ハンドルで編集した後に互換 API の行を読み直すには、`panel.refresh_items(surface)` を使います。C インターフェースでは編集成功時に自動で更新します。

[下書きのテスト](core/tests/drafts.rs)では、行の切り替え、更新の拒否、入力欄を閉じた後の制約変更、確認画面での送信値を検証します。リポジトリのルートで実行します。

```sh
cargo test --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-core --test drafts
```

動画・音声の再生に Qt Widgets は Qt Multimedia を使います。egui、GPUI、Dear ImGui では実行環境のライブラリ検索パスに libmpv ABI 2 が必要です。利用可能なコーデックは各環境のメディアバックエンドに依存します。GPUI 0.2.2 と Dear ImGui はアクセシビリティのラベルと説明をツールチップに表示します。Qt Widgets と egui はコントロールのアクセシビリティ属性にも設定します。

Qt Widgets と egui は `@accessibility.hidden` が有効な要素と子孫を、画面に表示したまま支援技術の読み上げ対象から外します。egui は `live` を AccessKit に渡します。Qt 6.8 以降は、テキスト、ラベル、説明の変更を指定された優先度で通知します。Qt の通知には編集中の入力値を含めません。

## Linux で example を起動する

Linux x86_64 デスクトップで、リポジトリのルートから次のコマンドを実行します。Rust の example には現行の安定版 Rust、C/C++ のビルド環境、`pkg-config`、ウィンドウシステムとグラフィックスの開発ライブラリが必要です。GPUI 0.2.2 は Vulkan、fontconfig/FreeType、libxkbcommon、Wayland、XCB も使用します。example の依存バージョンはロックファイルに記録しています。

```sh
manifest=packages/native-renderer/Cargo.toml
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-egui --example panel
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-gpui --example gpui_panel
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-egui --example panel -- --catalog
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-gpui --example gpui_panel -- spec/fixtures/native-renderer-1.0.json
```

4つの example はデフォルトで同じ入力 JSON と期待する Action を使用します。ホストのボタンを押すとホスト自身のカウントが増えます。**Run** を1回押すと標準出力に Action が1件出力され、ホストが fixture の `updateDataModel` を適用して **Ready** が **Done** に変わります。[共通 fixture](../../spec/fixtures/native-renderer.json)

下の画像は Linux x86_64 上で各ホストの起動時と両方のボタンを1回ずつ押した後を撮影したものです。各ホストから、送信元コンポーネントが `run` の v0.9 Action が1件出力されました。

![egui、GPUI、Qt Widgets、Dear ImGui の各画面で、操作前は Ready と 0、操作後は Done と 1 が表示されている。](evidence/linux-hosts.png)

- **egui 0.37** では `packages/native-renderer/egui` をパス依存に追加します。ホストが `omochi_renderer_egui::Panel` を所有し、`panel.apply(&message)?` で更新します。既存の `&mut egui::Ui` を `show(ui, &panel, "main")` に渡し、返った JSON オブジェクトをそれぞれ提供元に転送します。[eframe の例](egui/examples/panel.rs)
- **GPUI 0.2.2** では `gpui_component` とアセットを初期化し、ホストを `Root` で包みます。`show(&panel, "main", "producer-panel", on_message)` をマウントし、コールバックが受け取った JSON を提供元に転送します。兄弟のマウントには異なる固定 ID を渡してください。ダイアログの表示レイヤーは example の構成を参照してください。[GPUI の例](gpui/examples/gpui_panel.rs)

## C++ ホストに組み込む

Qt の example には CMake 3.19 以降、C++17 コンパイラ、pkg-config、JsonCpp、および Qt 6 Widgets・Concurrent・Multimedia の開発パッケージ が必要です。Dear ImGui を使う場合は GLFW 3 と OpenGL の開発ファイルをインストールし、Dear ImGui のソースディレクトリを `IMGUI_DIR` に指定します。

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

Qt のみをビルドする場合は `IMGUI_DIR` を省略し、Dear ImGui のみの場合は `-DBUILD_QT=OFF` を指定します。Cargo のターゲットディレクトリを変更している場合は `OMOCHI_RENDERER_FFI` に実際の共有ライブラリのパスを指定してください。

既存のアプリでは Rust の共有ライブラリをリンクし、ヘッダーをインクルードして提供元ごとに `omochi::Panel` を保持します。メッセージを受け取るたびに `apply(json)` を1回呼び、拒否された入力は `std::invalid_argument` を捕捉して報告できます。配布時には共有ライブラリを対象環境の動的ローダーが見つけられる場所に配置します。[panel.hpp](cpp/panel.hpp)

- **Qt Widgets** ではホストのレイアウトに `QtPanel` を追加し、サーバーの更新を適用したら `refresh()` を呼びます。[Qt の例](cpp/qt.cpp)
- **Dear ImGui** では `imgui_panel.hpp` をインクルードし、各フレームで現在の ImGui ウィンドウ内から `omochi::draw(panel, "main")` を呼びます。戻り値の optional に JSON が含まれていれば、提供元に転送します。コンテキスト、GLFW/OpenGL バックエンド、フレームの描画はホストが管理します。[imgui_panel.hpp](cpp/imgui_panel.hpp) · [Dear ImGui の例](cpp/imgui.cpp)

同じパネルの同じ Surface を1つの ImGui ウィンドウ内の2箇所に表示する場合は、クリックした側のボタンが反応するよう、表示箇所ごとに異なる固定 ID を指定します。

```cpp
for (const char *mount : {"sidebar", "inspector"}) {
  ImGui::PushID(mount);
  auto action = omochi::draw(panel, "main");
  ImGui::PopID();
  if (action)
    send_to_producer(*action);
}
```

## Rust SDK と egui で Action を往復させる

```sh
cargo run --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-egui --example sdk
cargo test --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-core -p omochi-renderer-egui
```

SDK のサンプルアプリはローカルな文字列の値を宣言し、**Run** の入力にバインドします。egui のボタンを押すと `sourceComponentId: "x616374696f6e3a72756e"` と `context.input: "Done"` を含む Action が返ります。SDK のハンドラーが状態を更新し、同じ Surface のコンポーネント差分を返します。プラグインと Wasm ホストの統合には、この往復を記録した fixture を利用できます。[SDK の例](egui/examples/support/sdk.rs) · [メッセージと Action の記録](../../spec/fixtures/native-renderer-sdk.json)

ヘッドレスの往復テストでは egui にポインターの押下と解放を送り、表示テキストとメッセージ列全体を確認します。比較時に揃えるのはタイムスタンプだけです。共通パネルのテストでは静的 fixture、不正な入力を受けた後の操作と、次の有効な更新による復帰を確認します。
