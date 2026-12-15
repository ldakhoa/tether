import assert from 'node:assert/strict';
import test from 'node:test';
import { FleetQuality } from '../../Web/src/lib/fleetQuality.ts';

function viewer() {
  const quality = new FleetQuality();
  let now = 0;
  function frames(count: number, decode = 4, transit: number | undefined = undefined, missed = false, interval = 100) {
    const changes = [];
    for (let frame = 0; frame < count; frame++) {
      if (missed) quality.missed();
      if (quality.decoded(now, decode, transit, 60)) changes.push([quality.fps(60), quality.longSide(1600)]);
      now += interval;
    }
    return changes;
  }
  return { quality, frames, time: () => now };
}

test('persistent late frames lower fps before pixels, with slower probes in the opposite order', () => {
  const { quality, frames } = viewer();
  assert.deepEqual(frames(30, 5, 240), []);
  assert.deepEqual(frames(300, 5, 240), [[24, 1600], [15, 1600], [15, 960], [15, 640]]);
  assert.equal(quality.fps(8), 8);
  assert.equal(quality.longSide(160), 160);
  assert.equal(quality.longSide(500), 320);
  assert.equal(quality.longSide(1000), 500);
  assert.deepEqual(frames(90), []);
  assert.deepEqual(frames(550), [[15, 960], [15, 1600], [24, 1600], [60, 1600]]);
});

test('decoder queue overflow and slow decoding work without host clock synchronization', () => {
  for (const [decode, missed] of [[85, false], [2, true]] as const) {
    const { frames } = viewer();
    assert.deepEqual(frames(200, decode, undefined, missed), [[24, 1600], [15, 1600], [15, 960], [15, 640]]);
  }
});

test('short congestion, sparse updates, bad clocks and interrupted samples never accumulate pressure', () => {
  const { quality, frames } = viewer();
  for (let cycle = 0; cycle < 10; cycle++) {
    frames(20, 90);
    frames(14, 5, cycle % 2 ? -500 : 99_000);
  }
  quality.resetSamples();
  frames(40, 200, 500, true, 600);
  frames(20, 200, 500, true, 2500);
  assert.equal(quality.level, 0);
  assert.equal(quality.decoded(NaN, 90, 500, 60), false);
  assert.equal(quality.decoded(1, -1, 500, 60), false);
  for (let cycle = 0; cycle < 6; cycle++) {
    quality.resetSamples();
    frames(29, 100);
  }
  assert.equal(quality.level, 0);
});

test('a rejected replacement restores the old quality and waits before retrying', () => {
  const { quality, frames, time } = viewer();
  assert.deepEqual(frames(31, 100), [[24, 1600]]);
  quality.rejected(0, time());
  assert.equal(quality.fps(60), 60);
  assert.deepEqual(frames(180, 100), []);
  assert.deepEqual(frames(1, 100), [[24, 1600]]);
});
