import assert from 'node:assert/strict';
import { test } from 'node:test';
import { displayPixels, formatScreen, pngSize } from '../../Web/src/lib/screenInfo.ts';

/** The first bytes of a PNG: its signature and the size in its IHDR chunk. */
function png(width: number, height: number): Uint8Array {
  const bytes = new Uint8Array(32);
  bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52]);
  new DataView(bytes.buffer).setUint32(16, width);
  new DataView(bytes.buffer).setUint32(20, height);
  return bytes;
}

test('a PNG states its size, also when it starts part-way into a buffer', () => {
  assert.deepEqual(pngSize(png(1206, 2622)), { width: 1206, height: 2622 });
  const framed = new Uint8Array([7, 7, ...png(2622, 1206)]).subarray(2);
  assert.deepEqual(pngSize(framed), { width: 2622, height: 1206 });
  assert.equal(pngSize(new Uint8Array(40)), null);
  assert.equal(pngSize(png(1, 1).subarray(0, 20)), null);
});

test('a screenshot of a turned device is read the way round the display is', () => {
  const points = { width: 402, height: 874 };
  assert.deepEqual(displayPixels({ width: 1206, height: 2622 }, points), { width: 1206, height: 2622 });
  assert.deepEqual(displayPixels({ width: 2622, height: 1206 }, points), { width: 1206, height: 2622 });
  // The other display of a foldable has another shape.
  assert.equal(displayPixels({ width: 2000, height: 2200 }, points), null);
});

test('the Screen row reads as the Mac writes it, with the display’s pixels and scale', () => {
  const words = (text: string) => text.replaceAll(' ', ' ');
  const iphone = { width: 402, height: 874 };
  assert.equal(words(formatScreen('ios', iphone, { width: 1206, height: 2622 })), '402 × 874 pt, 1206 × 2622 px, @3x');
  assert.equal(words(formatScreen('android', { width: 411.43, height: 914.29 }, { width: 1080, height: 2400 })),
    '411 × 914 dp, 1080 × 2400 px, 420 dpi');
  // Until a screenshot has been read, only what is known.
  assert.equal(words(formatScreen('ios', iphone, null)), '402 × 874 pt');
});
