import assert from 'node:assert/strict';
import test from 'node:test';
import { viewports, layout, viewOutput, layoutOutput } from '../layout.mjs';
const duo = (o = {}) => viewOutput.parse(viewports({ device: 'iphone-duo', ...o }));
const box = (x, y, width = 44, height = 44) => ({ x, y, width, height });
const check = (rects, options = {}) =>
  layoutOutput.parse(layout({ viewport: 'duo-both', rects, ...options }));

test('Tether upright app dimensions and device orientations', () => {
  assert.deepEqual(
    duo().viewports.map((v) => [v.id, v.width, v.height]),
    [
      ['duo-inner', 951, 669],
      ['duo-cover', 466, 678],
    ],
  );
  assert.deepEqual(duo().postures, { open: 180, halfOpen: 130, closed: 0 });
  for (const [device, w, h] of [
    ['iphone', 402, 874],
    ['ipad', 820, 1180],
  ]) {
    const r = viewOutput.parse(viewports({ device }));
    assert.deepEqual(
      r.viewports.map((p) => [p.width, p.height]),
      [
        [w, h],
        [h, w],
      ],
    );
    assert.equal(r.steps, undefined);
  }
});
test('the same intermediate angle retains the previous display', () => {
  const path = duo({ angles: [180, 130, 40, 39, 21, 20, 0, 20, 21, 39, 40, 180] }).steps;
  assert.deepEqual(
    path.filter((x) => x.changed).map((x) => x.angle),
    [20, 40],
  );
  assert.equal(path[4].display, 'inner');
  assert.equal(path[8].display, 'cover');
  assert.equal(duo({ angles: [30], startDisplay: 'cover' }).steps[0].display, 'cover');
});
test('edge contacts fit, touching controls do not overlap', () => {
  const r = check([box(0, 0), box(44, 0), box(422, 625)]);
  for (const p of r.reports) {
    assert.equal(p.clipped.length, 0);
    assert.equal(p.overlapCount, 0);
  }
});
test('a fixed button clips only on the cover and gives an exact shift', () => {
  const r = check([box(420, 14, 80)]);
  assert.deepEqual(r.newlyClipped, [1]);
  assert.deepEqual(r.reports[1].clipped, [
    {
      index: 1,
      overflow: { left: 0, top: 0, right: 34, bottom: 0 },
      visiblePercent: 57.5,
      fitOffset: { dx: -34, dy: 0 },
    },
  ]);
  assert.deepEqual(check([box(386, 14, 80)]).newlyClipped, []);
});
test('matching reflowed rectangles are checked, not scaled from the other screen', () => {
  const r = check([box(820, 65, 120), box(0, 630)], { coverRects: [box(322, 65, 120), box(0, 630)] });
  assert.equal(r.mode, 'adaptive');
  assert.deepEqual(r.newlyClipped, []);
  assert.deepEqual(r.noLongerClipped, [2]);
  assert.equal(r.reports[0].clipped[0].overflow.bottom, 5);
});
test('off-screen, oversized, fractional bounds and minimum dimensions', () => {
  const r = check([box(-10, -0.5, 500, 678), box(490, 700), box(0.25, 1.25, 43.5, 44)], {
    viewport: 'duo-cover',
    minTarget: 44,
  });
  assert.equal(r.reports[0].clipped[0].fitOffset, null);
  assert.deepEqual(r.reports[0].clipped[0].overflow, { left: 10, right: 24, top: 0.5, bottom: 0 });
  assert.equal(r.reports[0].clipped[1].visiblePercent, 0);
  assert.deepEqual(r.reports[0].undersized, [3]);
});
test('only visible intersections count, maximum detail is bounded', () => {
  const r = check([box(456, 4), box(460, 6)]);
  assert.deepEqual(r.reports[1].overlaps, [{ first: 1, second: 2, width: 6, height: 42 }]);
  assert.equal(check([box(480, 1), box(500, 1)]).reports[1].overlapCount, 0);
  const crowded = check(Array.from({ length: 16 }, () => box(5, 2))).reports[0];
  assert.equal(crowded.overlapCount, 120);
  assert.equal(crowded.overlaps.length, 16);
});
test('reject mismatched inputs, unknown labels or unnecessary data', () => {
  assert.throws(() => check([box(2, 2)], { coverRects: [box(0, 2), box(0, 2)] }), RangeError);
  assert.throws(
    () => check([box(1, 1)], { viewport: 'ipad-landscape', coverRects: [box(2, 2)] }),
    RangeError,
  );
  for (const rect of [
    box(NaN, 1),
    box(0, 0, Infinity),
    box(1, 2, 0),
    box(1, 0, -1),
    { ...box(1, 1), label: 'example' },
  ])
    assert.throws(() => check([rect]));
  assert.throws(() => check([box(3, 3)], { screenshot: 'not needed' }));
  assert.throws(() => check(Array(17).fill(box(0, 0))));
  assert.throws(() => check([]));
  assert.throws(() => duo({ angles: [181] }));
  assert.throws(() => duo({ angles: [0.125] }));
  assert.throws(() => viewports({ device: 'iphone', angles: [10] }), RangeError);
});
test('moving a rectangle by fitOffset removes all overflow for both screens', () => {
  let moved = 0;
  for (const viewport of ['duo-inner', 'duo-cover'])
    for (const x of [-1000, -12.25, 0, 156, 901, 1200])
      for (const y of [-200, -5.5, 0, 302, 698, 900]) {
        const b = box(x, y, 87, 36);
        const c = check([b], { viewport }).reports[0].clipped[0];
        if (!c) continue;
        const { dx, dy } = c.fitOffset;
        moved++;
        assert.equal(check([box(x + dx, y + dy, 87, 36)], { viewport }).reports[0].clipped.length, 0);
      }
  assert.equal(moved, 64);
});
