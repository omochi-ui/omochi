import { WebSocketServerTransport } from '@omochi-ui/sdk/node';
import { startExample } from './app';
const transport = new WebSocketServerTransport({
  port: Number(process.env.PORT ?? 5558),
});
const running = startExample(transport);
for (const signal of ['SIGINT', 'SIGTERM'] as const) {
  process.once(signal, () => {
    void transport.close();
  });
}
await transport.ready;
console.log(`Direct SDK: ${transport.url}`);
await running;
