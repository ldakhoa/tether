import test from 'node:test';
import assert from 'node:assert/strict';
import { fpsForGaps, displayFps } from '../../Web/src/lib/displayRate.ts';

const gaps = (hz: number, count = 30) => Array.from({ length: count }, () => 1000 / hz);

test('a page asks for what its display shows, from 60 to 120 frames a second', () => {
  for (const [hz, fps] of [[60, 60], [59.94, 60], [30, 60], [72, 72], [90, 90], [120, 120], [119.88, 120], [144, 120], [240, 120]]) {
    assert.equal(fpsForGaps(gaps(hz)), fps, `${hz} Hz`);
  }
});

test('late refreshes and missing ones do not change the answer', () => {
  assert.equal(fpsForGaps([...gaps(120, 24), 40, 25, 16.7, 16.7, 60, 33]), 120);
  assert.equal(fpsForGaps(gaps(60).map((gap, index) => gap + (index % 2 ? 1.5 : -1.5))), 60);
  assert.equal(fpsForGaps([]), 60);
  assert.equal(fpsForGaps([0, 0, 0]), 60);
});

test('60 until the display has been measured', () => {
  assert.equal(displayFps(), 60);
});
