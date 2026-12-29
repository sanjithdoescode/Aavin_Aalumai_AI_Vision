import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';

function collectFilesSorted(dir: string, acc: string[]): void {
  if (!existsSync(dir)) return;
  const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) =>
    a.name.localeCompare(b.name),
  );
  for (const entry of entries) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      collectFilesSorted(full, acc);
    } else if (entry.isFile()) {
      acc.push(full);
    }
  }
}

function computeDeterministicBuildId(frontendRoot: string): string {
  const override = process.env.AAVIN_BUILD_ID?.trim();
  if (override) return override;

  const hash = createHash('sha256');
  const rootFiles = [
    'index.html',
    'monitor.html',
    'package.json',
    'package-lock.json',
    'vite.config.ts',
    'tsconfig.json',
  ];
  const files: string[] = [];
  for (const name of rootFiles) {
    const full = join(frontendRoot, name);
    if (existsSync(full) && statSync(full).isFile()) {
      files.push(full);
    }
  }
  collectFilesSorted(join(frontendRoot, 'src'), files);
  collectFilesSorted(join(frontendRoot, 'public'), files);
  files.sort((a, b) => a.localeCompare(b));

  for (const full of files) {
    const rel = relative(frontendRoot, full).replace(/\\/g, '/');
    hash.update(rel);
    hash.update('\0');
    hash.update(readFileSync(full));
    hash.update('\0');
  }
  return `sha256-${hash.digest('hex').slice(0, 12)}`;
}

function aavinBuildIdPlugin(frontendRoot: string): Plugin {
  const buildId = computeDeterministicBuildId(frontendRoot);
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
  plugins: [react(), tailwindcss(), aavinBuildIdPlugin(import.meta.dirname)],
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
