// Builds the page Tether serves to a paired web browser, and serves it while it is being worked
// on. See README.md beside this file.

import { appendFileSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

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
  if (mode === 'fleet') {
    return {
      resolve: { alias: { '@fleet': fileURLToPath(new URL('./src/fleet', import.meta.url)) } },
      plugins: [tailwindcss(), react(), {
        name: 'fleet-component-notice',
        writeBundle({ dir }) {
          if (dir) appendFileSync(join(dir, 'THIRD-PARTY-LICENSES.txt'), `\n${readFileSync(new URL('./NOTICE', import.meta.url), 'utf8')}`);
        },
      }],
      publicDir: false,
      define: { 'process.env.NODE_ENV': JSON.stringify('production') },
      build: {
        outDir: fileURLToPath(new URL('../Sources/TetherRemoteHost/Web/dashboard', import.meta.url)),
        emptyOutDir: true,
        lib: { entry: 'src/fleet/main.tsx', formats: ['es'], fileName: () => 'ui.js', cssFileName: 'ui' },
        license: { fileName: 'THIRD-PARTY-LICENSES.txt' },
        reportCompressedSize: false,
      },
    };
  }
  const target = `http://localhost:${command === 'serve' ? hostPort() : 0}`;
  return {
    plugins: [tailwindcss(), react()],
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
      // `npm run dev` serves the sources themselves for debugging.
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
