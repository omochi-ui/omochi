import { App } from '@omochi-ui/sdk';
import { FileResourceRegistry, StdioTransport } from '@omochi-ui/sdk/node';

const resources = new FileResourceRegistry();
const app = new App({}, undefined, resources);
const [photo, audio, video] = process.argv
  .slice(2, 5)
  .map((file) => resources.file(file));
if (!photo || !audio || !video)
  throw new Error('usage: app.ts photo.png audio.wav clip.webm');
app.surface('main', (ui) => {
  ui.image(photo, { description: 'Registered image' });
  ui.audioPlayer(audio, { description: 'Registered audio' });
  ui.video(video);
});
await app.start(new StdioTransport());
