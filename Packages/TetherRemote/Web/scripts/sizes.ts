// Prints what a built folder weighs as a browser receives it: each file's size compressed with
// Brotli (text) or as it is (pictures and the demo's recorded shells, already compressed), largest
// first, and the totals. The demo's screenshots are summed on one line of their own: a visitor
// loads only those of the screens shown. Used by `pnpm run build:demo`; nothing is written.
//
//   node scripts/sizes.ts <built folder>

import { readdirSync, readFileSync, statSync } from 'node:fs';
import { extname, join, relative } from 'node:path';
import { brotliCompressSync, constants } from 'node:zlib';

const COMPRESSIBLE = new Set(['.html', '.js', '.css', '.svg', '.json', '.txt']);

const folder = process.argv[2];
if (!folder) {
  console.error('usage: node scripts/sizes.ts <built folder>');
  process.exit(2);
}

function files(directory: string): string[] {
  return readdirSync(directory).flatMap((name) => {
    const path = join(directory, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });
}

const rows = files(folder)
  .filter((path) => !path.endsWith('.br') && !path.endsWith('.gz') && !path.endsWith('LICENSES.txt'))
  .map((path) => {
    const data = readFileSync(path);
    const sent = COMPRESSIBLE.has(extname(path))
      ? brotliCompressSync(data, { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } }).length
      : data.length;
    return { name: relative(folder, path), size: data.length, sent };
  })
  .sort((a, b) => b.sent - a.sent);

const kb = (bytes: number) => `${(bytes / 1024).toFixed(1)} KB`.padStart(10);
const sum = (list: typeof rows, key: 'sent' | 'size') => list.reduce((total, row) => total + row[key], 0);
const screenshots = rows.filter((row) => extname(row.name) === '.webp');
/** What a file is for, where its name does not say. */
function note(name: string): string {
  if (/(^|\/)duo-[^/]*\.bin$/.test(name)) return ', the 3D iPhone Duo\'s recorded shells, loaded after the first picture';
  return '';
}
for (const row of rows) {
  if (!screenshots.includes(row)) console.log(`${kb(row.sent)}  ${kb(row.size)}  ${row.name}${note(row.name)}`);
}
if (screenshots.length) {
  console.log(`${kb(sum(screenshots, 'sent'))}  ${kb(sum(screenshots, 'size'))}  ${screenshots.length} screenshots (.webp), each loaded when its screen is shown or a tap away`);
}
console.log(`${kb(sum(rows, 'sent'))}  in all, as sent with Brotli (first column; the second is the file's size)`);
