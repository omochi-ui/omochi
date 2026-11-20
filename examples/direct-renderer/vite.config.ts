import { defineConfig } from 'vite';
export default defineConfig({
  server: {
    host: '127.0.0.1',
    port: 5178,
    strictPort: true,
    proxy: {
      '/ws': { target: process.env.SDK_URL ?? 'ws://127.0.0.1:5558', ws: true },
      '/resources': (process.env.SDK_URL ?? 'http://127.0.0.1:5558').replace(
        'ws:',
        'http:',
      ),
    },
  },
});
