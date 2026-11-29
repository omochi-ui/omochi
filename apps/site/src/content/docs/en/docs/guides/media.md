---
title: "Serve local media"
description: "Serve local media · omochi"
sidebar:
  order: 6
---

Register a file or bytes and pass the returned URI to a media component:

```python
photo = app.resources.file("photo.png")
clip = app.resources.bytes(video_bytes, mime_type="video/mp4")
# Inside a Surface:
ui.image(photo)
ui.video(clip)
```

In TypeScript, `app.resources.bytes(data, mimeType)` works in the browser and on the server. The default registry keeps a copy in memory. To register files or use disk-backed byte storage in Node.js or Bun, create a `FileResourceRegistry`:

```ts
import { App } from "@omochi-ui/sdk";
import { FileResourceRegistry } from "@omochi-ui/sdk/node";

const resources = new FileResourceRegistry();
const app = new App({}, undefined, resources);
const photo = resources.file("photo.png");
app.surface("main", (ui) => ui.image(photo));
```

Rust uses `app.resources.file(path, Option<&str>)?` and `app.resources.bytes(&data, mime)?`. Each SDK returns an `omochi://resources/<id>` URI.

## Registration and release

Registration creates an immutable copy. Register large files before starting the app or use a worker/thread. Keep resources registered while a Surface references them, including playback. Use `release(uri)` to prevent further reads when no longer needed. Register changed content again and display the new URI. Runtime shutdown closes the registry.

Default limits are 1 GiB per file and 4 GiB total. To change them, supply a `ResourceRegistry` with custom limits through the TypeScript App's third constructor argument, Python's `resources=`, or Rust's `app.resources` field. Files infer MIME type from their extension; bytes require an explicit MIME type. There is no codec conversion.

## Media support by client

Local Hubs and the development bridge deliver images, audio, and video, supporting GET, HEAD, and Range requests. Hosted owner/share browser connections display published images; audio/video are unavailable.

To publish a remote image, include its complete URI in Surface state, as in `ui.image(photo)`. URLs constructed later by a component or embedded only in Markdown destinations do not publish images. Clients have delivery and decode limits separate from SDK registration limits.

The [mobile and desktop app](../mobile/) has platform-specific support. If you [embed your own renderer](../renderers/), the host handles resource resolution. See the [media samples](https://github.com/omochi-ui/omochi/tree/main/examples/media) and [custom transport delivery](../../reference/transports/#custom-resource-delivery).
