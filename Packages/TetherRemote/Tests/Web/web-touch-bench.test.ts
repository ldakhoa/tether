import assert from 'node:assert/strict';
import { test } from 'node:test';
import { analyseTouches } from '../../Web/scripts/touch-bench.ts';

const frame = {
  captureUs: 1001, bytes: 256, keyframe: false, captureMs: 170,
  arrivedMs: 179, decodedMs: 181, drawnMs: 195,
};
const tap = {
  down: 100, up: 145, expected: 21, action: 21, native: 157, captureUs: 1001,
  visible: 196, offsets: [],
};

test('tap latency starts at release and ends on the matching picture, with hold time reported separately', () => {
  const result = analyseTouches([tap], [{ ...frame, captureUs: 1000, decodedMs: 175 }, frame]);
  assert.equal(result.missed, 0);
  assert.equal(result.tapMs?.median, 51);
  assert.equal(result.heldMs?.median, 45);
  assert.equal(result.pressMs?.median, 96);
  assert.equal(result.releaseToAppMs?.median, 12);
  assert.equal(result.appToCaptureMs?.median, 13);
  assert.equal(result.captureToDecodeMs?.median, 11);
  assert.equal(result.decodeToCanvasMs?.median, 15);
  assert.equal(result.firstMoveMs, null);
});

test('unmatched actions, missing frames and stale pictures cannot improve the tap percentiles', () => {
  const result = analyseTouches([
    tap, { ...tap, action: 1 }, { ...tap, visible: 125 }, { ...tap, captureUs: 999 },
    { ...tap, up: undefined }, { ...tap, visible: undefined }, { ...tap, captureUs: 1002 },
  ], [frame, { ...frame, captureUs: 1002, drawnMs: undefined }]);
  assert.equal(result.events, 7);
  assert.equal(result.missed, 6);
  assert.deepEqual(result.tapMs, { count: 1, median: 51, p95: 51, max: 51 });
});

test('scroll speed includes stalls within each drag and excludes the pause between drags', () => {
  const drag = {
    ...tap, move: 116, up: 500, action: 31, expected: 31,
    offsets: [{ at: 195, value: 6 }, { at: 215, value: 50 }, { at: 275, value: 120 }],
  };
  const reverse = {
    ...drag, down: 1000, move: 1016, up: 1500, native: 1057, visible: 1096, captureUs: 2001,
    offsets: [{ at: 1095, value: 120 }, { at: 1115, value: 0 }],
  };
  const result = analyseTouches([drag, reverse], [frame, {
    ...frame, captureUs: 2001, captureMs: 1070, arrivedMs: 1079, decodedMs: 1081, drawnMs: 1095,
  }]);
  assert.equal(result.missed, 0);
  assert.equal(result.firstMoveMs?.count, 2);
  assert.equal(result.firstMoveMs?.median, 80);
  assert.equal(result.tapMs, null);
  assert.equal(result.scrollGapMs?.max, 60);
  assert.equal(result.scrollFps, 30);

  const stopped = analyseTouches([{ ...drag, offsets: drag.offsets.slice(0, 2) }], [frame]);
  assert.equal(stopped.missed, 1);
  assert.equal(stopped.scrollFps, null);
  assert.equal(stopped.firstMoveMs, null);
});
