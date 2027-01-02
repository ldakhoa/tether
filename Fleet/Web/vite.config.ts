import { appendFileSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

const dedupe = ['react', 'react-dom', 'lucide-react', '@base-ui/react'];
export default defineConfig({
  resolve: { dedupe, alias: { '@fleet': fileURLToPath(new URL('./src', import.meta.url)) } },
  plugins: [tailwindcss(), react(), {
    name: 'fleet-dashboard-routes',
    generateBundle(_, bundle) {
      // The hub serves two scripts by name. A new shared chunk would leave the dashboard blank.
      const scripts = Object.values(bundle).filter(file => file.type === 'chunk').map(file => file.fileName).sort();
      if (scripts.join(',') !== 'selectorReview.js,ui.js') {
        this.error(`Check the hub's dashboard routes for the generated scripts: ${scripts.join(', ')}`);
      }
    },
  }, {
    name: 'fleet-component-notice',
    writeBundle({ dir }) {
      if (dir) appendFileSync(join(dir, 'THIRD-PARTY-LICENSES.txt'), `\n${readFileSync(new URL('./NOTICE', import.meta.url), 'utf8')}`);
    },
  }],
  define: { 'process.env.NODE_ENV': JSON.stringify('production') },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    lib: { entry: 'src/main.tsx', formats: ['es'], fileName: () => 'ui.js', cssFileName: 'ui' },
    rolldownOptions: {
      // Let the lazy YAML editor reuse validation from ui.js without a third request.
      preserveEntrySignatures: 'allow-extension',
      output: { chunkFileNames: '[name].js', minify: true, comments: false },
    },
    license: { fileName: 'THIRD-PARTY-LICENSES.txt' },
    reportCompressedSize: false,
  },
});
