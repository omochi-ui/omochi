import assert from 'node:assert/strict';
import { test } from '@omochi-ui/core/testing';
import { renderToStaticMarkup } from 'react-dom/server';
import { ScopedMarkdown } from '../src/markdown.js';
import { ScopedImage } from '../src/image_view.js';
import type { BrowserImageScope } from '../src/images.js';

test('scoped Text Markdown and Image never put service URLs into browser image elements', () => {
  const scope: BrowserImageScope = {
    signal: new AbortController().signal,
    async load() {
      throw new Error('static rendering must not load images');
    },
  };
  const html = renderToStaticMarkup(
    <>
      <ScopedMarkdown
        imageScope={scope}
        text={
          '**Before** ![Diagram](https://private.example/markdown.png?secret=hidden) and [explicit link](https://example.com/)\n\n- Item'
        }
      />
      <ScopedImage
        scope={scope}
        uri="https://private.example/image.png?secret=hidden"
        description="Photo"
        style={{}}
      />
    </>,
  );
  assert.equal((html.match(/<canvas/g) ?? []).length, 2);
  assert(!html.includes('<img'));
  assert(!html.includes('private.example'));
  assert(!html.includes('hidden'));
  assert(html.includes('<strong>Before</strong>'));
  assert(html.includes('href="https://example.com/"'));
  assert(html.includes('<li>'));
});
