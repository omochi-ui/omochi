# omochi-ui

English · [Japanese](README.ja.md)

Attach interactive browser UIs to Python, TypeScript, and Rust programs.
Define state, actions, and views in your application's language.
Arrange views from multiple apps in one dashboard.

## Migrating to A2UI 1.0

This release cannot communicate with v0.9. Upgrade services, Gateway, Hub and renderers together.

Native panels and plugins in [#43](https://github.com/omochi-ui/omochi/pull/43) only support v0.9. Upgrade those hosts, plugins and their producers to the 1.0 release together.

For Web and Flutter clients connected through Gateway and Hub, you can upgrade in stages.

1. Install the dual-version build from #43 on the SDK, Gateway, Hub and renderer first.
2. Switch all producers to 1.0. Regenerate custom catalog bindings and explicitly bind submitted fields in the button event’s `context.input`. Actions no longer include the entire data model.
3. Deploy the 1.0-only release at both ends, remove legacy version settings and reconnect services to recreate their surfaces.

[Supported features and migration details](spec/a2ui-v1.md)

## How it fits together

```mermaid
flowchart LR
  App["Your app<br/>Python / TypeScript / Rust SDK"]
  Utils["Utilities<br/>Commands, logs, health checks, MCP"]
  Gateway["Gateway<br/>Shares apps on a machine"]
  Hub["Hub<br/>Dashboards and sharing"]
  Browser["Browser dashboard<br/>Local or hosted"]

  subgraph NativeApp["Mobile / desktop app"]
    EmbeddedHub["Embedded Hub"]
    Flutter["Flutter / a2ui_flutter"]
  end

  App <--> Gateway
  Utils <--> Gateway
  Gateway <--> Hub
  Hub <--> Browser
  Gateway <--> EmbeddedHub
  EmbeddedHub <--> Flutter
  Hub <-->|"Owner / share"| Flutter
```

Connections carry view updates and user actions. `omochi-ui hub` starts a local
Gateway automatically. The Flutter app can use its embedded Hub or connect to
an external Hub.

## Open Omochi Dashboard

On Linux, macOS or Windows 11 with Node.js 22+:

```sh
npx @omochi-ui/cli hub
```

Open http://127.0.0.1:5555/ and add views from running apps.

[Dashboard walkthrough for viewers and service providers](https://omochi.fyi/en/docs/guides/dashboards/) ·
[Utilities](https://omochi.fyi/en/docs/guides/utils/)

## Add a UI to your program

Follow the [SDK guide](https://omochi.fyi/en/docs/guides/sdks/),
or install the integration skill for your coding agent:

```sh
npx skills add omochi-ui/omochi --skill omochi-integrate
```

## Develop from source

From a repository checkout, with Bun 1.4.3+ and stable Rust:

```sh
bun install --frozen-lockfile
bun run quickstart
```

[Contributing](CONTRIBUTING.md) ·
[Architecture](docs/architecture.md) ·
[Specifications](spec/README.md)

## License

[Apache-2.0](LICENSE)

## SDK and renderer without a Hub

See [direct-renderer](examples/direct-renderer/README.md) for browser-local and
WebSocket compositions. The renderer accepts A2UI messages independently of the
SDK runtime. See the [migration guide](docs/migrations/sdk-renderer-separation.md)
for changed imports and [Exporters](exporters/README.md) for standalone apps such
as Agent Approval.
