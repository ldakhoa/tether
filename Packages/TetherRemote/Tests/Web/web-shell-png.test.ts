import assert from 'node:assert/strict';
import { test } from 'node:test';
import { crc32, deflateSync } from 'node:zlib';
import { decodeShellPng } from '../../Web/src/lib/shellPng.ts';

type Bytes = Uint8Array<ArrayBuffer>;

function chunk(type: string, body: Uint8Array): Bytes {
  const out = new Uint8Array(12 + body.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, body.length);
  for (let i = 0; i < 4; i += 1) out[4 + i] = type.charCodeAt(i);
  out.set(body, 8);
  view.setUint32(8 + body.length, crc32(out.subarray(4, 8 + body.length)));
  return out;
}

function join(parts: Uint8Array[]): Bytes {
  const out = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

function paeth(left: number, up: number, upLeft: number): number {
  const estimate = left + up - upLeft;
  const distances = [Math.abs(estimate - left), Math.abs(estimate - up), Math.abs(estimate - upLeft)];
  const nearest = Math.min(...distances);
  return [left, up, upLeft][distances.indexOf(nearest)];
}

/** The rows of `rgba` as a PNG stores them: a filter byte, then the row with that filter applied. */
function filtered(rgba: Uint8Array, width: number, height: number, filterOf: (row: number) => number): Bytes {
  const stride = width * 4;
  const out = new Uint8Array((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const filter = filterOf(y);
    const at = y * (stride + 1);
    out[at] = filter;
    for (let i = 0; i < stride; i += 1) {
      const left = i >= 4 ? rgba[y * stride + i - 4] : 0;
      const up = y > 0 ? rgba[(y - 1) * stride + i] : 0;
      const upLeft = y > 0 && i >= 4 ? rgba[(y - 1) * stride + i - 4] : 0;
      const predicted = [0, left, up, (left + up) >> 1, paeth(left, up, upLeft)][filter] ?? 0;
      out[at + 1 + i] = rgba[y * stride + i] - predicted;
    }
  }
  return out;
}

interface Options {
  /** The filter of each row; the host's is 1 ("Sub"). */
  filterOf?: (row: number) => number;
  depth?: number;
  colour?: number;
  interlace?: number;
  /** How many IDAT chunks the compressed data is cut into. */
  pieces?: number;
  /** Replaces the compressed data. */
  compressed?: Uint8Array;
}

function png(rgba: Uint8Array, width: number, height: number, options: Options = {}): Bytes {
  const header = new Uint8Array(13);
  const view = new DataView(header.buffer);
  view.setUint32(0, width);
  view.setUint32(4, height);
  header[8] = options.depth ?? 8;
  header[9] = options.colour ?? 6;
  header[12] = options.interlace ?? 0;
  const compressed = options.compressed
    ?? deflateSync(filtered(rgba, width, height, options.filterOf ?? (() => 1)));
  const pieces = options.pieces ?? 1;
  const size = Math.ceil(compressed.length / pieces);
  const data: Bytes[] = [];
  for (let at = 0; at < compressed.length; at += size) {
    data.push(chunk('IDAT', compressed.subarray(at, at + size)));
    // Chunks the decoder has no use for may sit anywhere, as the host's colour and metadata do.
    if (data.length === 1) data.push(chunk('tEXt', new TextEncoder().encode('Comment\0between')));
  }
  return join([
    new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', header),
    chunk('sRGB', new Uint8Array([0])),
    ...data,
    chunk('IEND', new Uint8Array(0)),
  ]);
}

/** A picture with every kind of pixel: opaque, clear and translucent, with no two rows alike. */
function picture(width: number, height: number): Bytes {
  const rgba = new Uint8Array(width * height * 4);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const at = (y * width + x) * 4;
      rgba[at] = (x * 37 + y * 11) & 255;
      rgba[at + 1] = (x * x + y * 53) & 255;
      rgba[at + 2] = (255 - x * 19 + y * y) & 255;
      rgba[at + 3] = [255, 0, (x * 29 + y * 71) & 255][(x + y) % 3];
    }
  }
  return rgba;
}

function premultiplied(rgba: Uint8Array): Bytes {
  const out = new Uint8Array(rgba.length);
  for (let at = 0; at < rgba.length; at += 4) {
    const alpha = rgba[at + 3];
    for (let c = 0; c < 3; c += 1) out[at + c] = Math.round((rgba[at + c] * alpha) / 255);
    out[at + 3] = alpha;
  }
  return out;
}

test('a shell as the host writes it decodes to premultiplied pixels, top row first', async () => {
  const rgba = picture(23, 17);
  const decoded = await decodeShellPng(png(rgba, 23, 17, { pieces: 3 }));
  assert.equal(decoded.width, 23);
  assert.equal(decoded.height, 17);
  assert.equal(decoded.pixels.length, 23 * 17 * 4);
  assert.deepEqual(decoded.pixels, premultiplied(rgba));
});

test('every row filter is undone', async () => {
  const rgba = picture(31, 12);
  const expected = premultiplied(rgba);
  for (const filter of [0, 1, 2, 3, 4]) {
    const decoded = await decodeShellPng(png(rgba, 31, 12, { filterOf: () => filter }));
    assert.deepEqual(decoded.pixels, expected, `filter ${filter}`);
  }
  const mixed = await decodeShellPng(png(rgba, 31, 12, { filterOf: (row) => (row * 3 + 4) % 5 }));
  assert.deepEqual(mixed.pixels, expected, 'a different filter on each row');
});

test('every colour at every opacity is premultiplied with rounding', async () => {
  const rgba = new Uint8Array(256 * 256 * 4);
  for (let alpha = 0; alpha < 256; alpha += 1) {
    for (let value = 0; value < 256; value += 1) {
      const at = (alpha * 256 + value) * 4;
      rgba[at] = value;
      rgba[at + 1] = 255 - value;
      rgba[at + 2] = value ^ 0x55;
      rgba[at + 3] = alpha;
    }
  }
  const decoded = await decodeShellPng(png(rgba, 256, 256));
  assert.deepEqual(decoded.pixels, premultiplied(rgba));
});

test('a single pixel and a single column decode', async () => {
  const one = await decodeShellPng(png(new Uint8Array([200, 100, 50, 128]), 1, 1));
  assert.deepEqual([...one.pixels], [100, 50, 25, 128]);
  const column = picture(1, 9);
  const decoded = await decodeShellPng(png(column, 1, 9, { filterOf: (row) => row % 5 }));
  assert.deepEqual(decoded.pixels, premultiplied(column));
});

test('a shell inside a larger buffer decodes', async () => {
  const rgba = picture(8, 8);
  const file = png(rgba, 8, 8);
  const message = new Uint8Array(file.length + 32);
  message.set(file, 21);
  const decoded = await decodeShellPng(message.subarray(21, 21 + file.length));
  assert.deepEqual(decoded.pixels, premultiplied(rgba));
});

test('what is not a plain 8-bit RGBA picture is refused', async () => {
  const rgba = picture(4, 4);
  await assert.rejects(decodeShellPng(new Uint8Array([1, 2, 3])), /not a PNG/);
  await assert.rejects(decodeShellPng(new TextEncoder().encode('<html>no picture here</html>')), /not a PNG/);
  await assert.rejects(decodeShellPng(png(rgba, 4, 4, { colour: 2 })), /not plain 8-bit RGBA/);
  await assert.rejects(decodeShellPng(png(rgba, 4, 4, { depth: 16 })), /not plain 8-bit RGBA/);
  await assert.rejects(decodeShellPng(png(rgba, 4, 4, { interlace: 1 })), /not plain 8-bit RGBA/);
  await assert.rejects(decodeShellPng(png(rgba, 0, 4)), /size out of range/);
  await assert.rejects(decodeShellPng(png(rgba, 20000, 4)), /size out of range/);
});

test('a damaged shell is refused rather than drawn', async () => {
  const rgba = picture(6, 5);
  const whole = png(rgba, 6, 5);
  await assert.rejects(decodeShellPng(whole.subarray(0, whole.length - 20)), /cut short|no picture/);
  await assert.rejects(decodeShellPng(whole.subarray(0, 8 + 25)), /no picture/);
  // Pixels for a picture one row shorter than the header says.
  await assert.rejects(
    decodeShellPng(png(rgba, 6, 5, { compressed: deflateSync(filtered(rgba, 6, 4, () => 1)) })),
    /wrong length/,
  );
  await assert.rejects(
    decodeShellPng(png(rgba, 6, 5, { filterOf: (row) => (row === 2 ? 7 : 1) })),
    /filter unknown/,
  );
  await assert.rejects(decodeShellPng(png(rgba, 6, 5, { compressed: new Uint8Array([1, 2, 3, 4, 5, 6]) })));
});
