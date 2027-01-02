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

## Breaking change and rollout

TypeScript, Python, Rust, native utilities, Gateway, Hub, Web and Flutter
support only the wire version `"1.0"`. A v0.9 frame is rejected, including
when it targets a live 1.0 surface. There is no fallback or negotiation.

The native Panel and plugin paths in [PR #43](https://github.com/omochi-ui/omochi/pull/43)
speak only v0.9 variants. Upgrade the native host, the plugin and their
publishers together, including the return path for Actions.

For Web and Flutter, first deploy the dual-version SDKs, Gateway, Hub and
renderers from #43. Switch each producer to 1.0 once every consumer of
its surfaces accepts 1.0. Then deploy the 1.0-only release.
Remove explicit legacy version settings. A rollback to v0.9 requires
compatible binaries on both sides. Reconnect services to recreate their
surfaces after changing versions.

SDK declarations keep IR v2. The standard catalog ID and generated common
type references now use `v1_0`. Regenerate custom catalog bindings and
check their renderer implementations. For hand-written messages, use
`https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json` for Basic.

| Consumer | Released support | Omochi adapters and limits |
| --- | --- | --- |
| Native Gateway v4, Hub and browser transport | 1.0 | Route by surface version, validate before replay and preserve resource leases |
| Web Core 0.18.0, React 0.17.1, Markdown-it 0.2.6 | 1.0 | Restore missing-reference checks, inline nulls and local drafts. Basic Buttons omit a null `context.input` and retain other context fields. A missing input resolves to null in the handler. |
| a2ui_core 0.11.0, a2ui_flutter 0.7.0, material_ui 1.14.0 | 1.0 | Replace GenUI controllers and widgets, preserve keyed templates, adapt validation, actions and resource access |

Web hosts should pass each update once to `renderer.apply()` and remove any
separate data patch handler and the old delegation option.

Bind submitted fields explicitly in event context. A 1.0 action omits the
legacy full-model metadata. Text headings and List styles use
`@metadata.extensions.omochiHeading` and `omochiListStyle`. TextField
requires a value and regex validation uses `@checks`. These presentation
extensions may be ignored by other renderers.

Check the shared dashboard with `bun run test:dashboard-sharing`, the CLI
with `bun run test:native-renderer` and a Python form with
`bun run test:python-renderer`. Run `flutter test` from `apps/mobile` with
the native bridge built as described in the [mobile README](../apps/mobile/README.md).

## Supported profile

Use `"1.0"` on every message. A new generation may reuse a deleted ID.
Reject an active duplicate, a mismatched update or action, and unknown
versions. A 1.0 delete for an absent surface has no effect. Do not translate
between versions in Gateway v4 or change resources/1. Route client events
only to the owning service and generation under its existing lease.

Local JSONL connections have no generation acknowledgement. On reuse of a
deleted ID, the SDKs' `LocalServerTransport` and the MCP utility's
`LocalTransport` close connections that held the previous generation. Clients
reconnect for a fresh snapshot. A connection also
closes when its deleted-ID history exceeds 1,024 entries or 64 KiB of UTF-8 IDs.
An absent 1.0 delete never contributes to this history.

The TypeScript SDK's WebSocket server follows the same policy. An automatic
Pong does not acknowledge a UI update. On close code 1012, reconnect and
render the fresh snapshot for all surfaces on that socket. Discard pending
actions from the old connection, including clicks waiting for a new render.

Use one default catalog per surface. Use the pinned Basic Catalog by default. Keep custom catalog IDs distinct.
Use the existing child ID, child list, template and event structures.
Do not accept reverse RPC, partial messages or cross-catalog dispatch as
part of this profile.

### Rust button migration

The Rust `ButtonProps` struct is an exception to the public API compatibility
goal in [#13](https://github.com/omochi-ui/omochi/issues/13). The child and action are required,
so replace `action: Some(...)` and `..Default::default()` with the constructor.
Set optional properties on the returned button.

```rust
use omochi_ui::ButtonProps;
use serde_json::json;

let mut button = ButtonProps::new("label", json!({"event":{"name":"ok"}}));
button.variant = Some("primary".into());
button.weight = Some(1.0);
```

### Declarations

A2UI 1.0 component IDs, component names, ordinary function names and metadata extension names use
Unicode 18.0 XID_Start (or underscore) followed by XID_Continue characters.
The Python, TypeScript and Flutter alphabets are generated from the Rust SDK's pinned
`unicode-ident` data. To update them together after changing that pin, run
`UPDATE_A2UI_XID=1 cargo test --manifest-path packages/sdk/rust/Cargo.toml --test xid`.
See the [Unicode data license](UNICODE-LICENSE.txt).

Web Core 0.18 also checks identifiers using the host JavaScript engine's
Unicode tables. For interoperability, use characters recognized by every
target runtime. For example, an extension name starting with U+0558 passes
the SDK's Unicode 18 check but fails Web Core validation on Bun 1.4.5.
A successful SDK snapshot alone does not guarantee replay on an engine
with older tables.

Keep IR v2 keys. The wire ID for root is `root`. For every other key use
`x` followed by lowercase hex of the UTF-8 bytes without normalization.
Encode references through the same mapping. This is injective even if a
key resembles an encoded ID. Keep sourceComponentId in wire space.

In the receive loop, compare a published Basic source with the current
Button and its event name before looking up the action handler. Ignore
queued events for a removed or reassigned source and continue processing
later events. Direct calls still report a source mismatch as an error.

Convert bindings and calls only at expression sites. Escape literal keys
beginning with @ by adding one @. Do not rewrite template paths, model
paths or arbitrary model values. Strip returnType only from calls.
Use the common @accessibility, @metadata and @checks properties.
Generated catalogs can supply `@checks` and `@accessibility` directly.
The SDK rejects two spellings of the same common attribute on one node.
If the catalog declares its own `checks` property, it is independent of
`@checks` and both may appear together. The same rule applies to a
catalog-defined `accessibility` and the common `@accessibility`.

A Basic check condition must return a boolean or a validation result.
Reject a top-level omochiMergeObjects when its operands cannot supply a
single boolean valid property. A binding may supply that property at
runtime. Empty merges remain valid in action inputs and function arguments.
For Basic components, translate a static `isValid` result into a constant
boolean check (`not` of the inverted result). Append one failing check per
`validationErrors` message. Without `isValid`, an empty error list means
valid. Reject errors paired with an explicit true result. Use `checks` for
validation that must change as the user edits a field.

Web and Flutter display plain Text literally. Set
`@metadata.extensions.omochiMarkdown` to true to render Markdown.
Markdown image syntax also enables this mode for existing producers unless the extension is explicitly false, as it is for command output and watch diffs.
Image requests use the same scoped resolver as Image components.

### State

Require value on 1.0 updates. Preserve inline null fields and interpret a
non-root null patch as deletion. Use object roots and replace arrays as a
unit for deletions. Reject invalid indices before allocation. Validate a
candidate before publishing or notifying. Reset only the changed local
key and preserve drafts on other keys. For an explicit null field or
empty key, replace its containing object. Reject a diff that would require
replacing the entire model, all local drafts, or an unchanged input to preserve
such a field. Literal JSON keys are preserved in values, but Gateway v4
forbids the path segments `__proto__`, `constructor` and `prototype`.
SDKs reject these patches before committing their reconciliation state.

Basic template expansion checks row keys and the composed segment depth of
relative bindings against the candidate model. Paths may contain up to 127
decoded segments, including any collection and row prefix. A Basic template
graph may expand to at most 10,000 component occurrences, including the root,
repeated references and references without definitions. Reject an oversized
expansion regardless of the order of map keys. SDK reconciliation validates
each emitted state in the chosen update order before advancing its diff baseline.

## Conformance

Run `bun scripts/check-a2ui-v1.mjs /path/to/a2ui` from this repository.
It verifies digests, message envelopes, Basic component schemas and the
fixture inventory. The upstream schema alone does not enforce identifier
syntax, current surface ownership or state-dependent path validity.
The SDKs and renderers must also consume the cases under
[fixtures/a2ui-v1](fixtures/a2ui-v1). Apply invalid state cases independently
after the snapshot sequence. Each must leave the snapshot unchanged.

## Renderer drafts

A ChoicePicker selection contains distinct values from the current options.
Block submission of a duplicate selection, including when another editor
writes an individual array element. Preserve the draft for correction.

Each live Surface owns its last accepted server model and a bounded set of
local edits. A new instance starts empty, even under a reused ID. Edits
never enter server replay. Render, validate and resolve an Action from the
same projection. Suppress sends while applying changes and discard stale
asynchronous results. Before sending, check the fields read by the Action,
including reads through a parent object, interpolation or a function argument.
Block an incomplete edit or a value outside the current Slider range, date
or time limits, or ChoicePicker options. Recheck the current control even
after the server confirms its value. Check an overlapping binding at the
control's own path, including edits below a selection array. Keep constraints
on a pending edit through confirmation screens until the field is rebound
or the edit is superseded. Allow independent actions such as Cancel. When selecting again, retain only options still offered. A transport acknowledgement does
not confirm values. Never replay Actions on reconnect.

The shared [date and time cases](fixtures/a2ui-v1/datetime-limits.json)
cover inclusive bounds. Validate the actual calendar date before comparing
it. When neither flag is enabled, including when both are omitted,
render and validate a date-only control. A date-only control uses the written calendar day and ignores time-only
limits. A date-only bound covers the entire day. A time-only bound recurs
daily. Interpret a bound without an offset on the editor's clock. Convert
explicit offsets to that clock and preserve the selected offset on edits.

Use decoded pointer segments. A server write wins at and below its actual
path even for an equal value. Validate the write against the confirmed
model first. Discard a parent draft whose shape prevents applying an
accepted descendant write. Otherwise merge the write into both the
confirmed and edited parent, retaining list length edits. Drop differences
that disappear. Deletion removes local-only containers but preserves
server siblings and explicit nulls. Replacing a root clears all drafts.
Changing a record's confirmed string or numeric id invalidates edits for
that record, including a locally edited id. Treat ID removal as a change. Never
follow a row to another position, even when multiple rows have the same
ID. For anonymous rows preserve siblings across leaf patches. If an
update makes two anonymous records identical, invalidate edits on both.
Check for collisions in the confirmed model and after recomposing the
displayed model. This includes drafts that become visible or are withdrawn
after a write, a template rebind, or a partial reconnect restore. Compare
the displayed owners before and after each transition. A scalar row belongs
to its displayed value. Suspending a row's own write preserves that write
for its original owner. External inputs follow the displayed value, including
when an edit reappears and fills an array vacancy. On reconnect check for
new duplicate rows in both the confirmed and displayed models.
Capture temporary IDs only while visible, and
cancel unfinished interactions if any enclosing record on the input path
changes identity. On reconnect also check the full confirmed row. A map key identifies its
row. A child write that populates a null map value preserves that key's
owner, including a hidden template registered from the row. A child write
that fills a vacant array position retires the prior row's external
drafts and asynchronous callbacks. Keep edits across component-only transitions and reset only explicitly
updated local keys. A delayed write to the same path is authoritative
because the protocol has no per-edit acknowledgement.

In data-model.json and draft-delivery.json, a string in `root`, `viaRoot`,
`afterRoot` or `unsafeRoot` names a reusable SDK declaration in
[draft-views.json](fixtures/a2ui-v1/draft-views.json). Wire messages and
expected values stay explicit in each case.

In fixtures/a2ui-v1/draft-state.json, initial and confirmed are server-only
models, edit is local, server is an update body without surfaceId, display
is the visible model and input is the expected Save payload for @path "/"
unless inputPath chooses a narrower reference. A blocked step gives the
reason that no Action may be emitted. Local edit null deletes a property.

When testing the sparse list confirmation in [data-model.json](fixtures/a2ui-v1/data-model.json),
replay `initialMessages` and enter `Tea` in SKU (row index 3). Enter
`Edited` in the Name field of the first gap (row index 1), then replay
only `messages`. The `edit` entries describe
local input for SDK simulations. Including them in server replay would
incorrectly confirm the drafts. Click Save once and check the entire typed
row array, including the remaining null row.

The [native draft tests](../packages/native-renderer/core/tests/drafts.rs)
also cover changes of owner, rejected updates and changing constraints
after closing an editor. From the repository root, with the mobile test
bridge configured, run the following checks.

```sh
bun run build:web
bun tests/browser/a2ui-v1.mjs
(cd apps/mobile && flutter test --no-pub test/draft_state_test.dart test/native_forms_test.dart test/v1_test.dart)
cargo test --locked --manifest-path packages/native-renderer/Cargo.toml -p omochi-renderer-core -p omochi-renderer-ffi -p omochi-renderer-egui
```

### Ownership across templates

Record all enclosing template occurrences at edit time. Each occurrence
identifies a template, its resolved collection and a position or map key.
An absolute binding or inner collection does not cancel an outer owner.
Use the same ownership rules for accepted local writes, server patches,
pending input callbacks and retained template registrations.

| Captured owner | When a child write preserves the row |
| --- | --- |
| Named template map row | The key and collection stay the same. A child can fill its null value, including its first ID. |
| Vacant array position | A child can populate the position. Retire callbacks and external edits that belonged to the old vacancy. |
| Ordinary record | The record ID stays the same. Assigning or changing an ID supersedes edits for that record. |

The map exception uses the roles captured by the edit or callback.
An unrelated edit with an earlier map role cannot give that role to a
different record. A named map key remains stable if earlier keys are
removed. A position captured under an array is retired when the collection
becomes a map.

Invalidate the edit if any owning row is replaced, removed or made
ambiguous, even while its editor is hidden. Apply the same checks to
ancestors of the write target. Reassigning the template to another
collection invalidates ownership. Hiding the form alone does not. A temporary
ID written by another row can roll back. Drafts owned by the confirmed row
can be restored on rollback and are excluded from the projection while the
temporary ID is displayed. Retire an in-progress interaction when the
displayed identity it started on changes.
A standalone editor may explicitly replace a draft at the same path
for the same confirmed record. Never merge conflicting parent and child
edits across rows, or implicitly transfer an edit to a different row.
A different row cannot submit a shared draft as its own. A form may still
submit a collection containing each row's own fields. On reconnect require
the same key or position and the entire confirmed row, even with an ID.

Only string and number IDs identify records. In a template collection,
`id` is a map key. The direct `/inputs/id` and `/$local/id` keys are also
independent of their siblings. Ordinary records still use `/id` or a nested
identifier such as `/$local/order/id`. When a row returns to a vacant slot,
discard dependent edits even if the array still contains a null at that index.
Compare array holes as null. Remove unused local trailing slots on
rollback, preserving server nulls and the indices of remaining edits.

SDKs must protect possible input paths across data-preserving screen
changes, including intermediate screens with no form. On the same record,
reject an ancestor replacement required by an explicit null or empty key
if it would reset an otherwise unchanged input. This includes replacing
an owning map row when the field itself lives elsewhere, and replacing a
resized array while a retained row still has pending input. Hiding a
collection preserves the meaning of its keys for standalone editors too.
If a path has served as both a map and a record, protect any surviving
map edits across an ID change. Reject the change if the new screen still
reads a possible edit to the old record. For literal interpolations, SDKs
track individual paths and flat Basic calls with named path arguments,
using ECMAScript whitespace. For computed templates, nested format strings
or unsupported syntax, conservatively assume a read of the whole model.
Release a protected range when
its last owning template switches collections. Consider rows that
local writes can create. Check each intermediate model in delivery order.
Prefer the usual order, defer independent changes that would temporarily
collapse distinct anonymous rows, and reject unsafe transitions before
committing any declaration or history.

For each array, reject final collisions involving changed rows before
scheduling. Retry a blocked write when its own row changes or a conflicting
identity is released. If all remaining writes are blocked, resume at the
latest choice involving a blocked row or a holder of its target. Writes
to distinct leaves commute. Cache exhausted sets of completed writes so
different permutations do not repeat the same failed search. Only
speculative candidate checks after a deadlock count against the limit of
100,000 per array. Group width, normal dependency chains and the retained
prefix do not consume this budget. Report exhaustion separately from a
proven collision and leave the previous declaration and history intact.

In fixtures/a2ui-v1/draft-ownership.json start a fresh surface per case.
Edit and click use zero-based occurrences of component IDs. Apply server
between edit and click, assert the displayed field and the Action context.
