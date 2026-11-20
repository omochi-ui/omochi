import { schema, App } from '@omochi-ui/sdk';
import { LocalServerTransport, StdioTransport } from '@omochi-ui/sdk/node';

const state: { temperature: number; result: string | null } = {
  temperature: 50,
  result: null,
};

const app = new App(state);

const run = app.action(
  'run',
  schema.object({ temperature: schema.number() }),
  async (input, context) => {
    await context.update((current) => {
      current.temperature = input.temperature;
      current.result = `Ran at temperature ${input.temperature}`;
    });
  },
);

app.surface('main', (ui, current) => {
  const form = ui.local('form', { temperature: current.temperature });
  ui.text('Hello', { key: 'title', variant: 'h2' });
  ui.slider('temperature', 0, 100, { bind: form.field('temperature').bind() });
  ui.button(
    'Run',
    run.call({ temperature: form.field('temperature').value() }),
    { variant: 'primary' },
  );
  if (current.result) ui.text(current.result, { key: 'result' });
});

// Publishes on a discoverable unix socket when OMOCHI_SERVICE names a service id.
// Without it the app speaks JSONL on stdio, which is what `omochi-ui dev` expects.
const serviceId = process.env.OMOCHI_SERVICE;
await app.start(
  serviceId
    ? new LocalServerTransport({
        serviceId,
        name: 'TypeScript example',
        icon: '\u{1F537}',
      })
    : new StdioTransport(),
);
