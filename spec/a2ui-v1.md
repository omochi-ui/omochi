# A2UI 1.0 migration

Tracking [Omochi #13](https://github.com/omochi-ui/omochi/issues/13).
Use [upstream 43b758d](https://github.com/a2ui-project/a2ui/tree/43b758dfc0a0b8da2b394d3e7a37301b651eedfa/specification/v1_0)
as the protocol baseline. Run `sha256sum -c /path/to/omochi/spec/a2ui-v1.sha256`
in that checkout to verify both message schemas, common types and Basic Catalog.
The release artifacts can lag this revision.

## Dependency probe (2026-12-17)

At Omochi ada0bf5, use a clean copy to keep the released lockfiles intact.
Run `bun install`, `bun run build:web` and
`bun run --filter @omochi-ui/core --filter @omochi-ui/renderer test` with
loopback access. Bun 1.4.3 produced these results.

| Web Core / React / Markdown-it | Build | Core | Renderer |
| --- | --- | --- | --- |
| 0.15.0 / 0.15.0 / 0.2.2 | pass | 53 pass | 34 pass, 2 skipped |
| 0.18.0 / 0.17.1 / 0.2.6 | pass | 53 pass | 32 pass, 2 failures, 2 skipped |

Pin Web Core in both core and renderer. Resolve both regressions in
`packages/renderer/test/expressions.test.ts` before switching. A missing
reference allowed an extra action and the nested function argument test
failed. Run the skipped Python and native integrations separately.

In `apps/mobile`, replacing genui ^0.10.4 and a2ui_core ^0.1.1 with
a2ui_flutter 0.7.0 and a2ui_core 0.11.0 resolved via `flutter pub get`
on Flutter 3.47.9 and Dart 3.13.7 (material_ui 1.14.0).
After substituting a2ui_flutter/a2ui_flutter.dart for genui/genui.dart,
`flutter analyze --no-pub` and `flutter build bundle --no-pub` failed.
Port SurfaceController, ChatMessage, Surface and client functions to the new
Core and Flutter APIs. Include integration tests and custom widgets in the port.

Keep v0.9 as the default until both renderers, the three SDKs and native
transport pass mixed-version, replay and authorization tests.
