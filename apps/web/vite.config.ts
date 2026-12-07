import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';

export default defineConfig({
  plugins: [svelte()],
  server: {
    host: '127.0.0.1',
    port: 5173,
    proxy: {
      '/api/v1/ws': {
        target: 'ws://127.0.0.1:8420',
        ws: true,
      },
      '/api': 'http://127.0.0.1:8420',
      '/v1': 'http://127.0.0.1:8420',
      '/webhooks': 'http://127.0.0.1:8420',
      '/health': 'http://127.0.0.1:8420',
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
    modulePreload: false,
  },
  test: {
    environment: 'jsdom',
    globals: true,
    include: ['src/tests/**/*.test.ts'],
  },
});
