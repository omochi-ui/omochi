import { App, schema, type Transport } from '@omochi-ui/sdk';

function createApp(setDetails: (visible: boolean) => Promise<void>) {
  const app = new App({ count: 0, detail: true, temperature: 50 });
  const increment = app.action(
    'increment',
    schema.object({}),
    async (_, context) => {
      await context.update((state) => {
        state.count++;
      });
    },
  );
  const toggle = app.action('toggle', schema.object({}), async (_, context) => {
    await context.update((state) => {
      state.detail = !state.detail;
    });
    await setDetails(app.state.detail);
  });
  const setTemperature = app.action(
    'temperature',
    schema.object({ temperature: schema.number() }),
    async (input, context) => {
      await context.update((state) => {
        state.temperature = input.temperature;
      });
    },
  );
  app.surface('main', (ui, state) => {
    const form = ui.local('form', { temperature: state.temperature });
    ui.slider('temperature', 0, 100, {
      bind: form.field('temperature').bind(),
    });
    ui.button(
      'Apply temperature',
      setTemperature.call({ temperature: form.field('temperature').value() }),
    );
    ui.text(`Temperature: ${state.temperature}`, { key: 'temperature-result' });
    ui.text(`Count: ${state.count}`, { key: 'count' });
    ui.button('Increment', increment.call({}));
    ui.button('Toggle details', toggle.call({}));
  });
  return app;
}

/** Compose an optional second surface without coupling the renderer to App/Runtime. */
export async function startExample(transport: Transport): Promise<void> {
  const details = new App({});
  details.surface('details', (ui) =>
    ui.text('This UI uses A2UI without a Hub.'),
  );
  const detailRuntime = details.build();
  const setDetails = async (visible: boolean) => {
    const messages = visible
      ? detailRuntime.surface('details')
      : [{ version: 'v0.9' as const, deleteSurface: { surfaceId: 'details' } }];
    for (const message of messages) await transport.send(message);
  };
  const runtime = createApp(setDetails).build();
  const running = runtime.start(transport);
  void running.catch(() => {});
  try {
    await runtime.ready();
    await setDetails(true);
    await running;
  } finally {
    await detailRuntime.shutdown();
  }
}
