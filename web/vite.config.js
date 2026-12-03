import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue2';

const backend = process.env.GITRS_URL || 'http://localhost:8080';
// SPA routes under /-/ (e.g. /-/user_settings) must stay in the dev server, not go to the backend.
const htmlBypass = (req) => (req.headers.accept?.includes('text/html') ? '/index.html' : undefined);

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: [
      { find: /^vue$/, replacement: 'vue/dist/vue.runtime.esm.js' },
      // GlIllustration is never used; this keeps its 240 KB sprite out of dist/.
      { find: '@gitlab/svgs/dist/illustrations.svg', replacement: fileURLToPath(new URL('./src/empty.svg', import.meta.url)) },
    ],
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    modulePreload: { polyfill: false },
    cssMinify: 'lightningcss',
    chunkSizeWarningLimit: 1500,
  },
  server: {
    proxy: {
      '/api': backend,
      '/-/': { target: backend, bypass: htmlBypass },
    },
  },
});
