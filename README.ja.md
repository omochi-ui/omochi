# omochi-ui

[English](README.md) · 日本語

Python・TypeScript・Rustのプログラムに、ブラウザーで操作できるUIを追加できます。
アプリケーションの言語で状態・アクション・ビューを定義し、
複数のアプリのビューを1つのダッシュボードにまとめられます。

## A2UI 1.0 への移行

この版は v0.9 と通信できません。サービス、Gateway、Hub、レンダラーを一緒に更新してください。

[#43](https://github.com/omochi-ui/omochi/pull/43) のネイティブパネルとプラグインは v0.9 系だけに対応しています。ホスト、プラグイン、送信側を同時に 1.0 専用版に更新してください。

Gateway と Hub を経由して Web・Flutter で表示する場合は段階的に切り替えられます。

1. SDK、Gateway、Hub、レンダラーに両バージョン対応の #43 を導入します。
2. すべての送信側を 1.0 に切り替えます。カスタムカタログのバインディングを再生成し、送信する入力値をボタンのイベントの `context.input` に明示します。データモデル全体は自動送信されません。
3. 1.0 専用版を両端に導入し、旧版の明示設定を取り除きます。サービスを再接続して画面を作り直してください。

[対応範囲と仕様の詳細（英語）](spec/a2ui-v1.md)

## 全体の仕組み

```mermaid
flowchart LR
  App["アプリ<br/>Python / TypeScript / Rust SDK"]
  Utils["ユーティリティー<br/>コマンド・ログ・ヘルスチェック・MCP"]
  Gateway["Gateway<br/>端末上のアプリを公開"]
  Hub["Hub<br/>ダッシュボードと共有を管理"]
  Browser["ブラウザーダッシュボード<br/>ローカルまたはホストされたサイト"]

  subgraph NativeApp["モバイル・デスクトップアプリ"]
    EmbeddedHub["内蔵Hub"]
    Flutter["Flutter / a2ui_flutter"]
  end

  App <--> Gateway
  Utils <--> Gateway
  Gateway <--> Hub
  Hub <--> Browser
  Gateway <--> EmbeddedHub
  EmbeddedHub <--> Flutter
  Hub <-->|"オーナー・共有接続"| Flutter
```

接続を通じてビューの更新とユーザー操作をやり取りします。
`omochi-ui hub`はローカルGatewayを自動起動します。
Flutterアプリは内蔵Hubを使うか、外部Hubへ接続できます。

## Omochi Dashboardを開く

Linux・macOS・Windows 11とNode.js 22以上で起動します。

```sh
npx @omochi-ui/cli hub
```

http://127.0.0.1:5555/ を開き、実行中のアプリのビューを追加してください。

[利用者・サービス提供者向けDashboardガイド](https://omochi.fyi/docs/guides/dashboards/) ·
[ユーティリティー](https://omochi.fyi/docs/guides/utils/)

## プログラムにUIを追加する

[SDKガイド](https://omochi.fyi/docs/guides/sdks/)に従うか、
コーディングエージェント用の連携スキルをインストールします。

```sh
npx skills add omochi-ui/omochi --skill omochi-integrate
```

## ソースから開発する

Bun 1.4.3以上と安定版Rustを用意し、リポジトリーのcheckoutで実行します。

```sh
bun install --frozen-lockfile
bun run quickstart
```

[コントリビュート](CONTRIBUTING.md) ·
[アーキテクチャ](docs/architecture.md) ·
[仕様一覧](spec/README.md)

## ライセンス

[Apache-2.0](LICENSE)

## HubなしでSDKとrendererを使う

[直接接続例](examples/direct-renderer/README.md)には、ブラウザー内とWebSocketの2構成があります。
rendererはSDKのAppやRuntimeを参照せず、A2UIメッセージで接続します。
import先の変更は[移行ガイド](docs/migrations/sdk-renderer-separation.md)、
Agent Approvalなどの独立アプリは[Exporters](exporters/README.md)を参照してください。
