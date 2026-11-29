# Omochi Exporters

Exporters are independently packaged applications that publish UI through the
Omochi SDK's LocalServerTransport. They own their domain logic, configuration,
lifecycle, CLI, and tests; Omochi discovers their UI like any other local service.

`agent-approval` is the first exporter. Its package is versioned independently
from SDK/browser releases and is deliberately outside their release workspace.
Run `bun run test:approval` and `bun run test:exporter-package` from the repository root after `bun run build`. From its directory, use
`npm pack --ignore-scripts` to produce a distribution without publishing it.

New exporters should provide a documented service command, a stable service ID,
shutdown handling, a package-local test suite, and any application-specific
integration entrypoints. They do not require changes to the native CLI or utils.

| Exporter      | Source                                               | Start here                                                          |
| ------------- | ---------------------------------------------------- | ------------------------------------------------------------------- |
| Webhook inbox | GitHub pushes and Grafana Alerting notifications     | [Install, send an example and inspect a receipt](webhook/README.md) |
| PyTorch       | One training run, optional GPU and step measurements | [Install and instrument a training loop](pytorch/README.md)         |

![Saved Dashboard with Webhook receipts, training metrics and step timing](screenshots/training-inbox.webp)

## Compatibility checks

[The shared fixture](../spec/fixtures/exporters.json) contains the same A2UI
v0.9 Basic Catalog messages for the standalone renderer and Dashboard. The
Python tests check the fixture against each exporter's SDK output. The web
test renders both streams, clicks a receipt and checks the Action against
the SDK fixture. The GPU values in the fixture are deterministic samples.

Run these checks from the repository root after installing both exporters and
PyTorch in a test environment:

```sh
python -m unittest discover -s exporters/webhook/tests -v
python -m unittest discover -s exporters/pytorch/tests -v
bun install --frozen-lockfile
bun run --filter @omochi-ui/core build
bun run --filter @omochi-ui/renderer build
bun test packages/hub-ui/test/exporter-fixtures.test.ts
```
