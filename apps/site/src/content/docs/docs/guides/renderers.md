---
title: "A2UIレンダラーを組み込む"
description: "ReactやネイティブのウィンドウにA2UIを描画し、プラグインやWasmアプリを動かす"
sidebar:
  order: 8
---

自分のWebアプリやデスクトップアプリにSurfaceを組み込むには、A2UIの更新をレンダラーに渡し、Actionを公開元に返します。このページのサンプルはソースのチェックアウトから実行でき、HubやGatewayは不要です。標準入出力で通信する単一アプリをブラウザーで確認するには、[`omochi-ui dev`](../../reference/cli/#dev)を使います。

## Reactアプリに描画する

リポジトリのルートで、直接接続のサンプルをビルドして起動します。

```sh
bun install --frozen-lockfile
bun run --filter @omochi-ui/core build
bun run --filter @omochi-ui/sdk build
bun run --filter @omochi-ui/renderer build
bun run example:direct
```

**http://127.0.0.1:5178/** を開いて **Increment** を押します。既定ではTypeScript SDKとレンダラーがブラウザー内で動き、`CallbackTransport`でメッセージをやり取りします。接続を介して同じ画面を試すには、別のターミナルで `bun run example:direct:server` を実行し、画面で **WebSocket** を選びます。ブラウザーはViteを経由してループバックの5558番ポートにあるSDKのWebSocketサーバーに接続します。どちらの場合も **Toggle details** で2つ目のSurfaceを削除・再作成できます。

自分のReactアプリでは、接続ごとにレンダラーを1つ作ります。受信したA2UIのバッチを順番に適用し、クライアントメッセージを同じ接続へ返します。以下は、`send`を持つ接続から受信ハンドラーにバッチが渡される場合の例です。

```tsx
import { createA2uiRenderer, RendererSurface } from "@omochi-ui/renderer/a2ui";
import { resourceCatalog } from "@omochi-ui/renderer";
import "@omochi-ui/renderer/styles.css";

const renderer = createA2uiRenderer({
  catalogs: [resourceCatalog],
  onMessage: (message) => connection.send(message),
});

// 受信ハンドラー内:
renderer.apply(messages);

// Reactツリー内:
<RendererSurface renderer={renderer} surfaceId="main" />;
```

切断した場合や、スナップショットの適用中に `apply` が例外を投げた場合は、`renderer.reset()` を呼び、新しいスナップショットを受け取ってから操作を再開します。終了時は `renderer.close()` を呼びます。`omochi://resources/…` のURIには、ビューが読み込めるURLへ変換する `resolveResource` コールバックを渡します。[サンプルコード](https://github.com/omochi-ui/omochi/tree/main/examples/direct-renderer)と[SDK・レンダラーの移行ガイド](https://github.com/omochi-ui/omochi/blob/main/docs/migrations/sdk-renderer-separation.md)も参照してください。

## 編集中の値を保つ

レンダラーは Surface ごとに、最後に受理したサーバー値と手元の下書きを分けて保持します。画面と Action は両方を反映した値を使います。再接続用のスナップショットには受理したサーバー値だけが入ります。Action を送信した時点では下書きは残ります。

たとえば行 A の選択を `[a,b]` から `[a,c]` に変更し、サーバーが先頭だけを `d` に更新すると、画面と送信値は `[d,c]` になります。同じ位置の行が B に切り替わると、A の入力を破棄して `[d,b]` を使います。各行に安定した `id` を付けてください。

ほかの入力欄の下書きを保つには、変更した葉のパスだけを更新します。サーバーが親を置換すると、その配下の下書きが消えます。同じパスに遅れて届いた更新も適用されます。確認画面へ移るときは、値を初期化せずに部品だけを切り替えます。

## ネイティブのウィンドウにパネルを埋め込む

egui・GPUI・Qt Widgets・Dear ImGuiはA2UI 1.0 Basic Catalogを描画します。ウィンドウ、イベントループ、接続はホストが管理します。公開元ごとにパネルを1つ用意し、JSONの更新を順番に適用して、ActionをSurfaceの公開元へ返します。

ビルドに必要なグラフィックス関連の依存関係を導入したLinux x86_64のデスクトップで、eguiのサンプルを試せます。Catalog全体のデモは `--example sdk` を `--example panel -- --catalog` に置き換えて起動します。

```sh
cargo run --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-egui --example sdk
```

**Run** を押すとRust SDKにActionが届き、**Ready** が **Done** に変わります。音声・動画の再生には、Qt WidgetsではQt Multimediaを、他の3つのホストではlibmpv ABI 2を使います。依存関係、Catalogの対応内容、RustとC++での組み込み例は[ネイティブレンダラーのガイド](https://github.com/omochi-ui/omochi/blob/main/packages/native-renderer/README.ja.md)を参照してください。

## プラグインのSurfaceを表示する

ホストがプラグインとの通信を管理する場合は、Rustのプラグインアダプターを使います。サンプルではRust SDKで作ったローカル実行ファイルを起動し、A2UIの更新をJSONLで読み取ってActionを標準入力に返します。eguiのビルドに必要な依存関係を導入したLinuxデスクトップで、リポジトリのルートから実行します。

```sh
cargo build --workspace --locked --manifest-path packages/plugin/Cargo.toml
cargo run --locked --manifest-path packages/plugin/Cargo.toml -p omochi-plugin-host
```

1つ目のパネルで **Run** を押します。2つ目のパネルは操作に関係なく進捗を更新します。**Stop plugin** で両方のパネルが消え、ホストは動き続けます。独自のストリームの接続、送信キューが満杯の場合の再試行、プロセス終了時の処理は[プラグインの組み込みガイド](https://github.com/omochi-ui/omochi/tree/main/packages/plugin)を参照してください。

## WasmのGUIアプリをパッケージ化する

Rust SDKの `embedded` 機能でアプリを `wasm32-wasip2` 向けにビルドします。Linux x86_64・Windows x86_64・macOS arm64の各eguiホストが同じWasmコンポーネントを読み込みます。コンポーネントは `omochi:app@0.1.0` を実装し、`initialize` で初期のA2UIメッセージ、`action` で操作後の更新を返します。

```sh
rustup target add wasm32-wasip2
cargo build --locked --release --manifest-path examples/wasm-counter/Cargo.toml --target wasm32-wasip2
```

生成先は `examples/wasm-counter/target/wasm32-wasip2/release/omochi_wasm_counter.wasm` です。[Wasmカウンターの手順](https://github.com/omochi-ui/omochi/tree/main/examples/wasm-counter)に従って対象OSのホストをビルドし、[`omochi pack`](../../reference/cli/#wasm-gui-アプリのパッケージ化)でコンポーネントを同梱します。アプリを起動して **Increment** を押し、カウントが0から1に変わることを確認します。ホストが `app.wasm` を読めるように、出力先をディレクトリごと配布します。メディアを使う場合は、データをデータURIとして埋め込みます。
