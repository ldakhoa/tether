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
    rolldownOptions: { output: { chunkFileNames: '[name].js', minify: true, comments: false } },
    license: { fileName: 'THIRD-PARTY-LICENSES.txt' },
    reportCompressedSize: false,
  },
});
