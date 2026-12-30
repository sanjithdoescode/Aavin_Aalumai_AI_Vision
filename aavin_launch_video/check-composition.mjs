import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const source = (file) => readFileSync(new URL(file, import.meta.url), 'utf8');
const entry = source(JSON.parse(source('package.json')).main);
assert.match(entry, /import\s*{\s*Root\s*}\s*from\s*["']\.\/Root["']/);
assert.match(entry, /registerRoot\(\s*Root\s*\)/);
const root = source('src/Root.tsx');
const tag = root.match(/<Composition\s+[^>]*\/>/)?.[0];
assert.ok(tag, 'Expected a launch composition');
assert.match(tag, /id="AavinAalumaiLaunch"/);
assert.match(tag, /component=\{AavinAalumaiLaunch\}/);
for (const [name, value] of Object.entries({ fps: 60, durationInFrames: 2400, width: 1920, height: 1080 })) {
  assert.ok(tag.includes(name + '={' + value + '}'), 'Unexpected ' + name);
}
console.log('Target verified at 1080p, 60 fps, 2,400 frames (40 seconds)');
