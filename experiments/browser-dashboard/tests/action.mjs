// Keep lease tokens and surface IDs in CDP arguments, outside the script source.
export async function sendIncrement(
  browser,
  lease,
  surfaceId,
  tag,
  padding = 0,
) {
  const { result } = await browser.command('Runtime.evaluate', {
    expression: 'window.__browserTest.source',
  });
  const { objectId } = result;
  if (!objectId) throw new Error('Browser test source is unavailable');
  try {
    const response = await browser.command('Runtime.callFunctionOn', {
      objectId,
      functionDeclaration: `async function (lease, surfaceId, tag, padding) {
        const input = { draft: tag, tag, padding: 'x'.repeat(padding) };
        try {
          await this.action(lease, {
            version: '1.0',
            action: {
              surfaceId,
              name: 'increment',
              sourceComponentId: 'button',
              timestamp: new Date().toISOString(),
              context: { input },
            },
          });
          return { ok: true };
        } catch (error) {
          return { ok: false, code: error.code };
        }
      }`,
      arguments: [lease, surfaceId, tag, padding].map((value) => ({ value })),
      awaitPromise: true,
      returnByValue: true,
    });
    if (response.exceptionDetails) throw new Error('Browser action failed');
    return response.result.value;
  } finally {
    await browser.command('Runtime.releaseObject', { objectId });
  }
}
