// Builds the page Tether serves to a paired web browser, and serves it while it is being worked
// on. See README.md beside this file.

import { readFileSync, renameSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import tailwindcss from '@tailwindcss/vite';
import { glassAssets } from './scripts/glassAssets.ts';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';

const dedupe = ['react', 'react-dom', 'lucide-react', '@base-ui/react'];
const source = (path: string) => fileURLToPath(new URL(path, import.meta.url));

/**
 * The demo build (`vite build --mode demo`, see README.md): the page's two modules that reach a
 * Mac, `lib/protocol.ts` and `lib/transport.ts`, are replaced by the in-page demo host's, which
 * have the same exports. Preview supplies its own host for the selected browser build.
 * Only imports from outside `src/demo/` are redirected.
 */
function browserHost(preview: boolean): Plugin {
  const demo = source('./src/demo/');
  const swaps = new Map([
    [source('./src/lib/protocol.ts'), source(preview ? './src/lib/protocol.preview.ts' : './src/demo/protocol.ts')],
    [source('./src/lib/transport.ts'), source(preview ? './src/preview/transport.ts' : './src/demo/transport.ts')],
  ]);
  return {
    name: 'tether-browser-host',
    enforce: 'pre',
    async resolveId(id, importer, options) {
      if (!importer || importer.startsWith(demo)) return null;
      const resolved = await this.resolve(id, importer, { ...options, skipSelf: true });
      const swap = resolved && swaps.get(resolved.id);
      return swap ?? null;
    },
    generateBundle(_, bundle) {
      const wasm = Object.keys(bundle).find((file) => file.endsWith('.wasm'));
      if (wasm) this.error(`The browser demo must run without WebAssembly. Unexpected asset ${wasm}`);
    },
    // The entry is demo.html, so as not to be the page's own index.html; the built folder serves
    // it as index.html.
    writeBundle(options) {
      if (!preview && options.dir) renameSync(join(options.dir, 'demo.html'), join(options.dir, 'index.html'));
    },
  };
}

/**
 * The port of a running host for the dev server to send `/ws` and `/config.json` to:
 * `TETHER_BROWSER_PORT` if set, else the Debug app's browser port, read from `TetherIdentity`
 * (`remoteBrowserPort` in Packages/TetherCore/Sources/TetherCore/Tether.swift).
 */
function hostPort(): number {
  if (process.env.TETHER_BROWSER_PORT) return Number(process.env.TETHER_BROWSER_PORT);
  // What `remoteBrowserPort` returns for the Debug app, should the pattern below stop matching.
  const fallback = 48632;
  try {
    const identity = readFileSync(
      fileURLToPath(new URL('../../TetherCore/Sources/TetherCore/Tether.swift', import.meta.url)), 'utf8');
    // The last line of `remoteBrowserPort`, after the release's.
    const match = /var remoteBrowserPort: UInt16 \{[\s\S]*?\n\s+return (\d+)\n/.exec(identity);
    return match ? Number(match[1]) : fallback;
  } catch {
    return fallback;
  }
}

export default defineConfig(({ command, mode }) => {
  const portal = mode === 'preview-portal';
  if (mode === 'demo' || mode === 'preview' || portal) {
    const demo = mode === 'demo';
    return {
      resolve: { dedupe },
      plugins: [glassAssets(), tailwindcss(), react(), browserHost(!demo)],
      // In the portal the entry module runs inline at /. Static exports still need relative URLs.
      base: portal ? '/' : './',
      publicDir: false,
      build: {
        outDir: source('../../../build/web-' + mode),
        emptyOutDir: true,
        assetsInlineLimit: 0,
        modulePreload: portal ? false : { polyfill: false },
        cssCodeSplit: !portal,
        license: { fileName: 'THIRD-PARTY-LICENSES.txt' },
        sourcemap: false,
        reportCompressedSize: false,
        rollupOptions: {
          input: { index: source(demo ? './demo.html' : './preview.html') },
          output: portal ? { codeSplitting: false } : {},
        },
      },
      server: { host: 'localhost', strictPort: true },
    };
  }
  const target = `http://localhost:${command === 'serve' ? hostPort() : 0}`;
  return {
    resolve: { dedupe },
    plugins: [glassAssets(), tailwindcss(), react()],
    // Every address in the built page is relative to the page, so the same files work where
    // WebClientServer serves them, at the root, and under a prefix such as a fleet hub's
    // `/h/<id>/`.
    base: './',
    // Nothing is copied unprocessed: every file the page uses is imported and gets a hashed name.
    publicDir: false,
    build: {
      outDir: fileURLToPath(new URL('../Sources/TetherRemoteHost/Web', import.meta.url)),
      // The folder is generated and outside this project, so Vite needs leave to empty it.
      emptyOutDir: true,
      // Hashed files only, never data: URIs: the icon sprite must stay a same-origin file for
      // <use href>, and the page's policy has no reason to allow more than it does.
      assetsInlineLimit: 0,
      // Every supported browser (current Chrome, Safari and Firefox, which have WebCodecs)
      // supports <link rel="modulepreload">; the polyfill would only add code.
      modulePreload: { polyfill: false },
      license: { fileName: 'THIRD-PARTY-LICENSES.txt' },
      // No source maps in the app: they would double what it ships and the code is our own.
      // `pnpm run dev` serves the sources themselves for debugging.
      sourcemap: false,
      reportCompressedSize: false,
    },
    server: {
      // Only this Mac: the dev server has none of the host's checks.
      host: 'localhost',
      strictPort: true,
      // The host's own endpoints. The page's `Host` and `Origin` (localhost and the dev server's
      // port) are passed on unchanged (`changeOrigin` off): the host accepts any loopback name
      // and port in `Host`, and a WebSocket whose `Origin` matches its `Host`, so it needs no
      // exception for the dev server.
      proxy: {
        '/config.json': { target, changeOrigin: false },
        '/ws': { target, changeOrigin: false, ws: true },
      },
    },
  };
});
