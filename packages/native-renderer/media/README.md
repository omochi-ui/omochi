# Native media

The default media backend loads PNG, JPEG, GIF (first frame), WebP, BMP and SVG from HTTP(S) or data URLs. Image requests are limited to 16 MiB and 4096 pixels per side. The host configures the base URL for relative resources on its panel.

Video and audio use the libmpv 2 client ABI at runtime (`libmpv.so.2` on Linux, `libmpv.2.dylib` on macOS, `libmpv-2.dll` on Windows). Install or ship this library alongside a host that plays media. Video frames composite into the host panel and libmpv sends audio to the system output. Playback fetches a seekable resource of up to 128 MiB. The decoder reads only those bytes; external playlists, file discovery and user scripts are disabled.

The named icon paths in `src/material-icons.json` are Google Material Design Icons, supplied by `@material-design-icons/svg` 0.14.15 under the [Apache License 2.0](MATERIAL-ICONS-LICENSE).
