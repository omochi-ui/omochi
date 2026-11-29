---
title: "Publish views with Exporters"
description: "Add Webhook receipts, PyTorch training metrics, and agent approvals to Omochi Dashboard."
sidebar:
  order: 9
---

An Exporter turns data from another tool into A2UI surfaces. Start [Omochi Dashboard](../dashboards/) and run the Exporter on the same machine as the same OS user for a local setup. In the Dashboard, open a board and use **Add view** to select a surface from the Exporter's service.

## Webhook inbox

Collect GitHub push events and Grafana Alerting notifications in **Webhook inbox → main**. Select a receipt to inspect its details. The receiver keeps the latest 100 deliveries in memory, and the selected receipt is shared by connected viewers.

From the repository root, install into a Python 3.11+ environment with Rust available to build the SDK's local transport:

```sh
python -m pip install ./packages/sdk/python ./exporters/webhook
```

Set both `GITHUB_WEBHOOK_SECRET` and `GRAFANA_WEBHOOK_TOKEN`, then start `omochi-webhook`. The listener defaults to `127.0.0.1:8765`. GitHub sends JSON push events to `/github` with a signed body. Grafana sends webhook notifications to `/grafana` with a bearer token. The [Webhook inbox walkthrough](https://github.com/omochi-ui/omochi/tree/main/exporters/webhook) shows sender configuration and how to send example notifications locally.

## PyTorch training

Publish epoch loss and other metrics from your training loop. Install the Exporter in the existing Python 3.11+ PyTorch environment, with Rust available to build the SDK's local transport:

```sh
python -m pip install ./packages/sdk/python ./exporters/pytorch
```

Call `omochi_torch.report` at the end of each epoch with metrics your loop already computes. Add the **Training** surface to your board. **Step timing** appears when you supply measurements. **GPU** appears when the Exporter can sample GPU utilization and memory. Set `OMOCHI_TORCH_RUN_ID` to reconnect a saved board across runs and give concurrent runs distinct IDs. See the [PyTorch Exporter walkthrough](https://github.com/omochi-ui/omochi/tree/main/exporters/pytorch) for examples, including CPU and CUDA setups.

## Agent Approval

Review incoming tool calls from Codex, Claude Code, Cursor, or OpenCode. On Linux or macOS with Bun and Rust, try the simulated requests from the repository root:

```sh
bun install --frozen-lockfile
bun run build
bun run omochi-ui up --open exporters/agent-approval/omochi.toml
```

In another terminal, run `bun run exporters/agent-approval/demo.ts` and try **Approve** and **Reject**. The demo sends simulated requests without executing the displayed commands. For real requests, use the [Agent Approval setup guide](https://github.com/omochi-ui/omochi/tree/main/exporters/agent-approval) to configure the hooks for your agent. When the service is unavailable or five minutes pass without a decision, the agent falls back to its normal permission handling.

## Connect Webhook or PyTorch over stdio

Use `omochi-webhook --stdio` for Webhook inbox or set `OMOCHI_TORCH_STDIO=1` in the training process's environment. Both stream A2UI v0.9 Basic Catalog messages as JSONL. Webhook inbox reads Actions from stdin when a receipt is selected. PyTorch only sends updates. Use the [development preview](../../reference/cli/#dev) or pass these messages to your [own renderer](../renderers/).
