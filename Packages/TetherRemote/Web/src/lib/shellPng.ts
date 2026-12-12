// Decodes the PNG of an iPhone Duo shell into the bytes WebGL takes, without the browser's image
// decoder.
//
// `createImageBitmap` looks like the obvious way, and in WebKit it is the slow one: the PNG is
// decoded on the page's main thread, the picture is handed to the GPU process, and uploading it
// as a texture then waits on that process to hand the pixels back. While a fold plays, sixty
// shells a second each stall the main thread for that round trip, and the stalls grow as the Mac
// gets busy. Decoded here, in a worker (see `shellDecoder.ts`), a shell reaches WebGL as plain
// bytes and the main thread never waits.
//
// The host writes 8-bit RGBA, not interlaced, one filter per row (PNG's "Sub"). Every filter is
// handled, since the format allows any; other pixel formats are refused and the caller falls
// back to the browser's decoder.

/** A decoded shell: premultiplied RGBA, rows top to bottom. */
export interface ShellPixels {
  width: number;
  height: number;
  /** `width * height * 4` bytes. */
  pixels: Uint8Array<ArrayBuffer>;
}

const SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const IHDR = 0x49484452;
const IDAT = 0x49444154;
const IEND = 0x49454e44;
/** Far above any shell (the host draws at most 4096 points a side at up to three pixels a point). */
const MAX_SIDE = 16384;
const MAX_PIXELS = 1 << 26;

interface Header {
  width: number;
  height: number;
  /** The zlib stream, in the order its pieces appear in the file. */
  data: Uint8Array<ArrayBuffer>[];
}

function readHeader(png: Uint8Array<ArrayBuffer>): Header {
  if (png.length < 8 || SIGNATURE.some((byte, index) => png[index] !== byte)) {
    throw new Error('not a PNG');
  }
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  let width = 0;
  let height = 0;
  const data: Uint8Array<ArrayBuffer>[] = [];
  let offset = 8;
  while (offset + 12 <= png.length) {
    const length = view.getUint32(offset);
    const type = view.getUint32(offset + 4);
    const start = offset + 8;
    if (start + length + 4 > png.length) throw new Error('PNG cut short');
    if (type === IHDR) {
      if (length !== 13) throw new Error('PNG header damaged');
      width = view.getUint32(start);
      height = view.getUint32(start + 4);
      const depth = png[start + 8];
      const colour = png[start + 9];
      const interlace = png[start + 12];
      if (depth !== 8 || colour !== 6 || interlace !== 0 || png[start + 10] !== 0 || png[start + 11] !== 0) {
        throw new Error('PNG is not plain 8-bit RGBA');
      }
      if (width === 0 || height === 0 || width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS) {
        throw new Error('PNG size out of range');
      }
    } else if (type === IDAT) {
      if (width === 0) throw new Error('PNG data before its header');
      data.push(png.subarray(start, start + length));
    } else if (type === IEND) {
      break;
    }
    offset = start + length + 4;
  }
  if (width === 0 || data.length === 0) throw new Error('PNG has no picture');
  return { width, height, data };
}

async function inflate(parts: Uint8Array<ArrayBuffer>[]): Promise<Uint8Array<ArrayBuffer>> {
  if (typeof DecompressionStream !== 'function') throw new Error('no DecompressionStream');
  const stream = new DecompressionStream('deflate');
  const writer = stream.writable.getWriter();
  // A failure shows on the readable side; these promises only repeat it.
  for (const part of parts) writer.write(part).catch(() => {});
  writer.close().catch(() => {});
  return new Uint8Array(await new Response(stream.readable).arrayBuffer());
}

function paeth(left: number, up: number, upLeft: number): number {
  const estimate = left + up - upLeft;
  const toLeft = Math.abs(estimate - left);
  const toUp = Math.abs(estimate - up);
  const toUpLeft = Math.abs(estimate - upLeft);
  if (toLeft <= toUp && toLeft <= toUpLeft) return left;
  return toUp <= toUpLeft ? up : upLeft;
}

/**
 * Undoes the row filters of `raw` (each row a filter byte and `width * 4` filtered bytes) and
 * writes the premultiplied pixels back over the front of the same buffer: a row's pixels land
 * before where its filtered bytes were, so nothing unread is overwritten.
 */
function unfilterAndPremultiply(raw: Uint8Array<ArrayBuffer>, width: number, height: number): Uint8Array<ArrayBuffer> {
  const stride = width * 4;
  let current = new Uint8Array(stride);
  let previous = new Uint8Array(stride);
  let source = 0;
  let target = 0;
  for (let y = 0; y < height; y += 1) {
    const filter = raw[source];
    source += 1;
    switch (filter) {
      case 0:
        for (let i = 0; i < stride; i += 1) current[i] = raw[source + i];
        break;
      case 1:
        for (let i = 0; i < 4; i += 1) current[i] = raw[source + i];
        for (let i = 4; i < stride; i += 1) current[i] = raw[source + i] + current[i - 4];
        break;
      case 2:
        for (let i = 0; i < stride; i += 1) current[i] = raw[source + i] + previous[i];
        break;
      case 3:
        for (let i = 0; i < 4; i += 1) current[i] = raw[source + i] + (previous[i] >> 1);
        for (let i = 4; i < stride; i += 1) current[i] = raw[source + i] + ((current[i - 4] + previous[i]) >> 1);
        break;
      case 4:
        for (let i = 0; i < 4; i += 1) current[i] = raw[source + i] + previous[i];
        for (let i = 4; i < stride; i += 1) {
          current[i] = raw[source + i] + paeth(current[i - 4], previous[i], previous[i - 4]);
        }
        break;
      default:
        throw new Error('PNG row filter unknown');
    }
    source += stride;
    for (let i = 0; i < stride; i += 4, target += 4) {
      const alpha = current[i + 3];
      if (alpha === 255) {
        raw[target] = current[i];
        raw[target + 1] = current[i + 1];
        raw[target + 2] = current[i + 2];
        raw[target + 3] = 255;
      } else if (alpha === 0) {
        raw[target] = 0;
        raw[target + 1] = 0;
        raw[target + 2] = 0;
        raw[target + 3] = 0;
      } else {
        // Rounded division by 255.
        raw[target] = ((current[i] * alpha + 128) * 257) >> 16;
        raw[target + 1] = ((current[i + 1] * alpha + 128) * 257) >> 16;
        raw[target + 2] = ((current[i + 2] * alpha + 128) * 257) >> 16;
        raw[target + 3] = alpha;
      }
    }
    const spare = previous;
    previous = current;
    current = spare;
  }
  return raw.subarray(0, stride * height);
}

/**
 * Decodes a shell's PNG. Rejects when the file is damaged or is not 8-bit RGBA, and where the
 * browser has no `DecompressionStream`.
 */
export async function decodeShellPng(png: Uint8Array<ArrayBuffer>): Promise<ShellPixels> {
  const { width, height, data } = readHeader(png);
  const raw = await inflate(data);
  if (raw.length !== (width * 4 + 1) * height) throw new Error('PNG data has the wrong length');
  return { width, height, pixels: unfilterAndPremultiply(raw, width, height) };
}
