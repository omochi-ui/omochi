---
title: "Exporterでビューを公開する"
description: "Webhookの受信履歴、PyTorchの学習指標、エージェントの承認画面をOmochi Dashboardで表示する"
sidebar:
  order: 9
---

Exporterは別のツールのデータをA2UIのSurfaceとして公開します。ローカルで使うには、[Omochi Dashboard](../dashboards/)とExporterを同じマシンの同じOSユーザーで起動します。Dashboardでボードを開き、**ビューを追加**からExporterのサービスとSurfaceを選びます。

## Webhook inbox

GitHubのpushイベントとGrafana Alertingの通知を **Webhook inbox → main** に集めます。受信履歴を選ぶと詳細が表示されます。直近100件がメモリに保存され、選択中の履歴は接続中の閲覧者に共有されます。

SDKのローカルトランスポートをビルドするためにRustを用意し、リポジトリのルートからPython 3.11以上の環境へインストールします。

```sh
python -m pip install ./packages/sdk/python ./exporters/webhook
```

`GITHUB_WEBHOOK_SECRET` と `GRAFANA_WEBHOOK_TOKEN` の両方を設定し、`omochi-webhook` を起動します。既定の待ち受け先は `127.0.0.1:8765` です。GitHubは署名付きのJSONでpushイベントを `/github` に送ります。GrafanaはBearerトークンを付けて通知を `/grafana` に送ります。送信元の設定やローカルでのサンプル送信は[Webhook inboxの手順](https://github.com/omochi-ui/omochi/tree/main/exporters/webhook)を参照してください。

## PyTorchの学習指標

学習ループからエポックごとの損失などの指標を公開します。SDKのローカルトランスポートをビルドするためにRustを用意し、既存のPython 3.11以上のPyTorch環境にインストールします。

```sh
python -m pip install ./packages/sdk/python ./exporters/pytorch
```

各エポックの終わりに、学習ループで計算済みの指標を `omochi_torch.report` に渡します。ボードには **Training** のSurfaceを追加します。処理時間を渡すと **Step timing** が、GPU使用率とメモリを取得できる場合は **GPU** が使えます。保存したボードを次回の学習でも使うには `OMOCHI_TORCH_RUN_ID` を固定します。同時に実行する学習には個別のIDを指定してください。[PyTorch Exporterの手順](https://github.com/omochi-ui/omochi/tree/main/exporters/pytorch)にCPU・CUDA環境の例があります。

## Agent Approval

Codex・Claude Code・Cursor・OpenCodeから届くツール実行リクエストを確認できます。LinuxまたはmacOSでBunとRustを用意し、リポジトリのルートから模擬リクエストを試します。

```sh
bun install --frozen-lockfile
bun run build
bun run omochi-ui up --open exporters/agent-approval/omochi.toml
```

別のターミナルで `bun run exporters/agent-approval/demo.ts` を実行し、**Approve** と **Reject** を試します。デモでは模擬リクエストが届き、画面に表示されたコマンドは実行されません。実際のリクエストを受けるには、[Agent Approvalの手順](https://github.com/omochi-ui/omochi/tree/main/exporters/agent-approval)に従って各エージェントのフックを設定します。サービスが利用できない場合や、5分以内に応答しない場合は、エージェントの通常の権限処理に戻ります。

## WebhookやPyTorchを標準入出力で接続する

Webhook inboxでは `omochi-webhook --stdio` を使います。PyTorchでは学習プロセスの環境変数に `OMOCHI_TORCH_STDIO=1` を設定します。どちらもA2UI v0.9 Basic CatalogのメッセージをJSONLで出力します。Webhook inboxは受信履歴を選んだときのActionを標準入力から読み取り、PyTorchは更新を送るだけです。[開発プレビュー](../../reference/cli/#dev)で表示するか、[自分のレンダラー](../renderers/)にメッセージを渡します。
