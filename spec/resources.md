# Resources protocol v1

`omochi://resources/<id>` names immutable media registered by the application owning
its surface. IDs are 16 random bytes, lowercase hex (32 characters). They are opaque,
not file paths or cross-service addresses. Applications never embed node IDs or ports.

A2UI 1.0 uses this resource protocol. Resource control frames are separate JSON objects on the existing
stdio, Unix JSONL, or WebSocket connection. Native Hub/Gateway transport uses
[Gateway v4](gateway-v4.md); upgrade hub and gateway together. Old SDKs without a
resource announcement still serve A2UI, but resource HTTP requests return 501.
No announcement or resource bytes enter A2UI snapshots or broadcast to other browsers.

The SDK announces `{"omochi":"resources/1","kind":"hello"}` on each connection.
A request has `omochi`, `kind: "request"`, `id`, `op`, and `resource`. Request IDs
are ASCII letters/digits/underscore/hyphen, 1–80 characters. `op: "stat"` needs
no other fields; `op: "read"` requires a nonnegative safe integer `offset` and
an integer `length` from 1 through 24576. Reads must fit entirely inside the resource.

Responses echo `id`, with `kind: "response"` and numeric `status`. Success is 200.
A stat response adds `size`, `mime`, and `etag` (the quoted resource ID). A read
response adds canonical padded base64 `data`. Errors: 400 invalid request, 404
unknown/released resource, 416 out-of-range read, 500 storage error, 501 unsupported,
503 unavailable/busy, 504 timeout. There is no push stream: consumers pull chunks.

Native Hub requests open a Gateway v4 resource stream with
`{kind:"resource",service,generation}`. The stream carries one request and response;
the service/generation route is separate from the SDK resource frame. Gateway
adds `omochi`, `kind` and a fresh request ID before forwarding to the service's
shared SDK connection. That connection keeps at most 8 pending resource requests,
with a 15-second request timeout. The stdio preview uses the same pending-request
bound and timeout; the Hub's Gateway stream exchange has a 20-second outer timeout.
Disconnect rejects outstanding requests; late responses are discarded. HTTP
backpressure stops additional reads; abort cancels local pending work and stops
subsequent reads. A forwarded read already in flight may finish (at most 24 KiB);
it is never broadcast.

TypeScript and Python SDK receivers, and the Rust Unix server transport, keep serving
resource requests while an action handler runs. Their pending application-message
queues are limited to 256 messages and 4 MiB of compact UTF-8 JSON, whichever is
reached first. The running action and resource RPC frames do not count toward these
limits. Exceeding either limit clears
the pending actions and latches a receive error, surfaced when the current handler
returns. Server transports immediately disconnect clients and close their listener;
resource pumps stop consuming and close their source iterator. Custom callback
integrations must release their connection in the source iterator's cleanup. This
fails the stream instead of pausing resource reads behind an overloaded action queue.
Normal shutdown also discards pending actions without needing space for a sentinel.

Browser HTTP routes are `/resources/<nodeId>~<serviceId>/<id>` at a hub and
`/resources/_/<id>` at a dev bridge or direct SDK server. GET and HEAD support media
MIME types, Content-Length, ETag, Accept-Ranges, single byte ranges (including suffix
ranges), If-Range, 206 and 416. Multiple ranges are ignored and return the full file.
There is no HTTP cache (`no-store`). The server streams bounded chunks, not whole files.
The browser handles codecs; omochi does not transcode or implement live streaming.

Media routes apply Origin/Fetch Metadata checks. Remote Gateway transport uses
the same authenticated iroh EndpointId, peer-role authorization, service generation
and revocation as A2UI. SVG is sandboxed with `default-src 'none'`; all resources
use `nosniff`. Requests can only read an application's registered IDs.

Hosted owner/share clients do not receive a general resource HTTP proxy. Their
image requests require a live Surface lease and publication, and use the native
image validation policy. Desktop Flutter can request published audio and video
from Hubs that advertise media on ping. The same lease, publication, public
HTTPS and 8 MiB limits apply with audio/video MIME validation. Local browser
images may use the separate [images/1 subscription](hub-browser-images.md).
See [dashboard sharing](dashboard-sharing-v2.md) and
[owner connections](owner-connection-v1.md) for downstream authorization.

Registries take immutable copies at registration. The default TypeScript
`ResourceRegistry` retains bytes in memory in both browsers and Node.js. For
disk-backed storage in Node.js, pass a `FileResourceRegistry` from
`@omochi-ui/sdk/node` to the app. This registry and the Python and Rust
registries copy data into private temporary files.

The default limits are 1 GiB per resource and 4 GiB total. Registration rejects
unknown MIME types unless an explicit image/audio/video MIME type is supplied.
Release stops new reads, while a chunk already read can finish. The registry
never reuses IDs, even for the same content. Normal shutdown closes the registry
and releases its storage. Abrupt termination can leave files in disk-backed
registries.

`fixtures/resources.json` defines shared range/base64/error conformance cases. The
existing A2UI IR and its fixtures are unchanged.
