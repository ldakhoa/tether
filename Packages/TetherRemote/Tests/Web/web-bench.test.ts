// Checks the arithmetic of the page's frame timeline (Web/src/lib/bench.ts) under Node: how it
// counts presented, repeated and overwritten frames, the presentation and cadence figures, drops,
// long tasks and the Duo model's frames, on timelines whose answers are known. Run from the
// repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-bench.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import { mock } from 'node:test';
import * as benchModule from '../../Web/src/lib/bench.ts';
import {
  UsageError, describeSwitching, findSimulator, hostArguments, parseLiveCounts, parseOptions, parseStatisticsLine,
  simulatorRefusal, summariseContent, summariseHost, turns, LINK_SCENARIOS, SIMULATOR_SCENARIOS,
} from '../../Web/scripts/bench.ts';
import type { SwitchingSample } from '../../Web/scripts/bench.ts';
import { holdWindows, seeded, startLink } from '../../Web/scripts/link.ts';
import type { Link, LinkShape } from '../../Web/scripts/link.ts';
import { createConnection as connect, createServer as listen } from 'node:net';
import type { Socket } from 'node:net';

const { Bench, buildReport, quantile, stddev } = benchModule;

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

const near = (actual: number, expected: number, tolerance = 1e-6) =>
  assert.ok(Math.abs(actual - expected) <= tolerance, `${actual} is not within ${tolerance} of ${expected}`);

/** A recorder on a clock the test sets. */
function recorder() {
  let time = 0;
  const bench = new Bench({ now: () => time });
  return {
    bench,
    at(ms: number) {
      time = ms;
      return bench;
    },
  };
}

/** Events collected in any order and replayed in time order, as a page's callbacks would run. */
function timeline() {
  const r = recorder();
  const events: Array<{ t: number; run: () => void }> = [];
  return {
    add(t: number, run: (bench: InstanceType<typeof Bench>) => void) {
      events.push({ t, run: () => run(r.at(t)) });
    },
    /** One video frame: bytes arrive, the decoder returns it, it is drawn. */
    frame(captureUs: number, arrivedMs: number, decodedMs: number, drawnMs: number, bytes = 1000) {
      this.add(arrivedMs, (b) => b.frameReceived(captureUs, bytes, false));
      this.add(decodedMs, (b) => b.frameDecoded(captureUs));
      this.add(drawnMs, (b) => b.frameDrawn(captureUs));
    },
    refresh(t: number) {
      this.add(t, (b) => b.recordRefresh(t));
    },
    run() {
      events.sort((x, y) => x.t - y.t).forEach((e) => e.run());
      return r.bench;
    },
  };
}

/** Sets the clock for each time in turn and records a refresh there. */
function refreshes(r: ReturnType<typeof recorder>, times: number[]) {
  for (const t of times) r.at(t).recordRefresh(t);
}

check('quantiles interpolate between ranks, and the standard deviation is the population one', () => {
  near(quantile([1, 2, 3, 4], 0.5), 2.5);
  near(quantile([4, 1, 3, 2], 0), 1);
  near(quantile([4, 1, 3, 2], 1), 4);
  near(quantile([10, 20], 0.95), 19.5);
  assert.ok(Number.isNaN(quantile([], 0.5)));
  near(stddev([2, 4, 4, 4, 5, 5, 7, 9]), 2);
});

check('a steady 60 frames a second on 60 refreshes a second has no repeats, overwrites or cadence error', () => {
  // Frame i is captured at i * 1000/60 ms, arrives 4 ms later, is decoded by +7 and drawn by +8;
  // refresh k runs at 10 + k * 1000/60 ms and shows the newest frame drawn so far.
  const interval = 1000 / 60;
  const t = timeline();
  for (let i = 0; i < 130; i += 1) {
    const captureMs = i * interval;
    t.frame(Math.round(captureMs * 1000) + 1_000_000, captureMs + 4, captureMs + 7, captureMs + 8);
  }
  for (let k = 0; k < 125; k += 1) t.refresh(10 + k * interval);
  const report = t.run().report(300, 1800);
  near(report.rates.received, 60, 1);
  near(report.rates.drawn, 60, 1);
  near(report.rates.presented, 60, 1);
  assert.equal(report.repeated.count, 0);
  assert.equal(report.overwritten, 0);
  assert.equal(report.dropped.total, 0);
  near(report.presentationInterval!.median, interval, 1e-6);
  near(report.presentationInterval!.stddev, 0, 1e-6);
  near(report.cadenceError!.max, 0, 1e-3);
  near(report.stageMs.arrivalToDecoded!.median, 3, 1e-9);
  near(report.stageMs.decodedToDrawn!.median, 1, 1e-9);
  near(report.bitrateMbps, (1000 * 8 * 60) / 1e6, 0.1);
});

check('a stall repeats refreshes, overwrites the frames it held back, and stretches one gap', () => {
  // Refreshes every 16 ms from 10 to 90. Frames are captured every 16 ms (f0 at 0 ... f4 at 64)
  // and arrive 4 ms later. f0 and f1 are drawn in time for refreshes 10 and 26. f2 is held until
  // 60, f3 until 72 and f4 is on time for refresh 90. So refreshes 42 and 58 repeat f1, refresh 74
  // shows f3 (f2 was overwritten) and refresh 90 shows f4.
  const t = timeline();
  const drawn = [9, 25, 60, 72, 88];
  drawn.forEach((at, i) => t.frame((1000 + i * 16) * 1000, i * 16 + 4, at - 0.5, at));
  for (let ms = 10; ms <= 90; ms += 16) t.refresh(ms);
  const report = t.run().report(0, 100);
  assert.equal(report.repeated.count, 2);
  assert.equal(report.overwritten, 1);
  // Presented: f0 at 10, f1 at 26, f3 at 74, f4 at 90: gaps 16, 48, 16 against capture gaps 16, 32, 16.
  near(report.presentationInterval!.median, 16);
  near(report.presentationInterval!.max, 48);
  near(report.cadenceError!.max, 16);
  near(report.cadenceError!.mean, 16 / 3);
  assert.equal(report.cadenceError!.samples, 3);
  assert.equal(report.mainThread.animationFrameIntervalMaxMs, 16);
});

check('a freeze and a jump is seen as missed refreshes and judder per refresh, though the presented frames are evenly timed', () => {
  // Refreshes every 16 ms, except that those at 42, 58 and 74 never ran (the main thread was
  // busy). Frames are captured every 16 ms and arrive in time, and the decoder's outputs wait
  // for the thread: frames 3, 4 and 5 are drawn together at 88, and the refresh at 90 shows 5.
  const t = timeline();
  for (let i = 0; i < 8; i += 1) {
    const drawn = i >= 3 && i <= 5 ? 88 + (i - 3) * 0.1 : i * 16 + 9;
    t.frame((1000 + i * 16) * 1000, i * 16 + 4, drawn - 0.5, drawn);
  }
  for (const ms of [10, 26, 90, 106, 122]) t.refresh(ms);
  const report = t.run().report(0, 130);
  // 10, 26 shown; slots 42, 58, 74 missed; callbacks at 90, 106, 122.
  assert.equal(report.repeated.missed, 3);
  near(report.rates.refreshes * report.window.seconds, 8);
  near(report.rates.animationFrames * report.window.seconds, 5);
  assert.equal(report.repeated.count, 3);
  // Presented: f0, f1, f5 (at 90), f6, f7: the gap 26 -> 90 is 64 ms against a capture gap of 64 ms.
  near(report.presentationInterval!.max, 64);
  near(report.cadenceError!.max, 0, 1e-6);
  // Per refresh slot the freeze shows: three repeats move the picture by nothing in 16 ms, and the jump
  // moves it by four intervals in one.
  near(report.slotCadenceError!.max, 48, 1e-6);
  near(report.slotCadenceError!.mean, (16 * 3 + 48) / 7, 1e-6);
});

check('a frame replaced before any refresh showed it is overwritten, not presented', () => {
  const r = recorder();
  // Three frames drawn at 1, 2 and 3 ms, then one refresh at 10: only the last is shown.
  for (const [i, us] of [1_000_000, 1_001_000, 1_002_000].entries()) {
    r.at(i).frameReceived(us, 100, false);
    r.at(i + 0.5).frameDecoded(us);
    r.at(i + 0.9).frameDrawn(us);
  }
  refreshes(r, [10, 26.7]);
  const report = r.bench.report(0, 100);
  assert.equal(report.overwritten, 2);
  assert.equal(report.dropped.total, 0);
  near(report.rates.presented * report.window.seconds, 1);
});

check('refreshes between frames count as repeats only while the stream is live', () => {
  const r = recorder();
  r.at(1).frameReceived(1_000_000, 100, true);
  r.at(2).frameDecoded(1_000_000);
  r.at(3).frameDrawn(1_000_000);
  // Refreshes 10 to 1000 ms: the first presents, the next ones within 250 ms of the frame's
  // arrival repeat, later ones are an idle screen.
  const times: number[] = [];
  for (let t = 10; t < 1000; t += 100) times.push(t);
  refreshes(r, times);
  const report = r.bench.report(0, 1000);
  // Live refreshes are those at 10, 110 and 210 (within 250 ms of arrival at 1): 3, one new.
  assert.equal(report.repeated.count, 2);
  near(report.repeated.share, 2 / times.length);
  // One drawn frame cannot fill three live refreshes: two repeats are forced, none are excess.
  assert.equal(report.repeated.forced, 2);
  assert.equal(report.repeated.excess, 0);
});

check('drops are counted by cause, with keyframe requests, decoder resets and frames that vanished', () => {
  const r = recorder();
  r.at(100).frameReceived(1, 10, false);
  r.at(100).frameDropped(1, 'waiting');
  r.at(110).frameReceived(2, 10, false);
  r.at(110).frameDropped(2, 'queue');
  r.at(111).frameDropped(2, 'error'); // the first cause stays
  r.at(120).frameReceived(3, 10, false);
  r.at(121).frameReceived(4, 10, false);
  r.at(125).decoderReset();
  r.at(125).framesDiscarded([3, 4]);
  r.at(126).keyframeRequested();
  r.at(130).frameReceived(5, 10, true); // never decoded, never dropped
  r.at(5000).frameReceived(6, 10, false);
  const report = r.bench.report(0, 5000);
  assert.equal(report.dropped.waiting, 1);
  assert.equal(report.dropped.queue, 1);
  assert.equal(report.dropped.error, 0);
  assert.equal(report.dropped.reset, 2);
  assert.equal(report.dropped.total, 4);
  assert.equal(report.dropped.keyframeRequests, 1);
  assert.equal(report.dropped.decoderResets, 1);
  assert.equal(report.dropped.vanished, 1);
  // A window that ends before the events sees none of them.
  const early = r.bench.report(0, 50);
  assert.equal(early.dropped.total, 0);
  assert.equal(early.dropped.keyframeRequests, 0);
});

check('latency runs from the host capture, through the clock the connection gives, to the drawing and the refresh', () => {
  const r = recorder();
  const origin = performance.timeOrigin;
  // The host's clock is 5 s ahead of the page's.
  // Page time p ms is `origin * 1000 + p * 1000` µs on the page's clock.
  r.bench.setClock((hostUs) => hostUs - 5_000_000 + origin * 1000);
  // Captured at page time 100 ms (host time 5_100_000 µs), drawn at 130 ms, shown by the refresh at 140.
  r.at(110).frameReceived(5_100_000, 100, true);
  r.at(125).frameDecoded(5_100_000);
  r.at(130).frameDrawn(5_100_000);
  refreshes(r, [140]);
  const report = r.bench.report(0, 200);
  near(report.latencyMs.toDraw!.median, 30, 1e-3);
  near(report.latencyMs.toPresent!.median, 40, 1e-3);
  near(report.stageMs.arrivalToDecoded!.median, 15, 1e-9);
  near(report.stageMs.decodedToDrawn!.median, 5, 1e-9);
});

check('long tasks and animation-frame intervals fill the main-thread figures for the window', () => {
  const r = recorder();
  r.bench.recordLongTask(100, 60);
  r.bench.recordLongTask(300, 110);
  r.bench.recordLongTask(900, 80); // outside the window
  refreshes(r, [100, 116, 133, 233, 250]);
  const report = r.bench.report(0, 500);
  assert.equal(report.mainThread.longTasks, 2);
  near(report.mainThread.longTaskTotalMs, 170);
  near(report.mainThread.longTaskMaxMs, 110);
  near(report.mainThread.animationFrameIntervalMaxMs!, 100);
  near(report.mainThread.animationFrameIntervalP95Ms!, quantile([16, 17, 100, 17], 0.95));
});

check('the Duo model reports motion, socket bytes, decode times and paints', () => {
  const r = recorder();
  // A burst of 5 frames 16 ms apart, a pause, then a burst of 3 frames 20 ms apart.
  const arrivals = [0, 16, 32, 48, 64, 750, 1000, 1020, 1040];
  arrivals.forEach((t, i) => {
    r.at(t).modelFrameReceived(i + 1, 20_000 + i, 1, i === 5, 21_000 + i, t, 'inner', 90);
    r.at(t + 2).modelFrameDecoded(1, i + 1, 2 + i);
    r.at(t + 3).modelFrameAcknowledged(1, i + 1);
    if (i !== 2) r.at(t + 6).modelFramePainted(1, i + 1, t + 5); // frame 3 is replaced before it paints
  });
  const report = r.bench.report(0, 2000);
  const model = report.model!;
  assert.equal(model.frames, 9);
  // Motion: bursts of 5 and 3 frames: 4 + 2 gaps over 64 + 40 ms.
  near(model.fpsDuringMotion!, 6 / 0.104, 1e-6);
  assert.equal(model.painted, 8);
  assert.equal(model.movingFrames, 8);
  assert.equal(model.paintedDuringMotion, 7);
  near(model.wireBytesPerSecondDuringMotion!, (6 * 21_000 + 25) / 0.104);
  near(model.pngDecodeMs!.max, 10);
  near(model.pngDecodeMs!.median, 6);
  near(model.bytesPerSecond, (9 * 20_000 + 36) / 2);
  near(model.arrivalToDecodeMs!.median, 2);
  near(model.decodeToAckMs!.median, 1);
  near(model.ackToPaintMs!.median, 3);
  near(model.arrivalToPaintMs!.median, 6);
  assert.equal(r.bench.report(1500, 2000).model, null);
});

check('the Duo model reports the gaps between shells painted in motion and the refreshes repeated', () => {
  const r = recorder();
  const step = 1000 / 60;
  // Six moving shells and a settled one; the refresh after the third shows it again, and the
  // fifth shell is dropped as late.
  const paints = [0, 1, 2, 4, -1, 5, 6].map((slot) => slot < 0 ? -1 : 100 + slot * step);
  paints.forEach((paintMs, i) => {
    const settled = i === paints.length - 1;
    r.at(80 + i).modelFrameReceived(i + 1, 10_000, 1, settled, 10_100, 80 + i, 'inner', 90, 1_000_000 + i * 16_667);
    if (paintMs < 0) r.at(150).modelFrameDiscarded(1, i + 1, 'late');
    else r.at(paintMs + 1).modelFramePainted(1, i + 1, paintMs);
  });
  refreshes(r, Array.from({ length: 12 }, (_, k) => 100 + k * step));
  const model = r.bench.report(0, 400).model!;
  const gaps = model.paintIntervalMsInMotion!;
  assert.equal(gaps.count, 5);
  near(gaps.median, step, 1e-6);
  near(gaps.max, 2 * step, 1e-6);
  assert.equal(model.repeatedRefreshesInMotion, 1);
  near(model.paintsPerSecondInMotion!, 5 / (6 * step / 1000), 1e-6);
  assert.equal(model.movingDiscards.late, 1);
  assert.equal(r.bench.snapshot().modelFrames[0].presentationUs, 1_000_000);
});

check('the buffers are bounded and keep the newest frames', () => {
  const r = recorder();
  for (let i = 0; i < 20_000; i += 1) r.at(i).frameReceived(1_000_000 + i, 1, false);
  const frames = r.bench.snapshot().frames;
  assert.ok(frames.length < 20_000 && frames.length >= 8192, `${frames.length} frames kept`);
  assert.equal(frames[frames.length - 1].captureUs, 1_000_000 + 19_999);
  // Events for a frame pushed out are ignored rather than throwing.
  r.at(30_000).frameDrawn(1_000_000);
  r.bench.reset();
  assert.equal(r.bench.snapshot().frames.length, 0);
});

check('an empty timeline reports zeros and no distributions', () => {
  const report = buildReport(
    { frames: [], refreshes: [], longTasks: [], modelFrames: [], keyframeRequests: [], decoderResets: [] },
    0,
    1000,
  );
  assert.equal(report.rates.presented, 0);
  assert.equal(report.presentationInterval, null);
  assert.equal(report.cadenceError, null);
  assert.equal(report.model, null);
  assert.equal(report.repeated.share, 0);
});

check('a frame drawn in an animation frame belongs to that refresh whichever callback runs first', () => {
  // Two refreshes at 16 and 32. At 16 the recorder's callback runs before the presenter draws f0;
  // at 32 the presenter draws f1 first. Both refreshes show the frame drawn in them.
  const r = recorder();
  r.at(1).frameReceived(1000, 100, true);
  r.at(2).frameDecoded(1000);
  r.at(10).frameReceived(17_000, 100, false);
  r.at(12).frameDecoded(17_000);
  r.at(16.2).recordRefresh(16);
  r.at(16.3).frameDrawn(1000, 16);
  r.at(32.2).frameDrawn(17_000, 32);
  r.at(32.3).recordRefresh(32);
  const refreshesSeen = r.bench.snapshot().refreshes;
  assert.deepEqual(refreshesSeen.map((refresh) => refresh.shown), [1000, 17_000]);
  assert.deepEqual(refreshesSeen.map((refresh) => refresh.callbackMs), [16.2, 32.3]);
  const report = r.bench.report(0, 40);
  assert.equal(report.overwritten, 0);
  assert.equal(report.repeated.count, 0);
  // Without the refresh's timestamp a frame drawn after the recorder's callback waits a refresh.
  const late = recorder();
  late.at(1).frameReceived(1000, 100, true);
  late.at(16.2).recordRefresh(16);
  late.at(16.3).frameDrawn(1000);
  assert.equal(late.bench.snapshot().refreshes[0].shown, null);
});

check('frames passed over at a refresh count as skipped, not dropped, and do not hide a repeat', () => {
  // Frames every 16 ms, decoded 8 ms after capture; refreshes at 10, 26, 42 and 58. f0 is shown
  // at 10, nothing new at 26, f1 is passed over and f2 shown at 42, f3 is shown at 58: one
  // repeat that the stream did not force.
  const r = recorder();
  for (let i = 0; i < 4; i += 1) {
    r.at(i * 16 + 4).frameReceived(i * 16_000 + 1000, 100, i === 0);
  }
  for (let i = 0; i < 4; i += 1) r.at(i * 16 + 8).frameDecoded(i * 16_000 + 1000);
  r.at(10).frameDrawn(1000, 10);
  r.at(10.1).recordRefresh(10);
  r.at(26.1).recordRefresh(26);
  r.at(42).frameSkipped(17_000);
  r.at(42).frameDrawn(33_000, 42);
  r.at(42.1).recordRefresh(42);
  r.at(58).frameDrawn(49_000, 58);
  r.at(58.1).recordRefresh(58);
  const report = r.bench.report(0, 64);
  assert.equal(report.skipped, 1);
  assert.equal(report.dropped.total, 0);
  assert.equal(report.overwritten, 0);
  assert.equal(report.repeated.count, 1);
  // Four frames decoded for four live refreshes: the repeat was not forced.
  assert.equal(report.repeated.forced, 0);
  assert.equal(report.repeated.excess, 1);
});

check('drawing on arrival would repeat the refresh with no decode and overwrite a frame in the one with two', () => {
  // Refreshes every 16 ms from 0 to 144 (slots 0 to 9). Frame i is decoded at 16 i + 8, in the
  // interval that slot i + 1 ends, except frame 3, held up by 18 ms: it lands in slot 5 with
  // frame 4. Slot 4 has no decode (a repeat on arrival), slot 5 has two (one overwritten unseen).
  const t = timeline();
  for (let i = 0; i < 9; i += 1) {
    const decoded = 16 * i + 8 + (i === 3 ? 18 : 0);
    t.frame(1_000_000 + i * 16_000, decoded - 1, decoded, 16 * (i + 1));
  }
  for (let k = 0; k < 10; k += 1) t.refresh(16 * k);
  const { onArrival } = t.run().report(0, 200);
  assert.equal(onArrival.slots, 9);
  assert.equal(onArrival.deliveringSlots, 9);
  assert.equal(onArrival.forced, 0);
  assert.equal(onArrival.repeated, 1);
  assert.equal(onArrival.overwritten, 1);
});

check('on arrival, a steady stream that decodes inside each refresh interval has no repeats or overwrites', () => {
  const t = timeline();
  for (let i = 0; i < 60; i += 1) t.frame(1_000_000 + i * 16_000, 16 * i + 7, 16 * i + 8, 16 * (i + 1));
  for (let k = 0; k < 61; k += 1) t.refresh(16 * k);
  const { onArrival } = t.run().report(0, 1000);
  assert.deepEqual(onArrival, { slots: 60, deliveringSlots: 60, forced: 0, repeated: 0, overwritten: 0, pageRepeated: 0 });
});

check('on arrival, a 30 a second stream repeats half the refreshes and a stream faster than the display overwrites', () => {
  // Frames every 32 ms on refreshes every 16 ms: every other interval is empty.
  const slow = timeline();
  for (let i = 0; i < 20; i += 1) slow.frame(1_000_000 + i * 32_000, 32 * i + 7, 32 * i + 8, 32 * i + 16);
  for (let k = 0; k < 41; k += 1) slow.refresh(16 * k);
  const slowReport = slow.run().report(0, 640);
  assert.equal(slowReport.onArrival.overwritten, 0);
  assert.ok(Math.abs(slowReport.onArrival.repeated - slowReport.onArrival.deliveringSlots / 2) <= 1, `${slowReport.onArrival.repeated} of ${slowReport.onArrival.deliveringSlots}`);
  // Frames every 8 ms: two decodes in every interval, one overwritten each.
  const fast = timeline();
  for (let i = 0; i < 40; i += 1) fast.frame(1_000_000 + i * 8_000, 8 * i + 1, 8 * i + 2, 8 * i + 3);
  for (let k = 0; k < 21; k += 1) fast.refresh(16 * k);
  const fastReport = fast.run().report(0, 320);
  assert.equal(fastReport.onArrival.repeated, 0);
  assert.ok(Math.abs(fastReport.onArrival.overwritten - 20) <= 1, `${fastReport.onArrival.overwritten} overwritten`);
});

check('on arrival, still seconds between frames are not repeats, and a late frame inside a delivery is', () => {
  // Frames every 16 ms for 80 ms, nothing for a second, then frames again for 80 ms: the refreshes
  // in the still second are idle, not repeats, though the page's own live window reaches 250 ms
  // past the last frame. A frame 48 ms late in the first burst leaves two empty slots between.
  const t = timeline();
  const decodedAt = (i: number) => (i < 5 ? 16 * i + 8 + (i === 4 ? 32 : 0) : 1100 + 16 * (i - 5) + 8);
  for (let i = 0; i < 10; i += 1) t.frame(1_000_000 + i * 16_000, decodedAt(i) - 1, decodedAt(i), decodedAt(i) + 1);
  for (let k = 0; k < 80; k += 1) t.refresh(16 * k);
  const bench = t.run();
  const all = bench.report(0, 1280).onArrival;
  // Delivering: the slots with a decode (9, frame 4's lateness shares none) and the two empty ones
  // around the late frame (between 40 and 104 ms); the still second's slots are not.
  assert.equal(all.repeated, 2);
  assert.ok(all.deliveringSlots <= 12, `${all.deliveringSlots} delivering slots`);
  // A window with only idle refreshes counts nothing.
  const idle = bench.report(300, 1000).onArrival;
  assert.equal(idle.deliveringSlots, 0);
  assert.equal(idle.repeated, 0);
  assert.equal(idle.pageRepeated, 0);
});

check('the gaps between received frames come from their capture times', () => {
  const r = recorder();
  // Captured 16, 16, 40 and 16 ms apart, arriving in a different order from their capture.
  [1_000_000, 1_016_000, 1_032_000, 1_072_000, 1_088_000].forEach((us, i) => r.at(10 + i).frameReceived(us, 10, i === 0));
  const gaps = r.bench.report(0, 100).sourceGapMs!;
  near(gaps.median, 16);
  near(gaps.max, 40);
  near(gaps.p95, quantile([16, 16, 40, 16], 0.95));
  assert.equal(r.bench.report(50, 100).sourceGapMs, null);
});

check('the presenter\'s added delay and the capture-to-refresh latency are reported over thirds of the window', () => {
  const r = recorder();
  const origin = performance.timeOrigin;
  r.bench.setClock((hostUs) => hostUs + origin * 1000);
  // One frame a second for six seconds; captured at the second, drawn and shown 20, 20, 30, 30,
  // 40 and 40 ms later, with the delay the presenter held at the time growing 1, 1, 2, 2, 3, 3.
  const lateness = [20, 20, 30, 30, 40, 40];
  lateness.forEach((late, i) => {
    const captureMs = i * 1000;
    r.at(captureMs + 1).frameReceived(captureMs * 1000, 100, i === 0);
    r.at(captureMs + 2).frameDecoded(captureMs * 1000);
    r.at(captureMs + late).frameDrawn(captureMs * 1000, captureMs + late, Math.floor(i / 2) + 1);
    r.at(captureMs + late).recordRefresh(captureMs + late);
  });
  const report = r.bench.report(0, 6000);
  assert.deepEqual(report.addedDelayMs!.thirds, [1, 2, 3]);
  assert.equal(report.addedDelayMs!.bySecond.length, 6);
  near(report.addedDelayMs!.median, 2);
  near(report.addedDelayMs!.max, 3);
  const [first, , last] = report.latencyMs.toPresentThirds;
  near(first!, 20, 1e-3);
  near(last!, 40, 1e-3);
});

check('without a delay from the caller the added delay is not reported', () => {
  const r = recorder();
  r.at(1).frameReceived(1000, 10, true);
  r.at(2).frameDecoded(1000);
  r.at(3).frameDrawn(1000);
  assert.equal(r.bench.report(0, 100).addedDelayMs, null);
});

const UDID = '00000000-0000-0000-0000-00000000A001';

check('--simulator takes a UDID, implies no build and no 30 a second run, and selects the simulator scenarios', () => {
  const options = parseOptions(['--simulator', UDID.toLowerCase(), '--seconds', '5']);
  assert.equal(options.simulator, UDID);
  assert.equal(options.build, false);
  assert.equal(options.check30, false);
  assert.deepEqual(options.scenarios, [...SIMULATOR_SCENARIOS]);
  assert.deepEqual(parseOptions(['--simulator', UDID, '--scenarios', 'sim-pause,sim-detail']).scenarios, ['sim-pause', 'sim-detail']);
  // Without it the demo host's scenarios run, and nothing about a simulator is set.
  const demo = parseOptions([]);
  assert.equal(demo.simulator, undefined);
  assert.equal(demo.build, true);
  assert.equal(demo.check30, true);
  assert.deepEqual(demo.scenarios, ['idle', 'drag', 'ui-churn', 'duo-fold', 'stall', 'jitter', 'jitter-stamped', 'bursts']);
  assert.equal(demo.burstMs, 50);
  assert.equal(parseOptions(['--burst-ms', '120']).burstMs, 120);
  assert.throws(() => parseOptions(['--burst-ms', '0']), (error) => error instanceof UsageError);
  assert.throws(() => parseOptions(['--burst-ms', '300']), (error) => error instanceof UsageError);
  assert.equal(demo.burstFrames, 3);
  assert.deepEqual(parseOptions(['--scenarios', 'source-bursts', '--burst-frames', '2']).scenarios, ['source-bursts']);
  assert.throws(() => parseOptions(['--burst-frames', '5']), (error) => error instanceof UsageError);
  assert.equal(parseOptions(['--build-only']).buildOnly, true);
});

check('the runner refuses scenarios for the wrong host, empty or repeated selections, and a bad UDID', () => {
  assert.throws(() => parseOptions(['--simulator', UDID, '--scenarios', 'idle,sim-pause']), (error) => error instanceof UsageError && /idle/.test(error.message));
  assert.throws(() => parseOptions(['--scenarios', 'sim-animation']), (error) => error instanceof UsageError && /--simulator/.test(error.message));
  assert.throws(() => parseOptions(['--simulator', 'iPhone 17 Pro']), (error) => error instanceof UsageError);
  assert.throws(() => parseOptions(['--simulator']), (error) => error instanceof UsageError);
  assert.throws(() => parseOptions(['--scenarios', 'sim-teleport']), (error) => error instanceof UsageError);
  assert.throws(() => parseOptions(['--scenarios', ' , ']), /needs at least one scenario/);
  assert.throws(() => parseOptions(['--scenarios', 'idle,idle']), /at most once/);
});

check('the host starts with --only for a simulator, never with --demo, and as before for the demo devices', () => {
  const simulator = hostArguments({ simulator: UDID }, 8123, 'code.txt', 'state');
  assert.deepEqual(simulator.slice(0, 2), ['--only', UDID]);
  assert.ok(!simulator.includes('--demo'));
  for (const flag of ['--no-bonjour', '--pair', '--verbose']) assert.ok(simulator.includes(flag), flag);
  assert.equal(simulator[simulator.indexOf('--browser') + 1], '8123');
  assert.equal(simulator[simulator.indexOf('--state-dir') + 1], 'state');
  const demo = hostArguments({ animate: 60, jitter: 8 }, 8123, 'code.txt', 'state');
  assert.deepEqual(demo.slice(0, 5), ['--demo', '--animate', '60', '--jitter', '8']);
  assert.ok(!demo.includes('--only'));
  assert.ok(!hostArguments({ animate: 60 }, 1, 'c', 's').includes('--jitter'));
  assert.ok(!hostArguments({ animate: 0 }, 1, 'c', 's').includes('--animate'));
  // A stamped source with bursts, and another build of the page.
  const stamped = hostArguments({ animate: 60, bursts: 3, stamp: true }, 1, 'c', 's', '/tmp/page');
  assert.deepEqual(stamped.slice(0, 6), ['--demo', '--animate', '60', '--bursts', '3', '--stamp']);
  assert.deepEqual(stamped.slice(-2), ['--web-root', '/tmp/page']);
  assert.ok(hostArguments({ animate: 60, grain: true }, 1, 'c', 's').includes('--grain'));
  assert.ok(!stamped.includes('--grain'));
  assert.ok(!hostArguments({ animate: 60 }, 1, 'c', 's').some((flag) => flag === '--stamp' || flag === '--web-root'));
});

check('the switching scenarios are asked for by name, and sim-switching needs a second simulator', () => {
  // Neither runs by default: they take minutes.
  assert.ok(!parseOptions([]).scenarios.includes('switching'));
  assert.ok(!parseOptions(['--simulator', UDID]).scenarios.includes('sim-switching'));
  const demo = parseOptions(['--scenarios', 'switching', '--switches', '4']);
  assert.deepEqual(demo.scenarios, ['switching']);
  assert.equal(demo.switches, 4);
  assert.equal(parseOptions([]).switches, 12);
  assert.throws(() => parseOptions(['--switches', '0']), /--switches/);
  assert.throws(() => parseOptions(['--switches', '2.5']), /--switches/);
  assert.throws(() => parseOptions(['--simulator', UDID, '--scenarios', 'sim-switching']), /--other-simulator/);
  const OTHER = '00000000-0000-0000-0000-00000000A002';
  const simulator = parseOptions(['--simulator', UDID, '--other-simulator', OTHER.toLowerCase(), '--scenarios', 'sim-switching']);
  assert.equal(simulator.otherSimulator, OTHER);
  // The host then serves both simulators, and nothing else.
  const args = hostArguments({ simulator: UDID, others: [OTHER] }, 8123, 'code.txt', 'state');
  assert.deepEqual(args.slice(0, 4), ['--only', UDID, '--only', OTHER]);
  assert.ok(!args.includes('--demo'));
});

check('the host\'s live counts are read by name, and a word without a number is left out', () => {
  assert.deepEqual(
    parseLiveCounts('live sessions 1 pipelines 2 running 2 encoders 2 animators 1 animating 1 renderers 1 renders 0 loops 0'),
    { sessions: 1, pipelines: 2, running: 2, encoders: 2, animators: 1, animating: 1, renderers: 1, renders: 0, loops: 0 },
  );
  assert.deepEqual(parseLiveCounts('live sessions x pipelines 3'), { pipelines: 3 });
  assert.deepEqual(parseLiveCounts('live'), {});
});

check('the switching summary compares the fresh session (the second sample) with the last', () => {
  const sample = (round: number, page: Record<string, unknown>, host: Record<string, number>, heapMB: number): SwitchingSample => ({
    round, atMs: round * 1000, page, heapMB, domNodes: 1000 + round, listeners: 400 + round, host,
    hostStreams: [1], hostSizes: ['402×874'], hostCpuPercent: 20, hostMemoryMB: 300,
  });
  const lines = describeSwitching([
    sample(0, { decodersOpen: 9 }, { pipelines: 9 }, 1),
    sample(0, { decodersOpen: 1, decodersMade: 1, pill: '60 fps · 20 ms' }, { pipelines: 1 }, 9),
    sample(5, { decodersOpen: 3, decodersMade: 12, pill: '19 fps · 199 ms' }, { pipelines: 4, animators: 2 }, 14),
  ]);
  assert.equal(lines.length, 3);
  assert.match(lines[0], /decodersOpen 1 → 3/);
  assert.match(lines[0], /heap 9\.0 → 14\.0 MB/);
  assert.match(lines[0], /decoders made 12/);
  // A count the fresh sample lacks shows as a dash rather than vanishing.
  assert.match(lines[1], /pipelines 1 → 4/);
  assert.match(lines[1], /animators – → 2/);
  assert.equal(lines[2], 'stream status: 60 fps · 20 ms → 19 fps · 199 ms');
  assert.deepEqual(describeSwitching([]), []);
});

check('only a booted TetherTest- simulator, with the simulator slot held, may be driven', () => {
  const listing = {
    devices: {
      'com.apple.CoreSimulator.SimRuntime.iOS-27-0': [
        { udid: UDID, name: 'TetherTest-Phone', state: 'Booted', deviceTypeIdentifier: 'com.apple.CoreSimulator.SimDeviceType.iPhone-18-Pro' },
        { udid: '00000000-0000-0000-0000-00000000A002', name: 'Someone\'s iPhone', state: 'Booted', deviceTypeIdentifier: 'com.apple.CoreSimulator.SimDeviceType.iPhone-18-Pro' },
      ],
      'com.apple.CoreSimulator.SimRuntime.iOS-27-1': [
        { udid: '00000000-0000-0000-0000-00000000A003', name: 'TetherTest-Fold', state: 'Shutdown', deviceTypeIdentifier: 'com.apple.CoreSimulator.SimDeviceType.iPhone-Duo' },
      ],
    },
  };
  const phone = findSimulator(listing, UDID.toLowerCase())!;
  assert.equal(phone.name, 'TetherTest-Phone');
  assert.equal(phone.runtime, 'iOS-27-0');
  assert.equal(phone.deviceType, 'iPhone-18-Pro');
  assert.equal(phone.isDuo, false);
  assert.equal(findSimulator(listing, '00000000-0000-0000-0000-00000000A003')!.isDuo, true);
  assert.equal(findSimulator(listing, '00000000-0000-0000-0000-00000000FFFF'), null);
  const held = { TETHER_SIM_UDIDS: UDID };
  assert.equal(simulatorRefusal(phone, UDID, held), null);
  assert.equal(simulatorRefusal(phone, UDID, { TETHER_SIM_UDIDS: `00000000-0000-0000-0000-00000000A009,${UDID.toLowerCase()}` }), null);
  assert.match(simulatorRefusal(phone, UDID, {})!, /simulator slot/);
  assert.match(simulatorRefusal(phone, UDID, { TETHER_SIM_UDIDS: '00000000-0000-0000-0000-00000000A009' })!, /simulator slot/);
  const others = findSimulator(listing, '00000000-0000-0000-0000-00000000A002')!;
  assert.match(simulatorRefusal(others, others.udid, { TETHER_SIM_UDIDS: others.udid })!, /not a test device/);
  const fold = findSimulator(listing, '00000000-0000-0000-0000-00000000A003')!;
  assert.match(simulatorRefusal(fold, fold.udid, { TETHER_SIM_UDIDS: fold.udid })!, /Shutdown/);
  assert.match(simulatorRefusal(null, UDID, held)!, /no simulator/);
});

check('the host\'s statistics line gives the display gaps, encode time, picture size and target bitrate, and shorter lines still parse', () => {
  const line = 'stream 3: source 59/s encoded 58/s (paced 2, replaced 1, congested 0) encoder dropped 0 failed 1 sent 58/s 4.20 Mb/s '
    + '(largest 41 KB, 1 key) arrival→encoded 4.0/9.5 ms gaps 14.2/16.7/48.0 ms queued ≤12 KB; 1206×2622 at 12.0 Mb/s; client received 58 dropped 0 backlog 0 KB latency 20 ms';
  const second = parseStatisticsLine(line, 5000)!;
  assert.equal(second.source, 59);
  assert.equal(second.sent, 58);
  assert.deepEqual(second.gapMs, { min: 14.2, median: 16.7, max: 48 });
  assert.deepEqual(second.encodeMs, { median: 4, worst: 9.5 });
  assert.equal(second.targetMbps, 12);
  assert.equal(second.size, '1206×2622');
  const empty = parseStatisticsLine(line.replace('14.2/16.7/48.0', '-/-/-'), 6000)!;
  assert.equal(empty.gapMs, null);
  const short = parseStatisticsLine('stream 1: source 60/s encoded 60/s (paced 0, replaced 0, congested 0) encoder dropped 0 sent 60/s 1.20 Mb/s (largest 41 KB, 1 key)', 1)!;
  assert.equal(short.gapMs, undefined);
  assert.equal(parseStatisticsLine('server: running', 1), null);
});

check('the host\'s window takes the median of the gap medians, the longest gap and the bitrate target at both ends', () => {
  const make = (arrivedMs: number, median: number, max: number, target: number) => parseStatisticsLine(
    `stream 2: source 60/s encoded 60/s (paced 0, replaced 0, congested 0) encoder dropped 0 sent 60/s 1.00 Mb/s (largest 1 KB, 0 key) arrival→encoded 3.0/${max} ms gaps 10.0/${median}/${max} ms queued ≤0 KB; 1×1 at ${target} Mb/s`,
    arrivedMs,
  )!;
  const lines = [make(1000, 16, 20, 12), make(2000, 17, 30, 12), make(3000, 18, 25, 9), make(4000, 40, 90, 6)];
  const window = summariseHost(lines, 1000, 4000)!;
  // The second that ended at 1000 began before the window's start: three seconds count.
  assert.equal(window.seconds, 3);
  near(window.gapMedianMs!, 18);
  near(window.gapMaxMs!, 90);
  near(window.encodeWorstMs!, 90);
  assert.equal(window.targetMbpsFirst, 12);
  assert.equal(window.targetMbpsLast, 6);
  assert.equal(window.targetMbpsMin, 6);
  assert.deepEqual(window.targetMbps, [12, 9, 6]);
  assert.equal(window.targetTurns, 0);
});

check('a bitrate target that saws up and down turns often; one that settles does not', () => {
  assert.equal(turns([8, 10, 7.5, 9.4, 7, 8.8, 6.6]), 5);
  assert.equal(turns([12, 9, 6.75, 6.75, 7, 7, 7]), 1);
  assert.equal(turns([5]), 0);
  assert.equal(turns([]), 0);
});

check('the poor-link scenarios run only when named', () => {
  assert.ok(!parseOptions([]).scenarios.some((name) => (LINK_SCENARIOS as readonly string[]).includes(name)));
  assert.deepEqual(parseOptions(['--scenarios', 'thin-link,dropped-link']).scenarios, ['thin-link', 'dropped-link']);
});

check('the content page\'s own animation frames are summarised for the scenario\'s mode and window', () => {
  const ticks = [
    { arrivedMs: 1000, mode: 'animation', fps: 60, worstGapMs: 17 },
    { arrivedMs: 2000, mode: 'animation', fps: 58, worstGapMs: 40 },
    { arrivedMs: 3000, mode: 'scroll', fps: 30, worstGapMs: 90 },
    { arrivedMs: 9000, mode: 'animation', fps: 10, worstGapMs: 200 },
  ];
  const summary = summariseContent(ticks, 'animation', 500, 3000)!;
  assert.equal(summary.seconds, 2);
  near(summary.fps, 59);
  assert.equal(summary.minFps, 58);
  assert.equal(summary.worstGapMs, 40);
  assert.equal(summariseContent(ticks, 'pause', 0, 10_000), null);
});

check('a fold is timed from the request: switch, first picture, black screen and the first sharp picture at the settled size', () => {
  const t = timeline();
  t.add(1000, (b) => b.screenPainted(false));
  t.add(1000, (b) => b.foldRequested());
  t.add(1040, (b) => b.displaySwitched());
  // The new screen stays black from 1100 until its first picture is drawn at 1500.
  t.add(1100, (b) => b.screenPainted(true));
  t.add(1500, (b) => b.screenPainted(false));
  // Dim and featureless at first, at a smaller size, then sharp at the settled size from 1700.
  const pictures: Array<[number, number, number, number]> = [
    [1490, 0.1, 20, 1000], [1590, 1.0, 50, 1000], [1690, 1.0, 50, 1400], [1790, 1.1, 55, 1400],
  ];
  for (let ms = 1890; ms < 3000; ms += 100) pictures.push([ms, 1.0, 50, 1400]);
  for (const [arrived, sharpness, luma, width] of pictures) {
    const captureUs = arrived * 1000;
    t.frame(captureUs, arrived, arrived + 5, arrived + 10);
    t.add(arrived + 6, (b) => b.frameSharpness(captureUs, { sharpness, luma }, width, 2000));
  }
  t.add(3000, (b) => b.foldRequested());
  const [fold] = buildReport(t.run().snapshot(), 900, 3000).folds;
  assert.equal(fold.requestMs, 1000);
  assert.equal(fold.switchMs, 40);
  assert.equal(fold.firstPictureMs, 500);
  assert.equal(fold.blackMs, 400);
  // 1590's detail is high enough but at the smaller size: the first sharp one is 1690's.
  assert.equal(fold.sharpMs, 700);
  near(fold.firstSharpness!, (0.1 / 20) / (1.0 / 50));
});

check('the shaped link holds once in every stretch, at a repeatable place inside it', () => {
  const windows = holdWindows(50, 500, 5000, seeded(7));
  assert.equal(windows.length, 10);
  windows.forEach(([from, to], index) => {
    assert.equal(to - from, 50);
    assert.ok(from >= index * 500 && to <= (index + 1) * 500, `window ${index} inside its stretch`);
  });
  assert.deepEqual(holdWindows(50, 500, 5000, seeded(7)), windows);
  assert.notDeepEqual(holdWindows(50, 500, 5000, seeded(8)), windows);
  assert.deepEqual(holdWindows(0, 500, 5000, seeded(7)), []);
});

/** Runs `body` with the port of a server that sends back what it gets, then ends the server. */
async function withEcho(
  body: (port: number) => Promise<void>, answer: (socket: Socket, chunk: Buffer) => void = (socket, chunk) => socket.write(chunk),
): Promise<void> {
  const open = new Set<Socket>();
  const server = listen((socket) => {
    open.add(socket);
    socket.on('error', () => {});
    socket.on('close', () => open.delete(socket));
    socket.on('data', (chunk) => answer(socket, chunk));
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  try {
    await body((server.address() as { port: number }).port);
  } finally {
    for (const socket of open) socket.destroy();
    await new Promise<void>((done) => server.close(() => done()));
  }
}

/** Runs `body` with a shaped link and a way to connect to it, then ends both, whatever happened. */
async function withLink(
  port: number, shape: LinkShape, body: (link: Link, open: () => Promise<Socket>) => Promise<void>,
): Promise<void> {
  const link = await startLink(port, shape);
  const sockets: Socket[] = [];
  try {
    await body(link, async () => {
      const socket = connect({ port: link.port, host: '127.0.0.1' });
      sockets.push(socket);
      socket.on('error', () => {});
      await new Promise<void>((done) => socket.once('connect', done));
      return socket;
    });
  } finally {
    for (const socket of sockets) socket.destroy();
    await link.close();
  }
}

check('the shaped link starts on its first connection and keeps that clock after a drop', async () => {
  let now = 0;
  const clock = mock.method(performance, 'now', () => now);
  try {
    await withEcho((port) => withLink(port, { stallMs: 150, stallEveryMs: 151, seed: 1 }, async (link, open) => {
      // Count 100 ms for setup and waiting for a client. None belongs to the link.
      now = 100;
      const ping = async (socket: Socket) => {
        const echoed = new Promise<string>((done) => socket.once('data', (chunk) => done(chunk.toString())));
        socket.write('ping');
        assert.equal(await echoed, 'ping');
      };
      const first = await open();
      await ping(first);
      // At t=0 the first window has not started yet.
      assert.equal(link.holds, 0);
      assert.equal(link.heldMs, 0);
      const closed = new Promise<void>((done) => first.once('close', () => done()));
      link.drop();
      await closed;
      await ping(await open());
      // At t=200 the replacement connection is inside the second window.
      const windows = holdWindows(150, 151, 302, seeded(1));
      assert.equal(link.holds, 1);
      near(link.heldMs, windows[1][1] - 200);
    }), (socket, chunk) => {
      // Read this echo at its arrival time, then drain past the end of any stall.
      const arrival = now;
      clock.mock.mockImplementationOnce(() => arrival);
      now += 200;
      socket.write(chunk);
    });
  } finally {
    clock.mock.restore();
  }
});

check('the shaped link passes bytes both ways, late by its delay and held back during a stall', () => withEcho(async (port) => {
  const roundTrip = async (shape: LinkShape) => {
    let ms = 0;
    let holds = 0;
    await withLink(port, shape, async (link, open) => {
      const socket = await open();
      const started = performance.now();
      const echoed = new Promise<number>((done) => socket.once('data', () => done(performance.now() - started)));
      socket.write('ping');
      ms = await echoed;
      holds = link.holds;
    });
    return { ms, holds };
  };
  // A busy Mac can hold up any one reply; a delay of the link's own would hold up all of them.
  let plain = Infinity;
  for (let attempt = 0; attempt < 10 && plain >= 40; attempt += 1) plain = Math.min(plain, (await roundTrip({})).ms);
  assert.ok(plain < 40, `straight through: ${plain} ms`);
  const delayed = await roundTrip({ delayMs: 60 });
  assert.ok(delayed.ms >= 55, `delayed: ${delayed.ms} ms`);
  // This stall starts 0.63 ms in. Even an immediate reply reaches it with 1 ms of delay.
  const stalled = await roundTrip({ stallMs: 150, stallEveryMs: 151, seed: 1, delayMs: 1 });
  assert.ok(stalled.ms >= 100, `stalled: ${stalled.ms} ms`);
  assert.equal(stalled.holds, 1);
}));

check('the shaped link keeps the order of what it holds back and what follows', () => withEcho((port) => withLink(
  port, { holdMs: 7, everyMs: 10, delayMs: 1, megabitsPerSecond: 50, seed: 3 }, async (link, open) => {
    const socket = await open();
    const sent = Array.from({ length: 150 }, (_, index) => `${index};`).join('');
    let received = '';
    const finished = new Promise<void>((done) => socket.on('data', (chunk) => {
      received += chunk.toString();
      if (received.length >= sent.length) done();
    }));
    for (let index = 0; index < 150; index += 1) {
      socket.write(`${index};`);
      await new Promise((done) => setTimeout(done, 1));
    }
    await finished;
    assert.equal(received, sent);
    assert.ok(link.holds > 0);
  },
)));

check('the shaped link cuts its connections when told to, and takes new ones after', () => withEcho((port) => withLink(
  port, {}, async (link, open) => {
    const ping = async (socket: Socket) => {
      const echoed = new Promise<string>((done) => socket.once('data', (chunk) => done(chunk.toString())));
      socket.write('ping');
      return await echoed;
    };
    const first = await open();
    // An answer shows that the link has accepted the connection; "connect" alone does not.
    assert.equal(await ping(first), 'ping');
    const cut = new Promise<void>((done) => first.once('close', () => done()));
    link.drop();
    await cut;
    assert.equal(link.drops, 1);
    assert.equal(await ping(await open()), 'ping');
  },
)));

check('the shaped link delivers all it holds after the host has closed the connection', () => withEcho((port) => withLink(
  port, { megabitsPerSecond: 40, delayMs: 20 }, async (_link, open) => {
    const socket = await open();
    let received = 0;
    socket.on('data', (chunk) => { received += chunk.length; });
    const closed = new Promise<void>((done) => socket.once('close', () => done()));
    socket.write('page');
    await closed;
    assert.equal(received, 300_000);
  },
), (socket) => socket.end(Buffer.alloc(300_000, 1))));

check('a full shaped link leaves the rest with the host, instead of taking all it is given', async () => {
  let host: Socket | undefined;
  await withEcho((port) => withLink(port, { megabitsPerSecond: 1 }, async (_link, open) => {
    const socket = await open();
    const first = new Promise<void>((done) => socket.once('data', () => done()));
    socket.write('page');
    await first;
    await new Promise((done) => setTimeout(done, 100));
    assert.ok((host?.writableLength ?? 0) > 10_000_000, `${host?.writableLength} bytes wait in the host`);
  }), (socket) => {
    host = socket;
    socket.write(Buffer.alloc(16_000_000, 1));
  });
});

check('closing the shaped link ends connections that wait, hold bytes or were only just made', () => withEcho(async (port) => {
  await withLink(port, { delayMs: 60_000 }, async (link, open) => {
    const holding = await open();
    const connecting = open();
    holding.write('held for a minute');
    // Long enough for the bytes to come back to the link and wait there.
    await new Promise((done) => setTimeout(done, 30));
    const ended = new Promise<void>((done) => holding.once('close', () => done()));
    await link.close();
    await ended;
    await connecting;
  });
  // Closed at once, while its first connection may still be waiting to be accepted.
  for (let round = 0; round < 20; round += 1) {
    await withLink(port, {}, async (link, open) => {
      await open();
      await link.close();
    });
  }
}));

check('outside a browser with ?bench the recorder is off: no object, no global', () => {
  assert.equal(benchModule.bench, null);
  assert.equal(globalThis.tetherBench, undefined);
});

let failures = 0;
for (const { name, body } of checks) {
  try {
    await body();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.log(`FAIL ${name}\n     ${error.stack?.split('\n').join('\n     ')}`);
  }
}
console.log(`${checks.length - failures} of ${checks.length} checks passed`);
process.exit(failures ? 1 : 0);
