// @vitest-environment node
import fs from 'node:fs';
import path from 'node:path';
import { gzipSync } from 'node:zlib';
import { describe, it, expect } from 'vitest';

const INITIAL_JS_BUDGET_BYTES = 400_000;

function extractInitialJsRefs(html) {
  return [
    ...html.matchAll(
      /<(?:script[^>]+type="module"[^>]+src|link[^>]+rel="modulepreload"[^>]+href)="(\/assets\/[^"]+\.js)"/g,
    ),
  ].map((m) => m[1]);
}

describe('production dist bundle checks', () => {
  const distDir = path.resolve(import.meta.dirname, '../../dist');

  it.each([
    ['index', 100_000, 16_000],
    ['monitor', 85_000, 11_000],
  ])('keeps the %s cold load within compressed budgets and preloads its local font', (entry, jsLimit, cssLimit) => {
    const html = fs.readFileSync(path.join(distDir, entry + '.html'), 'utf8');
    const cssRefs = [...html.matchAll(/<link[^>]+rel="stylesheet"[^>]+href="(\/assets\/[^"]+\.css)"/g)].map(m => m[1]);
    const read = ref => fs.readFileSync(path.join(distDir, ref.slice(1)));
    const bytes = refs => refs.reduce((sum, ref) => sum + gzipSync(read(ref)).length, 0);
    const jsRefs = extractInitialJsRefs(html);
    expect(jsRefs.length).toBeGreaterThan(0);
    expect(cssRefs.length).toBeGreaterThan(0);
    expect(bytes(jsRefs)).toBeLessThanOrEqual(jsLimit);
    expect(bytes(cssRefs)).toBeLessThanOrEqual(cssLimit);

    const font = html.match(/<link[^>]+rel="preload"[^>]+as="font"[^>]+crossorigin[^>]+href="(\/assets\/[^"]+\.woff2)"/)?.[1];
    expect(font).toBeDefined();
    expect(cssRefs.some(ref => read(ref).toString().includes(font))).toBe(true);
  });

  it('excludes motion from dist/monitor.html and its preloaded JS chunks', () => {
    const monitorHtmlPath = path.join(distDir, 'monitor.html');
    expect(fs.existsSync(monitorHtmlPath)).toBe(true);
    const monitorHtml = fs.readFileSync(monitorHtmlPath, 'utf8');

    const jsRefs = [...monitorHtml.matchAll(/(?:src|href)="(\/assets\/[^"]+\.js)"/g)].map((m) => m[1]);
    expect(jsRefs.length).toBeGreaterThan(0);

    for (const ref of jsRefs) {
      expect(ref).not.toMatch(/motion|animated-counter/i);
      const chunkContent = fs.readFileSync(path.join(distDir, ref.slice(1)), 'utf8');
      expect(chunkContent).not.toMatch(/framer-motion|LazyMotion|AnimatePresence|whileTap|layoutDependency/);
    }
  });

  it('keeps the motion runtime out of all production chunks, including lazy overlays and audit filters', () => {
    const assetsDir = path.join(distDir, 'assets');
    const scripts = fs.readdirSync(assetsDir).filter((f) => f.endsWith('.js'));
    expect(scripts.length).toBeGreaterThan(0);
    for (const script of scripts) {
      expect(script).not.toMatch(/^motion-features-/);
      const content = fs.readFileSync(path.join(assetsDir, script), 'utf8');
      expect(content).not.toMatch(/framer-motion|LazyMotion|AnimatePresence|whileTap|layoutDependency|useMotionValue/);
    }
  });

  it('keeps initial JS in dist/index.html within the 400 KB budget and excludes deferred UI and motion runtimes', () => {
    const indexHtmlPath = path.join(distDir, 'index.html');
    expect(fs.existsSync(indexHtmlPath)).toBe(true);
    const indexHtml = fs.readFileSync(indexHtmlPath, 'utf8');

    const jsRefs = extractInitialJsRefs(indexHtml);
    expect(jsRefs.length).toBeGreaterThan(0);

    let totalBytes = 0;
    for (const ref of jsRefs) {
      const filePath = path.join(distDir, ref.slice(1));
      const stat = fs.statSync(filePath);
      totalBytes += stat.size;

      const chunkContent = fs.readFileSync(filePath, 'utf8');
      // Exclude sonner
      expect(chunkContent).not.toMatch(/data-sonner-toaster|sonner-loading-wrapper/);
      // Exclude figma-squircle
      expect(chunkContent).not.toMatch(/cornerSmoothing|getSvgPath/);
      // Exclude @radix-ui/react-dropdown-menu
      expect(chunkContent).not.toMatch(/DropdownMenuContent|radix-dropdown-menu/);
      // Exclude @radix-ui/react-alert-dialog
      expect(chunkContent).not.toMatch(/AlertDialogContent|radix-alert-dialog/);
      // Exclude motion/react runtime
      expect(chunkContent).not.toMatch(/framer-motion|LazyMotion|AnimatePresence|whileTap|layoutDependency|useMotionValue/);
    }

    expect(totalBytes).toBeLessThanOrEqual(INITIAL_JS_BUDGET_BYTES);
  });

  it('BUG-19: proxies /livez and /readyz in vite.config.ts and stamps build id into HTML', () => {
    const viteConfigPath = path.resolve(distDir, '../vite.config.ts');
    const viteSrc = fs.readFileSync(viteConfigPath, 'utf8');
    expect(viteSrc).toContain("'/livez'");
    expect(viteSrc).toContain("'/readyz'");

    for (const htmlName of ['index.html', 'monitor.html']) {
      const html = fs.readFileSync(path.join(distDir, htmlName), 'utf8');
      expect(html).toMatch(/<meta\s+name="aavin-build-id"\s+content="[^"]+"/i);
    }
  });
});
