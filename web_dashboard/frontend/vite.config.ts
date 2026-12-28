import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { resolve } from 'path';

function aavinBuildIdPlugin(): Plugin {
  const buildId = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
  return {
    name: 'aavin-build-id',
    transformIndexHtml(html) {
      if (html.includes('name="aavin-build-id"')) return html;
      return html.replace(
        '</head>',
        `    <meta name="aavin-build-id" content="${buildId}" />\n  </head>`,
      );
    },
  };
}

export default defineConfig({
  plugins: [react(), tailwindcss(), aavinBuildIdPlugin()],
  base: '/',
  resolve: { alias: { '@': resolve(import.meta.dirname, 'src') } },
  build: {
    rollupOptions: {
      input: {
        main: resolve(import.meta.dirname, 'index.html'),
        monitor: resolve(import.meta.dirname, 'monitor.html'),
      },
    },
    outDir: 'dist',
    emptyOutDir: true,
  },
  server: {
    port: 5173,
    proxy: {
      '/api': 'http://localhost:5000',
      '/video_feed': 'http://localhost:5000',
      '/snapshots': 'http://localhost:5000',
      '/healthz': 'http://localhost:5000',
      '/livez': 'http://localhost:5000',
      '/readyz': 'http://localhost:5000',
    },
  },
});
