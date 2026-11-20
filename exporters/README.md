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
