// Checks the replay of a recorded timeline through the presenter (Web/scripts/replay.ts) on
// made-up timelines: what the replay does with frames and refreshes, that it reproduces a
// timeline the presenter itself produced, and how it compares with a page that drew on arrival.
// Run from the repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-replay.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import { buildReport } from '../../Web/src/lib/bench.ts';
import type { BenchSnapshot } from '../../Web/src/lib/bench.ts';
import { callbackLag, compare, figures, parseSettings, replay, table } from '../../Web/scripts/replay.ts';
import type { Trace } from '../../Web/scripts/replay.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

const REFRESH_MS = 1000 / 60;

type Frame = BenchSnapshot['frames'][number];

function snapshot(frames: Frame[], refreshes: BenchSnapshot['refreshes']): BenchSnapshot {
  return { frames, refreshes, longTasks: [], modelFrames: [], keyframeRequests: [], decoderResets: [], displaySwitches: [] };
}

/**
 * A page that drew every frame the moment the decoder returned it: frames captured every 1/60 s,
 * decoded `decodeMs` after capture plus `late(i)`, refreshes on a 60 Hz display at `phaseMs`.
 */
function arrivalTrace(seconds: number, { decodeMs = 5, late = (_i: number) => 0, phaseMs = 8 } = {}): Trace {
  const count = Math.floor(seconds * 60);
  const frames: Frame[] = [];
  for (let i = 0; i < count; i += 1) {
    const captureMs = 1000 + i * REFRESH_MS;
    const decodedMs = captureMs + decodeMs + late(i);
    frames.push({
      captureUs: Math.round(captureMs * 1000) + 5_000_000, bytes: 2000, keyframe: i === 0, arrivedMs: decodedMs - 1,
      captureMs, decodedMs, drawnMs: decodedMs,
    });
  }
  const refreshes: BenchSnapshot['refreshes'] = [];
  for (let t = 1000 + phaseMs; t < 1000 + seconds * 1000 + 200; t += REFRESH_MS) {
    const drawn = frames.filter((f) => (f.drawnMs as number) <= t).at(-1);
    refreshes.push({ t, shown: drawn?.captureUs ?? null });
  }
  return { name: 'made-up', fromMs: 1000 + 2000, toMs: 1000 + seconds * 1000, timeline: snapshot(frames, refreshes) };
}

check('every decoded frame is given to the presenter and a steady stream is shown almost whole', () => {
  const trace = arrivalTrace(6);
  const result = replay(trace);
  assert.equal(result.given, trace.timeline.frames.length);
  assert.equal(result.given, result.shown + result.skipped + result.timeline.frames.filter((f) => f.drawnMs === undefined && f.skippedMs === undefined).length);
  assert.ok(result.report.rates.presented > 58, `${result.report.rates.presented} presented a second`);
  assert.equal(result.report.repeated.excess, 0);
  assert.ok(result.report.latencyMs.toPresent !== null && result.report.latencyMs.toPresent.median < 40);
});

check('frames the page never decoded are not given to the presenter', () => {
  const trace = arrivalTrace(3);
  for (const frame of trace.timeline.frames.slice(10, 20)) {
    delete frame.decodedMs;
    delete frame.drawnMs;
    frame.droppedMs = frame.arrivedMs + 1;
    frame.dropCause = 'queue';
  }
  const result = replay(trace);
  assert.equal(result.given, trace.timeline.frames.length - 10);
  assert.equal(result.report.dropped.queue, 0, 'the window starts after the dropped frames');
  assert.equal(result.timeline.frames[12].droppedMs, trace.timeline.frames[12].droppedMs, 'a drop stays as recorded');
});

check('a trace the replay produced is reproduced exactly by replaying it again', () => {
  const trace = arrivalTrace(8, { late: (i) => (i % 3 === 0 ? 9 : 0) });
  const first = replay(trace);
  const again = replay({ ...trace, timeline: first.timeline });
  assert.deepEqual(figures(again.report), figures(first.report));
  assert.equal(again.lagMs, first.lagMs);
});

check('against a page that drew on arrival, the presenter shows an unevenly decoded stream with fewer repeats and no overwrites', () => {
  // Decoding finishes 5 ms after capture on most frames and 13 ms after on every second one, on
  // refreshes 8 ms after the capture grid: drawn on arrival, the late frames miss their refresh.
  const trace = arrivalTrace(10, { decodeMs: 5, late: (i) => (i % 2 === 0 ? 8 : 0), phaseMs: 12 });
  const { recorded, replayed } = compare(trace);
  assert.ok((recorded['repeated beyond forced'] as number) > 20, `${recorded['repeated beyond forced']} repeats as recorded`);
  assert.ok((replayed['repeated beyond forced'] as number) < (recorded['repeated beyond forced'] as number) / 4, `${replayed['repeated beyond forced']} repeats replayed`);
  // The page that drew on arrival showed half the frames (the others were overwritten unseen); the
  // presenter shows all of them, at the price of a longer capture-to-refresh latency.
  assert.ok((replayed['presented a second'] as number) > 1.5 * (recorded['presented a second'] as number));
  assert.ok((replayed['capture to refresh, median (ms)'] as number) > (recorded['capture to refresh, median (ms)'] as number));
});

check('the callback lag is the median time from the refresh that first showed a frame to the frame\'s draw', () => {
  const frames: Frame[] = [1, 2, 3].map((i) => ({ captureUs: i * 1000, bytes: 1, keyframe: false, arrivedMs: 0, decodedMs: 1, drawnMs: i * 16 + [1, 3, 2][i - 1] }));
  const refreshes = [1, 2, 3].map((i) => ({ t: i * 16, shown: i * 1000 }));
  assert.equal(callbackLag(snapshot(frames, refreshes)), 2);
  assert.equal(callbackLag(snapshot([], [])), 0);
});

check('replay uses each callback time even when paints preceded their refreshes', () => {
  const frames: Frame[] = [1001, 1025, 1033].map((decodedMs, i) => ({
    captureUs: 1_000_000 + i * 16_000, bytes: 1, keyframe: false, arrivedMs: decodedMs, decodedMs, drawnMs: decodedMs,
  }));
  const timeline = snapshot(frames, [1008, 1024, 1040].map((t, i) => ({
    t, callbackMs: t + [0.2, 2, 0.5][i], shown: frames[i].captureUs,
  })));
  const trace = { name: 'variable lag', fromMs: 1000, toMs: 1050, timeline };
  const result = replay(trace);
  assert.equal(result.lagMs, 0.5);
  assert.deepEqual(result.log.map((entry) => entry.nowMs), [1008.2, 1026, 1040.5]);
  assert.deepEqual(result.timeline.refreshes, timeline.refreshes);
  assert.deepEqual(replay({ ...trace, timeline: result.timeline }).log, result.log);
});

check('refreshes while no frame is waiting and none came lately keep showing the last frame, and the presenter is not run', () => {
  // Five frames, then nothing for two seconds: the loop stops 250 ms after the last frame.
  const trace = arrivalTrace(1);
  trace.timeline.frames = trace.timeline.frames.slice(0, 5);
  trace.timeline.refreshes = [];
  for (let t = 1000; t < 3500; t += REFRESH_MS) trace.timeline.refreshes.push({ t, shown: null });
  const result = replay({ ...trace, fromMs: 1000, toMs: 3500 });
  assert.equal(result.shown + result.skipped, 5);
  const last = result.timeline.frames.filter((f) => f.drawnMs !== undefined).at(-1)!.captureUs;
  assert.equal(result.timeline.refreshes.at(-1)!.shown, last);
  assert.equal(result.timeline.refreshes.length, trace.timeline.refreshes.length);
});

check('a display switch discards queued pictures and keeps the last one until new video arrives', () => {
  const frames: Frame[] = [1001, 1016, 1028].map((decodedMs, index) => ({
    captureUs: 1_000_000 + index * 16_000, bytes: 1, keyframe: false, arrivedMs: decodedMs, decodedMs,
  }));
  const timeline = snapshot(frames, [1008, 1024, 1040].map((t) => ({ t, shown: null })));
  timeline.displaySwitches = [1018];
  const result = replay({ name: 'switch', fromMs: 1000, toMs: 1050, timeline });
  assert.equal(result.timeline.frames[1].skippedMs, 1018);
  assert.deepEqual(result.timeline.refreshes.map((refresh) => refresh.shown), [1_000_000, 1_000_000, 1_032_000]);
});

check('presenter options come from --set name=value and unknown names or values are refused', () => {
  assert.deepEqual(parseSettings(['marginRefreshes=0.25', 'maxQueue=2']), { marginRefreshes: 0.25, maxQueue: 2 });
  assert.deepEqual(parseSettings([]), {});
  assert.throws(() => parseSettings(['margin=1']), /--set takes name=number/);
  assert.throws(() => parseSettings(['maxQueue=lots']), /--set takes name=number/);
  assert.throws(() => parseSettings(['maxQueue']), /--set takes name=number/);
  assert.throws(() => parseSettings(['maxQueue=2=3']), /--set takes name=number/);
  assert.throws(() => parseSettings(['maxQueue= ']), /--set takes name=number/);
});

check('a different presenter option changes the replay: no added delay is allowed with a bound of zero refreshes', () => {
  const trace = arrivalTrace(8, { late: (i) => (i % 4 === 0 ? 10 : 0) });
  const normal = replay(trace).report.addedDelayMs!.median;
  const bounded = replay(trace, { maxAddedDelayRefreshes: 0 }).report.addedDelayMs!.median;
  assert.ok(normal > 0.5, `${normal} ms of delay by default`);
  assert.ok(bounded < normal, `${bounded} ms with a bound of zero`);
});

check('the table lists each figure with the page\'s and the replay\'s values', () => {
  const text = table(compare(arrivalTrace(6)));
  assert.match(text, /^made-up\n/);
  assert.match(text, /presented a second +\d/);
  assert.match(text, /capture to refresh, median \(ms\)/);
  // The same figures come out of a report of the trace itself.
  const trace = arrivalTrace(6);
  assert.deepEqual(compare(trace).recorded, figures(buildReport(trace.timeline, trace.fromMs, trace.toMs)));
});

let failures = 0;
for (const { name, body } of checks) {
  try {
    await body();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.log(`FAIL ${name}\n     ${(error as Error).stack?.split('\n').join('\n     ')}`);
  }
}
console.log(`${checks.length - failures} of ${checks.length} checks passed`);
process.exit(failures ? 1 : 0);
