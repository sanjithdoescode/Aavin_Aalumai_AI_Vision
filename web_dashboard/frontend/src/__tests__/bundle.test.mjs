// @vitest-environment node
import fs from 'node:fs';
import path from 'node:path';
import { describe, it, expect } from 'vitest';

describe('production dist bundle checks', () => {
  const distDir = path.resolve(import.meta.dirname, '../../dist');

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

  it('defers domMax motion features into an async chunk not preloaded by dist/index.html', () => {
    const indexHtmlPath = path.join(distDir, 'index.html');
    expect(fs.existsSync(indexHtmlPath)).toBe(true);
    const indexHtml = fs.readFileSync(indexHtmlPath, 'utf8');

    const assets = fs.readdirSync(path.join(distDir, 'assets'));
    const motionFeaturesChunk = assets.find((f) => /^motion-features-.*\.js$/.test(f));
    expect(motionFeaturesChunk).toBeDefined();
    expect(indexHtml).not.toContain(motionFeaturesChunk);
  });
});
