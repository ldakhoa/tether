import assert from 'node:assert/strict';
import { test } from 'node:test';
import { StreamLatency, streamLatency } from '../../Web/src/lib/streamLatency.ts';

test('only the selected stream contributes, once per drawn frame', () => {
  assert.equal(streamLatency, null);
  const recorder = new StreamLatency();
  recorder.received(1, 100, 1, 0);
  recorder.select(1);
  recorder.drawn(1, 100, 2);
  assert.equal(recorder.summary('live').frames, 0);
  recorder.received(1, 101, 10, 5);
  recorder.received(2, 101, 20, 7);
  recorder.decoded(2, 101, 21);
  recorder.decoded(1, 101, 12);
  recorder.decoded(1, 101, 14);
  recorder.drawn(2, 101, 25);
  recorder.drawn(1, 101, 30);
  recorder.drawn(1, 101, 40);
  recorder.received(1, 102, 41, 40);
  assert.deepEqual(recorder.summary('session'), {
    frames: 1, synchronizedFrames: 1,
    captureToReceiveMs: { median: 5, p95: 5 },
    receiveToDecodeMs: { median: 2, p95: 2 },
    decodeToDrawMs: { median: 18, p95: 18 },
    receiveToDrawMs: { median: 20, p95: 20 },
    captureToDrawMs: { median: 25, p95: 25 },
  });
  recorder.select(2);
  recorder.drawn(2, 102, 45);
  assert.equal(recorder.summary('live').frames, 0);
  recorder.received(2, 103, 46, 45);
  recorder.drawn(2, 103, 47);
  recorder.select(null);
  assert.equal(recorder.tracks(2), false);
  assert.equal(recorder.summary('session').frames, 0);
});

test('missing or invalid clock offsets never turn into host latency samples', () => {
  const recorder = new StreamLatency();
  recorder.select(1);
  for (const [index, capture] of [undefined, NaN, Infinity, -Infinity, 51].entries()) {
    recorder.received(1, index, 50, capture);
    recorder.drawn(1, index, 51 + index);
  }
  recorder.received(1, 100, 55, 40);
  recorder.drawn(1, 100, 54);
  recorder.received(1, 101, 55, 40);
  recorder.drawn(1, 101, NaN);
  assert.deepEqual(recorder.summary('live'), {
    frames: 5, synchronizedFrames: 0,
    captureToReceiveMs: null, receiveToDecodeMs: null, decodeToDrawMs: null,
    receiveToDrawMs: { median: 3, p95: 4.8 }, captureToDrawMs: null,
  });
});

test('capture, decode and draw percentiles describe each drawn frame, not differences of percentiles', () => {
  const recorder = new StreamLatency();
  recorder.select(7);
  for (const [index, [received, decoded]] of [[10, 12], [20, 29], [5, 25]].entries()) {
    recorder.received(7, index, received, 0);
    recorder.decoded(7, index, decoded);
    recorder.drawn(7, index, 30);
  }
  const sample = recorder.summary('live');
  assert.equal(sample.captureToReceiveMs?.median, 10);
  assert.equal(sample.receiveToDecodeMs?.median, 9);
  assert.equal(sample.decodeToDrawMs?.median, 5);
  assert.equal(sample.receiveToDrawMs?.median, 20);
  assert.equal(sample.captureToDrawMs?.median, 30);
});

test('invalid decoder timing does not discard a valid draw, and decoding needs no host clock', () => {
  const recorder = new StreamLatency();
  recorder.select(1);
  for (const [index, decoded] of [NaN, Infinity, -1, 99, 5].entries()) {
    recorder.received(1, index, 5);
    recorder.decoded(1, index, decoded);
    recorder.drawn(1, index, 8);
    recorder.decoded(1, index, 6);
  }
  const sample = recorder.summary('live');
  assert.equal(sample.frames, 5);
  assert.equal(sample.captureToReceiveMs, null);
  assert.deepEqual(sample.receiveToDecodeMs, { median: 0, p95: 0 });
  assert.deepEqual(sample.decodeToDrawMs, { median: 3, p95: 3 });
});

test('live and console percentiles use the latest 300 and 3,600 drawn frames respectively', () => {
  const recorder = new StreamLatency();
  recorder.select(1);
  for (let frame = 1; frame <= 4000; frame++) {
    recorder.received(1, frame, 10, 7);
    recorder.drawn(1, frame, 10 + frame);
  }
  const live = recorder.summary('live');
  assert.equal(live.frames, 300);
  assert.equal(live.receiveToDrawMs?.median, 3850.5);
  const session = recorder.summary('session');
  assert.equal(session.frames, 3600);
  assert.equal(session.captureToDrawMs?.median, 2203.5);
  assert.equal(session.synchronizedFrames, session.frames);
});

test('skipped frames cannot accumulate without bound or displace drawn samples', () => {
  const recorder = new StreamLatency();
  recorder.select(3);
  for (let frame = 1; frame <= 200; frame++) recorder.received(3, frame, frame);
  recorder.drawn(3, 1, 202);
  recorder.drawn(3, 200, 203);
  const summary = recorder.summary('session');
  assert.equal(summary.frames, 1);
  assert.equal(summary.receiveToDrawMs?.median, 3);
});
