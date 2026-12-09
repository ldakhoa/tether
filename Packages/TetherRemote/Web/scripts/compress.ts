// Writes Brotli (.br) and gzip (.gz) copies beside the built page's text and WebAssembly files,
// so that the host can send them compressed to a browser that accepts it (WebClientServer picks
// the sibling from the request's Accept-Encoding). A copy that would not be smaller is not kept.
// Uses only Node's own zlib.
//
//   node scripts/compress.ts <built folder>

import { readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { extname, join } from 'node:path';
import { brotliCompressSync, constants, gzipSync } from 'node:zlib';

const COMPRESSIBLE = new Set(['.html', '.js', '.css', '.svg', '.wasm', '.json']);

const folder = process.argv[2];
if (!folder) {
  console.error('usage: node scripts/compress.ts <built folder>');
  process.exit(2);
}

function files(directory: string): string[] {
  return readdirSync(directory).flatMap((name) => {
    const path = join(directory, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });
}

let before = 0;
let after = 0;
for (const path of files(folder)) {
  if (path.endsWith('.br') || path.endsWith('.gz')) {
    rmSync(path);
    continue;
  }
  if (!COMPRESSIBLE.has(extname(path))) continue;
  const data = readFileSync(path);
  const brotli = brotliCompressSync(data, {
    params: {
      [constants.BROTLI_PARAM_QUALITY]: constants.BROTLI_MAX_QUALITY,
      [constants.BROTLI_PARAM_SIZE_HINT]: data.length,
    },
  });
  const gzip = gzipSync(data, { level: constants.Z_BEST_COMPRESSION });
  if (brotli.length < data.length) writeFileSync(`${path}.br`, brotli);
  if (gzip.length < data.length) writeFileSync(`${path}.gz`, gzip);
  before += data.length;
  after += Math.min(brotli.length, data.length);
}
console.log(`compressed ${before} bytes to ${after} with Brotli`);
