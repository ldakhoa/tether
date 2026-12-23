import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { picturePlace } from '../../Web/src/lib/frame.ts';
import {
  LOUPE_CELL_COUNTS,
  LOUPE_SIDE,
  MAGNIFIER_DETAILS,
  RECENT_COLOR_LIMIT,
  addingRecentColor,
  clampZoom,
  detailText,
  displayP3Text,
  formatMeasure,
  hexColor,
  hsbText,
  loupeFrame,
  loupeLayout,
  nudgePixel,
  pagePointOfPixel,
  parseDetail,
  pixelAt,
  positionText,
  recentColors,
  rgbText,
} from '../../Web/src/lib/magnifier.ts';

const mac = readFileSync(new URL('../../../../App/Sources/DesignTools/MagnifierTool.swift', import.meta.url), 'utf8');

test('the loupe is laid out as on the Mac', () => {
  assert.equal(LOUPE_SIDE, Number(mac.match(/static let side: CGFloat = (\d+)/)?.[1]));
  assert.deepEqual([...LOUPE_CELL_COUNTS], JSON.parse(mac.match(/static let cellCounts = (\[[\d, ]+\])/)?.[1] ?? '[]'));
  assert.equal(RECENT_COLOR_LIMIT, Number(mac.match(/static let limit = (\d+)/)?.[1]));
  const titles = [...mac.matchAll(/case \.\w+: "([^"]+)"/g)].map(([, title]) => title).slice(0, 4);
  assert.deepEqual(MAGNIFIER_DETAILS.map((detail) => detail.label), titles);
  assert.equal(clampZoom(-3), 0);
  assert.equal(clampZoom(9), 3);
  assert.deepEqual(loupeLayout(0), { cellCount: 9, cellSize: 156 / 9, showsGridLines: true });
  assert.equal(loupeLayout(3).showsGridLines, false);
});

test('the loupe sits below and right of the pointer, and flips at the edges', () => {
  const area = { x: 0, y: 0, width: 400, height: 800 };
  const size = { width: 156, height: 200 };
  assert.deepEqual(loupeFrame(size, { x: 50, y: 50 }, area), { x: 68, y: 68, width: 156, height: 200 });
  assert.deepEqual(loupeFrame(size, { x: 380, y: 780 }, area), { x: 206, y: 562, width: 156, height: 200 });
});

test('a point on the page finds the device pixel under it', () => {
  const screen = { x: 100, y: 50, width: 200, height: 400 };
  const pixels = { width: 600, height: 1200 };
  assert.deepEqual(pixelAt({ x: 100, y: 50 }, screen, pixels), { x: 0, y: 0 });
  assert.deepEqual(pixelAt({ x: 300, y: 450 }, screen, pixels), { x: 599, y: 1199 });
  assert.deepEqual(pixelAt({ x: 200, y: 250 }, screen, pixels), { x: 300, y: 600 });
  assert.equal(pixelAt({ x: 99, y: 250 }, screen, pixels), null);
  assert.deepEqual(pagePointOfPixel({ x: 0, y: 0 }, screen, pixels), { x: 100 + 1 / 6, y: 50 + 1 / 6 });
  assert.deepEqual(nudgePixel({ x: 0, y: 5 }, -10, 1, pixels), { x: 0, y: 6 });
  assert.deepEqual(nudgePixel(null, 1, 0, pixels), { x: 301, y: 600 });
});

test('a picture drawn on whole pixels of the display is read where it is drawn', () => {
  // 188.3 by 409.4 CSS pixels at a pixel ratio of 2: the host sent 378 by 820, drawn from 20 on.
  const screen = { x: 20.35, y: 12.2, width: 188.3, height: 409.4 };
  const pixels = { width: 378, height: 820 };
  const drawn = picturePlace(screen, pixels, 2);
  assert.deepEqual(pixelAt({ x: 27.25, y: 12.25 }, drawn, pixels), { x: 14, y: 0 });
  assert.equal(pixelAt({ x: 27.25, y: 12.25 }, screen, pixels)?.x, 13, 'the place of the screen is not that of its pixels');
  // Each pixel of the picture is one of the display's, in both directions, and also for a pointer
  // on whole CSS pixels, which is exactly between two of them.
  for (let column = 0; column < pixels.width; column += 1) {
    const pixel = { x: column, y: column };
    const middle = pagePointOfPixel(pixel, drawn, pixels);
    assert.ok(Math.abs(middle.x - (20.25 + column / 2)) + Math.abs(middle.y - (12.25 + column / 2)) < 1e-9);
    assert.deepEqual(pixelAt(middle, drawn, pixels), pixel);
    assert.deepEqual(pixelAt({ x: 20 + column / 2, y: 12 + column / 2 }, drawn, pixels), pixel);
  }
});

test('the colour and position read as on the Mac', () => {
  const blue = { red: 52, green: 120, blue: 246 };
  assert.equal(hexColor(blue), '#3478F6');
  assert.equal(hexColor({ red: 0, green: 0, blue: 0 }), '#000000');
  assert.equal(rgbText(blue), 'RGB 52 120 246');
  assert.equal(hsbText(blue), 'HSB 219° 79% 96%');
  assert.equal(hsbText({ red: 255, green: 255, blue: 255 }), 'HSB 0° 0% 100%');
  assert.equal(displayP3Text({ red: 255, green: 0, blue: 0 }), 'P3 0.917 0.200 0.139');
  assert.equal(displayP3Text({ red: 255, green: 255, blue: 255 }), 'P3 1.000 1.000 1.000');
  assert.equal(detailText('none', blue), null);
  assert.equal(detailText('rgb', blue), 'RGB 52 120 246');
  assert.equal(parseDetail('hsb'), 'hsb');
  assert.equal(parseDetail('nonsense'), 'rgb');
  assert.equal(formatMeasure(12), '12');
  assert.equal(formatMeasure(12.5), '12.5');
  assert.equal(formatMeasure(1 / 3), '0.33');
  assert.equal(positionText({ x: 10, y: 20 }, { width: 1 / 3, height: 1 / 3 }), '3.5, 6.83 pt · 10, 20 px');
});

test('recent colours keep the newest first, once each, eight at most', () => {
  assert.deepEqual(recentColors('#000000,nonsense,#FFFFFF,'), ['#000000', '#FFFFFF']);
  let stored = '';
  for (let i = 0; i < 10; i++) stored = addingRecentColor(`#00000${i}`.slice(0, 7).padEnd(7, '0'), stored);
  assert.equal(recentColors(stored).length, 8);
  stored = addingRecentColor('#ABCDEF', '#123456,#ABCDEF');
  assert.equal(stored, '#ABCDEF,#123456');
});
