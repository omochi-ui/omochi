---
title: "Components & catalogs"
description: "Components & catalogs · omochi"
sidebar:
  order: 4
---

## Basic Catalog

The SDKs provide typed helpers for all 18 Basic Catalog components (A2UI 1.0). Use the language's `UI` builder to declare text, image/video/audio, rows/columns/lists, cards, tabs, modals, dividers, buttons, fields, checkboxes, choices, sliders, and date/time inputs.

In Python and TypeScript, pass SDK properties to `component()`. The component name selects the generated property type. For example, bind a Text component’s `text` to `{"path": "/name"}`. Declare a function with `call`, `args`, and `returnType`. The SDK converts expression keys `path` and `call` to `@path` and `@call` and omits `returnType` when sending A2UI 1.0 messages. See the [generated catalog types](https://github.com/omochi-ui/omochi/blob/main/packages/sdk/typescript/src/catalog.ts) for exact property names and required fields.

Rust uses `ui.add(...)`, for example `ui.add(Text::new("Hello"))?`. Control builders use `.default(...)` for an initial value or `.bind(...)` for a Local binding; these are mutually exclusive. Use `CatalogComponent::new(key, props)` for generated custom-catalog properties.

## Identity and layout

Give conditional or reorderable components explicit keys. Keys map to component IDs; `root` is reserved for the root. Declare layout using the SDK's containers instead of assuming arbitrary HTML/CSS is available in a surface. Browser inputs should bind to a [Local](../../concepts/inputs/).

## Custom catalogs

```sh
omochi-ui generate catalog --catalog ./catalog.json --name ProductCatalog \
  --typescript ./src/product.ts --python ./src/product.py --rust ./src/product.rs
```

Create output directories first. Select any subset of outputs. `--check` verifies generated files in CI. Generation reads only local schemas. Generated bindings require a compatible renderer; they do not install implementations into the bundled Basic Catalog renderer.

See [Catalog generation](../catalog-generation/) for flags and schema support.
