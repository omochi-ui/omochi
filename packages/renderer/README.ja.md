# レンダラー

[English](README.md)

`@omochi-ui/renderer` は A2UI のメッセージを直接受け取ります。
React 用のカタログとクライアントメッセージを送信するコールバックを渡します。
Omochi SDK、Hub 接続、サービス検出クライアント、ダッシュボードへの依存はありません。

```tsx
import { createA2uiRenderer, RendererSurface } from '@omochi-ui/renderer';

const renderer = createA2uiRenderer({
  catalogs,
  onMessage: message => connection.send(message),
});
connection.onMessages(messages => renderer.apply(messages));
// <RendererSurface renderer={renderer} surfaceId="main" /> を描画します。
// 切断時には renderer.reset()、利用終了時には renderer.close() を呼びます。
```

`apply` は同期的に動作し、処理中のエラーを呼び出し元に伝えます。
一括適用の途中で失敗すると、適用済みの変更が残る場合があります。
再生が失敗した場合は、操作の受け付けを再開する前に接続側で `reset()` を呼びます。
単体のレンダラーは空でない Surface ID を受け付け、そのまま保持します。

A2UI 1.0 で初期データや部品を含む Surface の作成に失敗した場合は、同じ ID で再試行できます。
1 つの Surface に展開できる部品は、ルート、繰り返し参照される子、テンプレートの行を含めて
最大 10,000 個です。レンダラーは作成、部品の更新、データの差分適用の前に展開後のツリーを検査します。

A2UI 1.0 のデータ更新では `value` が必須で、ルートにはオブジェクトを指定します。
オブジェクトの項目に `null` を送ると、その項目が削除されます。`null` を値として保持する場合は
親オブジェクトを置き換えます。配列から要素を取り除く場合は配列全体を置き換えます。
配列のインデックスの上限は 10,000 です。1 回の差分適用でパス上に作成できる空き要素は
合計 100,000 個までで、値は JSON の `null` になります。オブジェクトの数字のキーは配列のインデックスとして扱いません。

各更新は `renderer.apply()` に 1 回だけ渡します。レンダラーは未送信の編集も含む現在のモデルに差分を適用します。
以前ホスト側で差分を処理していた場合は、二重適用を防ぐため、その処理と委譲オプションを削除します。

付属のリソースカタログでは、Basic Catalog の Button に Omochi のオブジェクトや `null` を入力として渡せます。
独自カタログの部品では、そのスキーマが定める操作のプロパティを保持します。

アプリ固有の方法でメディアの URI を解決する場合は、`RendererSurface` または `SurfaceView` に
`resolveResource` を渡します。画像の読み込みを制限するには `imageScope` と `scopedImages` を指定します。
サービス URL の構築とネットワーク接続の管理はホスト側で行います。
`createResourceCatalog('url' | 'scoped')` で通常のメディア表示または制限付き画像表示を選び、アクセス権はアプリ側で管理します。

Hub 専用のセッション処理は `packages/hub-ui/src/renderer` に移動しました。
旧 URL フック、LiveSession コントローラー、WebSocket クライアントのエクスポートは終了しました。
アプリで接続を管理し、受信した A2UI メッセージを `createA2uiRenderer` で作成したレンダラーに渡してください。
使用例は `examples/direct-renderer` と移行ガイドを参照してください。
