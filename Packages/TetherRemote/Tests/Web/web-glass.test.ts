// Boot the actual Vite plugin. Loading the browser page must not require
// blob: scripts or an inline stylesheet, even behind a Fleet URL prefix.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { glassAssets } from '../../Web/scripts/glassAssets.ts';

const web = new URL('../../Web/', import.meta.url);
const requireWeb = createRequire(new URL('package.json', web));

test('the renderer uses hashed, relative worker and CSS files under the paired page policy', async () => {
  const { build } = requireWeb('vite');
  const { output } = await build({
    configFile: false,
    root: fileURLToPath(web),
    logLevel: 'silent',
    plugins: [glassAssets()],
    base: './',
    build: {
      write: false,
      minify: false,
      assetsInlineLimit: 0,
      rollupOptions: { input: fileURLToPath(new URL('src/ui/windowMaterial.ts', web)), preserveEntrySignatures: 'strict' },
    },
  });
  const files = new Map<string, string>();
  for (const item of output) {
    files.set(item.fileName, item.type === 'chunk' ? item.code : String(item.source));
  }
  const worker = [...files.keys()].find(name => /^assets\/glass-worker-[\w-]+\.js$/.test(name));
  assert.ok(worker);
  assert.match(files.get(worker)!, /webgl2/);
  const client = [...files].filter(([name]) => name.endsWith('.js') && name !== worker)
    .map(([, text]) => text).join('\n');
  assert.ok(client.includes(worker.slice('assets/'.length)));
  assert.ok(!client.includes('/assets/glass-worker-'));
  assert.ok(!client.includes('data-lg-styles'));
  assert.match(client, /classList\??\.contains\(["']lg-boost-pacer["']\)/);
  const css = [...files].filter(([name]) => name.endsWith('.css')).map(([, text]) => text).join('\n');
  assert.ok(css.includes('[data-lg-canvas]'));
  assert.ok(css.includes('.lg-boost-pacer'));
  assert.ok(!css.includes('${'));
});
