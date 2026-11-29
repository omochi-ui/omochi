# ネイティブアプリに A2UI パネルを組み込む

[English](README.md)

ホストが所有するウィンドウに Surface を表示できます。A2UI v0.9 の JSON オブジェクトを1件ずつパネルに渡し、ホストのレイアウト内に描画します。操作時に返る Action は画面の提供元に渡してください。ウィンドウ、イベントループ、接続、パネルの寿命はホストが管理します。Hub や Gateway は必要に応じて利用できます。

提供元ごとにパネルを分けてください。各 Action の `metadata.a2uiClientDataModel.surfaces` には、その提供元が `sendDataModel: true` で作成した Surface の現在のデータモデルが入ります。

Basic Catalog のうち、縦に並べる `Column`、固定文字列または絶対パスで文字列を参照する `Text`、子に Text を持ち名前付きイベントを返す `Button` に対応します。共通の Rust コアは SDK のスナップショット処理を使ってコンポーネントとデータの差分を適用します。親と子は別々の更新で送れます。未定義の子は定義が届くと表示されます。同じ子を複数箇所から参照すると、それぞれの位置に表示されます。1回の更新でたどるコンポーネントは最大100,000件です。

イベントの context には JSON の値と絶対パス参照を使えます。クリック時に RFC 3339 形式の UTC タイムスタンプが付きます。Text の参照先が文字列になるまでは、ラベルは空になります。context の参照先が存在しない間はボタンが無効になり、明示的な JSON の `null` はそのまま送信されます。空でない `checks` を持つボタンは、条件を評価できないためエラーになります。パネルは表示用の任意属性を含む Basic Catalog のコンポーネント属性を検証します。アクセシビリティ用のラベルと説明には固定文字列と絶対パス参照を使えます。描画には各ホストのスタイルを使います。不正なメッセージを渡すとエラーが返り、直前の表示と操作は維持されます。Surface を削除するには `deleteSurface` を送り、提供元の終了時にはパネルを破棄できます。

## Linux で example を起動する

Linux x86_64 デスクトップで、リポジトリのルートから次のコマンドを実行します。Rust の example には現行の安定版 Rust、C/C++ のビルド環境、`pkg-config`、ウィンドウシステムとグラフィックスの開発ライブラリが必要です。GPUI 0.2.2 は Vulkan、fontconfig/FreeType、libxkbcommon、Wayland、XCB も使用します。example の依存バージョンはロックファイルに記録しています。

```sh
manifest=packages/native-renderer/Cargo.toml
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-egui --example panel
cargo run --locked --manifest-path "$manifest" -p omochi-renderer-gpui --example gpui_panel
```

4つの example は同じ入力 JSON と期待する Action を使用します。ホストのボタンを押すとホスト自身のカウントが増えます。**Run** を1回押すと標準出力に Action が1件出力され、ホストが fixture の `updateDataModel` を適用して **Ready** が **Done** に変わります。[共通 fixture](../../spec/fixtures/native-renderer.json)

下の画像は Linux x86_64 上で各ホストの起動時と両方のボタンを1回ずつ押した後を撮影したものです。各ホストから、送信元コンポーネントが `run` の v0.9 Action が1件出力されました。

![egui、GPUI、Qt Widgets、Dear ImGui の各画面で、操作前は Ready と 0、操作後は Done と 1 が表示されている。](evidence/linux-hosts.png)

- **egui 0.37** では `packages/native-renderer/egui` をパス依存に追加します。ホストが `omochi_renderer_egui::Panel` を所有し、`panel.apply(&message)?` で更新します。既存の `&mut egui::Ui` を `show(ui, &panel, "main")` に渡し、返った JSON オブジェクトをそれぞれ提供元に転送します。[eframe の例](egui/examples/panel.rs)
- **GPUI 0.2.2** では `packages/native-renderer/gpui` をパス依存に追加します。既存ビューの子に `view(&panel, "main", "producer-panel", on_button)` を追加します。複数の提供元が同じ Surface ID やコンポーネント ID を使う場合も、ホストは各パネルの表示位置に、兄弟要素の中で一意な固定 ID を渡してください。クリック時に現在のパネルの `panel.action("main", id)` で Action を取り出し、応答を適用したらビューのコンテキストに変更を通知します。[GPUI の例](gpui/examples/gpui_panel.rs)

## C++ ホストに組み込む

Qt の example には CMake 3.19 以降、C++17 コンパイラ、Qt 6 Widgets が必要です。Dear ImGui を使う場合は GLFW 3 と OpenGL の開発ファイルをインストールし、Dear ImGui のソースディレクトリを `IMGUI_DIR` に指定します。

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

Qt のみをビルドする場合は `IMGUI_DIR` を省略し、Dear ImGui のみの場合は `-DBUILD_QT=OFF` を指定します。Cargo のターゲットディレクトリを変更している場合は `OMOCHI_RENDERER_FFI` に実際の共有ライブラリのパスを指定してください。

既存のアプリでは Rust の共有ライブラリをリンクし、ヘッダーをインクルードして提供元ごとに `omochi::Panel` を保持します。メッセージを受け取るたびに `apply(json)` を1回呼び、拒否された入力は `std::invalid_argument` を捕捉して報告できます。配布時には共有ライブラリを対象環境の動的ローダーが見つけられる場所に配置します。[panel.hpp](cpp/panel.hpp)

- **Qt 6 Widgets** ではパネル、Surface ID、Action コールバックを渡して `QtPanel` をレイアウトに追加します。更新の適用に成功したら `refresh()` を呼びます。ラベルとボタンに QWidget を使うため Qt Widgets だけで描画できます。[QtPanel](cpp/qt_panel.hpp) · [Qt の例](cpp/qt.cpp)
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

SDK のサンプルアプリはローカルな文字列の値を宣言し、**Run** の入力にバインドします。egui のボタンを押すと `sourceComponentId: "action:run"` と `context.input: "Done"` を含む Action が返ります。SDK のハンドラーが状態を更新し、同じ Surface のコンポーネント差分を返します。プラグインと Wasm ホストの統合には、この往復を記録した fixture を利用できます。[SDK の例](egui/examples/support/sdk.rs) · [メッセージと Action の記録](../../spec/fixtures/native-renderer-sdk.json)

ヘッドレスの往復テストでは egui にポインターの押下と解放を送り、表示テキストとメッセージ列全体を確認します。比較時に揃えるのはタイムスタンプだけです。共通パネルのテストでは静的 fixture、不正な入力を受けた後の操作と、次の有効な更新による復帰を確認します。
