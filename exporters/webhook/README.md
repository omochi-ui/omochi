# Webhook inbox

Receive GitHub pushes and Grafana Alerting notifications in one A2UI service.
Install with Python 3.11+ from the repository root:

```sh
python -m venv .venv-webhook
. .venv-webhook/bin/activate
pip install ./exporters/webhook
```

The package depends on the Omochi Python SDK. For an unreleased checkout install
`./packages/sdk/python` in the same pip command (Rust is required to build its
local IPC adapter). On Windows activate the venv under `Scripts`.

Set `GITHUB_WEBHOOK_SECRET` to the secret configured in the GitHub webhook and
`GRAFANA_WEBHOOK_TOKEN` to the Grafana contact point's bearer credential. For a
local trial, generate disposable values in the shell that starts the service:

```sh
export GITHUB_WEBHOOK_SECRET="$(python -c 'import secrets; print(secrets.token_hex(32))')"
export GRAFANA_WEBHOOK_TOKEN="$(python -c 'import secrets; print(secrets.token_hex(32))')"
omochi-webhook
```

The listener defaults to `127.0.0.1:8765`. For a remote sender, terminate HTTPS
at your reverse proxy and forward the original request body and auth headers.
Set `--port` or `--host` to choose the listening address.

| Sender  | Endpoint      | Configuration                                                                                                                      |
| ------- | ------------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| GitHub  | POST /github  | JSON push events. The receiver checks X-Hub-Signature-256 against HMAC-SHA256 of the exact body and requires X-GitHub-Event: push. |
| Grafana | POST /grafana | Default webhook JSON. Configure HTTP authorization scheme Bearer and the matching token.                                           |

Start `omochi-ui hub` on the same machine and open its printed URL. Add a panel
from **Webhook inbox** → **main** to a board. For a standalone preview, stop
the running webhook receiver to release port 8765. Start the exporter with
`omochi-ui dev --port 5557 -- omochi-webhook --stdio` and, in a second terminal, run
`bun run --filter @omochi-ui/dev-server dev` from a built checkout. Open the
preview URL printed by the bridge (see [preview setup](../../packages/dev-server/README.md)). A custom host can spawn `omochi-webhook --stdio`, consume its A2UI
JSONL on stdout and write Actions to stdin.

To send three deliveries from the same shell, start the receiver in the
background or export the same credentials in a second shell:

```sh
python exporters/webhook/examples/send.py
```

Select the GitHub receipt for the commit summary and compare link. Select the
Grafana firing or resolved receipt to see each alert's state, labels and
description. Each accepted delivery creates one receipt; selecting a receipt
updates the shared service view for all connected clients. The last 100
deliveries are kept in memory until exit. Retries count as separate deliveries.
A successful POST returns 202. The receiver rejects invalid authentication
(401), malformed or unsupported notifications (400), compressed input (415)
and bodies over 64 KiB (413). Arrays accept up to 100 commits or alerts,
with up to 64 labels per alert. Text fields are bounded (4,096 characters,
256 for titles and ref names).

**Renderer contract.** A2UI v0.9 Basic Catalog, Column, Text and Button.
Text is literal, with a Markdown link for a supplied HTTPS comparison URL.
There are no data-path bindings. A button emits `select` with the numeric
receipt ID in `action.context.input`. The SDK produces the initial surface
and incremental component updates. Both transports publish the same A2UI.

See the [shared compatibility fixtures and test commands](../README.md#compatibility-checks).
