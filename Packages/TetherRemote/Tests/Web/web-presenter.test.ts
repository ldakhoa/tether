// Checks the page's presentation policy (Web/src/lib/presenter.ts) under Node: streams and
// displays are simulated on a made-up clock, and each check says what the screen must show. Run
// from the repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-presenter.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import { Presenter } from '../../Web/src/lib/presenter.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

/** A repeatable generator, so a failure can be reproduced. */
function random(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
  };
}

interface Simulation {
  /** Stream frames a second. */
  fps: number;
  /** Display refreshes a second. */
  hz?: number;
  /** Where the first refresh falls, in ms. */
  phaseMs?: number;
  /** Capture to decoded, in ms, plus up to `noiseMs` more. */
  latencyMs?: number;
  noiseMs?: number;
  /** Each frame handed over (and stamped) up to this much late, as a real device does. */
  jitterMs?: number;
  seconds?: number;
  /** Periods in which the main thread is blocked: no refresh runs, decoder output waits. */
  stalls?: Array<{ from: number; to: number }>;
  /** Frames whose delivery is this much later than the others (by index). */
  late?: Record<number, number>;
  /** Frames stamped and delivered this much later (or, negative, earlier) than their cadence. */
  offCadence?: Record<number, number>;
  /** The page is hidden in this period: no refreshes at all. */
  hidden?: { from: number; to: number };
  /** The page's clock minus the host's, in ms: the presenter must not depend on it. */
  clockOffsetMs?: number;
  seed?: number;
}

interface Refresh {
  t: number;
  /** The frame on screen after this refresh (its index), or -1. */
  shown: number;
  isNew: boolean;
  skipped: number;
  queue: number;
  addedDelay: number;
}

interface Outcome {
  refreshes: Refresh[];
  /** For each frame: the refresh time it was first shown, or undefined. */
  presentedAt: Array<number | undefined>;
  captureMs: number[];
  readyMs: number[];
  skipped: Set<number>;
  maxQueue: number;
  presenter: Presenter<number>;
}

function simulate({
  fps, hz = 60, phaseMs = 0, latencyMs = 8, noiseMs = 0.5, jitterMs = 0, seconds = 10, stalls = [],
  hidden, clockOffsetMs = 123_456.789, seed = 1, late = {}, offCadence = {},
}: Simulation): Outcome {
  const next = random(seed);
  const presenter = new Presenter<number>();
  const interval = 1000 / fps;
  const refreshInterval = 1000 / hz;
  const end = seconds * 1000;
  const blockedUntil = (t: number) => {
    for (const stall of stalls) if (t >= stall.from && t < stall.to) return stall.to;
    return t;
  };
  const isHidden = (t: number) => Boolean(hidden && t >= hidden.from && t < hidden.to);

  // Frames: captured on a strict cadence, handed over late by the device's jitter (which also
  // stamps them), decoded a little later; decoder output waits while the main thread is blocked.
  type Event = { t: number; kind: 'frame' | 'refresh'; index: number; stamp: number };
  const events: Event[] = [];
  const captureMs: number[] = [];
  const readyMs: number[] = [];
  let lastReady = -Infinity;
  for (let index = 0; index * interval < end; index += 1) {
    const stamped = index * interval + next() * jitterMs + (offCadence[index] ?? 0);
    // In order, as a socket and a decoder deliver them.
    const ready = Math.max(blockedUntil(stamped + latencyMs + next() * noiseMs + (late[index] ?? 0)), lastReady + 0.2);
    lastReady = ready;
    captureMs.push(stamped);
    readyMs.push(ready);
    events.push({ t: ready, kind: 'frame', index, stamp: stamped });
  }
  // Refreshes: each animation frame's timestamp is the refresh's; its callback runs 0.3 ms later.
  // One that falls in a stall runs at the first refresh after it.
  for (let k = 0; phaseMs + k * refreshInterval < end; k += 1) {
    const t = phaseMs + k * refreshInterval;
    if (blockedUntil(t) !== t || isHidden(t)) continue;
    events.push({ t: t + 0.3, kind: 'refresh', index: k, stamp: t });
  }
  // Decoder output that waited for a stall comes in order, before the refresh after it.
  events.sort((a, b) => a.t - b.t || Number(a.kind === 'refresh') - Number(b.kind === 'refresh') || a.index - b.index);

  const refreshes: Refresh[] = [];
  const presentedAt: Array<number | undefined> = [];
  const skipped = new Set<number>();
  let shown = -1;
  let maxQueue = 0;
  for (const event of events) {
    if (event.kind === 'frame') {
      const pushed = presenter.add((event.stamp + clockOffsetMs) * 1000, event.index, event.t, { hidden: isHidden(event.t) });
      for (const frame of pushed) skipped.add(frame.value);
      maxQueue = Math.max(maxQueue, presenter.length);
      continue;
    }
    const decision = presenter.refresh(event.stamp, event.t);
    for (const frame of decision.skipped) skipped.add(frame.value);
    const isNew = decision.show !== null;
    if (decision.show) {
      shown = decision.show.value;
      presentedAt[shown] = event.stamp;
    }
    refreshes.push({
      t: event.stamp, shown, isNew, skipped: decision.skipped.length, queue: presenter.length,
      addedDelay: presenter.addedDelayMs(event.t),
    });
  }
  return { refreshes, presentedAt, captureMs, readyMs, skipped, maxQueue, presenter };
}

/** Refreshes from `fromMs` on that showed nothing new while frames kept coming. */
function repeats(outcome: Outcome, fromMs = 1000, toMs = Infinity): number {
  return outcome.refreshes.filter((r) => r.t >= fromMs && r.t < toMs && !r.isNew).length;
}

function skips(outcome: Outcome, fromMs = 1000, toMs = Infinity): number {
  return outcome.refreshes.filter((r) => r.t >= fromMs && r.t < toMs).reduce((sum, r) => sum + r.skipped, 0);
}

/** For every frame shown, how many refreshes it stayed on screen, from `fromMs` on. */
function holds(outcome: Outcome, fromMs = 1000): number[] {
  const result: number[] = [];
  let run = 0;
  let current = -2;
  for (const refresh of outcome.refreshes) {
    if (refresh.isNew) {
      if (current >= 0 && refresh.t >= fromMs + 100) result.push(run);
      current = refresh.shown;
      run = 1;
    } else {
      run += 1;
    }
  }
  return result;
}

function latencies(outcome: Outcome, fromMs = 1000): number[] {
  const values: number[] = [];
  outcome.presentedAt.forEach((at, index) => {
    if (at !== undefined && at >= fromMs) values.push(at - outcome.captureMs[index]);
  });
  return values;
}

const max = (values: number[]) => values.reduce((a, b) => Math.max(a, b), -Infinity);

check('a stream at the refresh rate shows exactly one new frame per refresh in every phase', () => {
  for (let phase = 0; phase < 16.6; phase += 0.5) {
    for (const latency of [3, 8, 15.9]) {
      const outcome = simulate({ fps: 60, phaseMs: phase, latencyMs: latency, seed: Math.round(phase * 10 + latency) });
      const label = `phase ${phase} ms, latency ${latency} ms`;
      assert.equal(repeats(outcome), 0, `${label}: repeated refreshes`);
      assert.equal(skips(outcome), 0, `${label}: skipped frames`);
      // As late as needed and no later: within one refresh plus the margin of the decoded frame.
      const worst = max(latencies(outcome));
      assert.ok(worst <= latency + 0.5 + 1000 / 60 + 1.5, `${label}: capture to refresh up to ${worst.toFixed(1)} ms`);
      assert.ok(outcome.maxQueue <= 2, `${label}: ${outcome.maxQueue} frames queued`);
    }
  }
});

check('the delay starts at nothing and stays bounded', () => {
  const outcome = simulate({ fps: 60, phaseMs: 9.8, latencyMs: 9.5, noiseMs: 0.4 });
  assert.equal(outcome.refreshes[0].addedDelay, 0);
  for (const refresh of outcome.refreshes) assert.ok(refresh.addedDelay <= 2 * (1000 / 60) + 1e-6);
});

check('a stream slightly faster than the refresh skips evenly and never repeats', () => {
  for (const phase of [0, 4, 8, 12]) {
    const outcome = simulate({ fps: 60.6, phaseMs: phase, seconds: 12 });
    // 0.6 frames a second too many: about 6 skips in 10 s, each alone.
    const skipped = skips(outcome, 1000, 11_000);
    assert.ok(skipped >= 5 && skipped <= 7, `phase ${phase}: ${skipped} skips`);
    assert.ok(repeats(outcome, 1000, 11_000) <= 1, `phase ${phase}: ${repeats(outcome, 1000, 11_000)} repeats`);
    assert.ok(outcome.refreshes.every((r) => r.skipped <= 1));
  }
});

check('a stream slightly slower than the refresh repeats evenly and never skips', () => {
  for (const phase of [0, 4, 8, 12]) {
    const outcome = simulate({ fps: 59.4, phaseMs: phase, seconds: 12 });
    const repeated = repeats(outcome, 1000, 11_000);
    assert.ok(repeated >= 5 && repeated <= 7, `phase ${phase}: ${repeated} repeats`);
    assert.equal(skips(outcome, 1000, 11_000), 0, `phase ${phase}: skips`);
  }
});

check('uneven delivery up to 8 ms late still shows one new frame per refresh', () => {
  for (const phase of [0, 3, 6, 9, 12, 15]) {
    for (const seed of [1, 2, 3]) {
      const outcome = simulate({ fps: 60, phaseMs: phase, jitterMs: 8, seed, seconds: 12 });
      const refreshes = outcome.refreshes.filter((r) => r.t >= 1000).length;
      const repeated = repeats(outcome);
      assert.ok(repeated <= refreshes * 0.01, `phase ${phase}, seed ${seed}: ${repeated} repeats of ${refreshes}`);
      assert.ok(skips(outcome) <= refreshes * 0.01, `phase ${phase}, seed ${seed}: ${skips(outcome)} skips`);
      const worst = max(latencies(outcome));
      assert.ok(worst <= 8 + 0.5 + 8 + 2 * (1000 / 60) + 1.5, `capture to refresh up to ${worst.toFixed(1)} ms`);
    }
  }
});

check('a frame stamped off the cadence now and then does not upset the timeline', () => {
  for (const phase of [0, 4, 8, 12]) {
    const offCadence = { 200: 12, 320: -11, 440: 13, 441: -4, 560: -12 };
    const outcome = simulate({ fps: 60, phaseMs: phase, jitterMs: 4, offCadence, seconds: 11 });
    const even = simulate({ fps: 60, phaseMs: phase, jitterMs: 4, seconds: 11 });
    // At most the frames that came late (three of them) are missed; the frames after them are
    // shown as they are without them.
    assert.ok(repeats(outcome) <= repeats(even) + 3, `phase ${phase}: ${repeats(outcome)} repeats against ${repeats(even)}`);
    assert.ok(skips(outcome) <= skips(even) + 3, `phase ${phase}: ${skips(outcome)} skips against ${skips(even)}`);
  }
});

check('the delay falls again once the jitter that needed it is gone', () => {
  const outcome = simulate({ fps: 60, phaseMs: 5, jitterMs: 8, seconds: 4 });
  const jittered = outcome.refreshes.filter((r) => r.t > 2000 && r.t < 4000);
  const during = max(jittered.map((r) => r.addedDelay));
  assert.ok(during > 0, 'jitter adds delay');
  // Same stream without jitter: the delay it needs is far less.
  const quiet = simulate({ fps: 60, phaseMs: 5, seconds: 4 });
  const after = max(quiet.refreshes.filter((r) => r.t > 2000).map((r) => r.addedDelay));
  assert.ok(after < during, `${after} ms without jitter, ${during} ms with`);
});

check('after a stall the first refresh shows the newest frame, and latency recovers at once', () => {
  for (const phase of [0, 5, 11]) {
    const stalls = [1000, 2000, 3000, 4000].map((from) => ({ from: from + phase, to: from + phase + 100 }));
    const outcome = simulate({ fps: 60, phaseMs: phase, stalls, seconds: 5 });
    const steady = simulate({ fps: 60, phaseMs: phase, seconds: 5 });
    const steadyLatency = max(latencies(steady));
    for (const stall of stalls) {
      const first = outcome.refreshes.find((r) => r.t >= stall.to);
      assert.ok(first, 'a refresh after the stall');
      // The newest frame decoded by then.
      const newest = outcome.readyMs.reduce((best, ready, index) => (ready <= first.t + 0.3 ? index : best), -1);
      assert.equal(first.shown, newest, `phase ${phase}: the newest frame after the stall at ${stall.from}`);
      // From half a second after the stall, latency is what it is without stalls.
      const later = outcome.presentedAt
        .map((at, index) => (at !== undefined && at >= stall.to + 500 && at < stall.to + 900 ? at - outcome.captureMs[index] : -Infinity));
      assert.ok(max(later) <= steadyLatency + 0.5, `phase ${phase}: ${max(later)} ms after the stall, ${steadyLatency} ms steady`);
      // Between stalls each refresh shows a new frame again.
      assert.equal(repeats(outcome, stall.to + 100, stall.to + 850), 0);
    }
    assert.ok(outcome.maxQueue <= 3);
  }
});

check('one frame that arrives very late does not raise the latency of the others', () => {
  for (const phase of [0, 6, 12]) {
    for (const lateMs of [12, 30]) {
      // One frame (and so the frames queued behind it) late at 3 s, another at 9 s. (Late frames
      // that recur within a few seconds do raise it: that is what the delay is for.)
      const outcome = simulate({ fps: 60, phaseMs: phase, late: { 180: lateMs, 540: lateMs }, seconds: 12 });
      const steady = simulate({ fps: 60, phaseMs: phase, seconds: 12 });
      const after = (o: Outcome, from: number) => max(latencies(o, from));
      // From half a second after each, latency is what it is without them.
      for (const at of [3000, 9000]) {
        const window = (o: Outcome) => o.presentedAt
          .map((t, index) => (t !== undefined && t >= at + 500 && t < at + 2500 ? t - o.captureMs[index] : -Infinity));
        assert.ok(max(window(outcome)) <= max(window(steady)) + 0.5, `phase ${phase}, ${lateMs} ms late at ${at}: ${max(window(outcome))} ms against ${max(window(steady))}`);
      }
      assert.ok(after(outcome, 1000) <= after(steady, 1000) + lateMs + 1000 / 60 + 1);
    }
  }
});

check('a stream faster than the display never starves the refresh while it waits', () => {
  for (const phase of [0, 5, 11]) {
    const outcome = simulate({ fps: 120, phaseMs: phase, late: { 400: 30, 401: 30, 900: 30 }, seconds: 12 });
    // Repeats only right after a late frame.
    const repeated = outcome.refreshes.filter((r) => r.t >= 1000 && !r.isNew).map((r) => r.t);
    assert.ok(repeated.every((t) => (t > 3300 && t < 3450) || (t > 7500 && t < 7650)), `phase ${phase}: repeats at ${repeated.map((t) => t.toFixed(0))}`);
    assert.ok(outcome.maxQueue <= 3);
  }
});

check('30 frames a second on 60 Hz: every frame stays for two refreshes', () => {
  for (let phase = 0; phase < 16.6; phase += 1.1) {
    for (const jitter of [0, 6]) {
      const outcome = simulate({ fps: 30, phaseMs: phase, jitterMs: jitter, seed: Math.round(phase * 7) });
      const held = holds(outcome);
      assert.ok(held.length > 250);
      const uneven = held.filter((h) => h !== 2).length;
      assert.ok(uneven <= (jitter ? 2 : 0), `phase ${phase}, jitter ${jitter}: holds ${JSON.stringify(held.filter((h) => h !== 2))}`);
      assert.equal(skips(outcome), 0);
    }
  }
});

check('60 frames a second on 120 Hz: every frame stays for two refreshes', () => {
  for (let phase = 0; phase < 8.3; phase += 0.7) {
    const outcome = simulate({ fps: 60, hz: 120, phaseMs: phase, seed: Math.round(phase * 10) });
    const held = holds(outcome);
    assert.ok(held.every((h) => h === 2), `phase ${phase}: holds ${JSON.stringify(held.filter((h) => h !== 2))}`);
  }
});

check('120 frames a second on 60 Hz: every other frame, evenly', () => {
  for (let phase = 0; phase < 16.6; phase += 1.3) {
    const outcome = simulate({ fps: 120, phaseMs: phase, seed: Math.round(phase * 10) });
    assert.equal(repeats(outcome), 0, `phase ${phase}: repeats`);
    const late = outcome.refreshes.filter((r) => r.t >= 1000);
    assert.ok(late.every((r) => r.skipped === 1), `phase ${phase}: ${JSON.stringify(late.filter((r) => r.skipped !== 1).slice(0, 5))}`);
    assert.ok(outcome.maxQueue <= 3);
  }
});

check('a hidden page keeps only the newest frame and shows it when it is visible again', () => {
  const outcome = simulate({ fps: 60, phaseMs: 3, hidden: { from: 1000, to: 3000 }, seconds: 4 });
  // While hidden nothing refreshes and one frame waits.
  assert.ok(outcome.refreshes.every((r) => r.t < 1000 || r.t >= 3000));
  const first = outcome.refreshes.find((r) => r.t >= 3000);
  assert.ok(first);
  // Every frame of the hidden period but the newest was passed over.
  const hiddenFrames = outcome.captureMs.filter((_, index) => outcome.readyMs[index] >= 1000 && outcome.readyMs[index] < 3000).length;
  assert.ok(outcome.skipped.size >= hiddenFrames - 1, `${outcome.skipped.size} skipped of ${hiddenFrames}`);
  const newest = outcome.readyMs.reduce((best, ready, index) => (ready <= first.t + 0.3 ? index : best), -1);
  assert.equal(first.shown, newest);
  assert.equal(repeats(outcome, 3100, 4000), 0);
});

check('a hidden page queues one frame at a time', () => {
  const presenter = new Presenter<string>();
  assert.deepEqual(presenter.add(1000, 'a', 0, { hidden: true }), []);
  const pushed = presenter.add(17_667, 'b', 16.7, { hidden: true });
  assert.deepEqual(pushed.map((frame) => frame.value), ['a']);
  assert.equal(presenter.length, 1);
  assert.equal(presenter.refresh(40, 40).show?.value, 'b');
});

check('frames that a late one has made pointless are let go at once', () => {
  const presenter = new Presenter<number>();
  // A steady stream, refreshed: frame i captured at i * 16.667 ms, ready 8 ms later.
  let t = 0;
  for (let index = 0; index < 120; index += 1) {
    t = index * (1000 / 60);
    presenter.add(Math.round(t * 1000), index, t + 8);
    presenter.refresh(t + 12, t + 12.3);
  }
  // The main thread stops for 100 ms; six frames come out of the decoder at once afterwards.
  const after = t + 112;
  const pushed: number[] = [];
  for (let index = 120; index < 126; index += 1) {
    for (const frame of presenter.add(Math.round(index * (1000 / 60) * 1000), index, after + (index - 120) * 0.5)) pushed.push(frame.value);
    assert.ok(presenter.length <= 2, `${presenter.length} frames held while catching up`);
  }
  // Every frame due a refresh ago goes as soon as a newer one comes; the last two were not yet.
  assert.deepEqual(pushed, [120, 121, 122, 123]);
  const decision = presenter.refresh(after + 4.7, after + 5);
  assert.equal(decision.show?.value, 125);
  assert.deepEqual(decision.skipped.map((frame) => frame.value), [124]);
});

check('no more than three frames wait, even when refreshes stop', () => {
  const presenter = new Presenter<number>();
  const pushed: number[] = [];
  for (let index = 0; index < 10; index += 1) {
    for (const frame of presenter.add(index * 16_667, index, index * 16.667 + 8)) pushed.push(frame.value);
    assert.ok(presenter.length <= 3);
  }
  assert.deepEqual(pushed, [0, 1, 2, 3, 4, 5, 6]);
  const decision = presenter.refresh(200, 200);
  assert.equal(decision.show?.value, 9);
  assert.deepEqual(decision.skipped.map((frame) => frame.value), [7, 8]);
});

check('a still screen stops the loop; a frame starts it again', () => {
  const presenter = new Presenter<number>();
  assert.equal(presenter.wantsRefresh(0), false);
  presenter.add(1_000_000, 1, 10);
  assert.equal(presenter.wantsRefresh(11), true);
  presenter.refresh(16.7, 17);
  assert.equal(presenter.length, 0);
  assert.equal(presenter.wantsRefresh(100), true, 'keeps refreshing while the stream may go on');
  assert.equal(presenter.wantsRefresh(300), false, 'stops a quarter of a second after the last frame');
  presenter.add(2_000_000, 2, 1000);
  assert.equal(presenter.wantsRefresh(1000), true);
  // The first frame after a still period is shown at the next refresh.
  assert.equal(presenter.refresh(1016.7, 1017).show?.value, 2);
});

check('clearing returns the waiting frames and forgets the stream', () => {
  const presenter = new Presenter<number>();
  presenter.add(1000, 1, 5);
  presenter.add(17_667, 2, 21);
  assert.deepEqual(presenter.clear().map((frame) => frame.value), [1, 2]);
  assert.equal(presenter.length, 0);
  // A new stream with unrelated capture times is shown at once.
  presenter.add(9_000_000_000, 3, 30);
  assert.equal(presenter.refresh(33.3, 33.5).show?.value, 3);
});

check('a late frame followed by an on-time one does not make two frames share a step', () => {
  const lateOnes = [150, 250, 350, 450, 550];
  const offCadence: Record<number, number> = {};
  for (const index of lateOnes) offCadence[index] = 15.3;
  for (const phase of [0, 3, 6, 9, 12, 15]) {
    const outcome = simulate({ fps: 60, phaseMs: phase, offCadence, seconds: 10, jitterMs: 1, seed: phase + 1 });
    const unshown = lateOnes.flatMap((k) => [k + 1, k + 2]).filter((index) => outcome.presentedAt[index] === undefined);
    assert.deepEqual(unshown, [], `phase ${phase}: frames right after a late one were skipped (${unshown})`);
  }
});

check('a line fitted to a shorter interval cannot lock onto a slower steady stream', () => {
  const refresh = 1000 / 60;
  const fast = 1000 / 75;
  const slow = 1000 / 60;
  for (const phase of [0, 4, 8, 12]) {
    const presenter = new Presenter<number>();
    const events: Array<{ t: number; kind: 'frame' | 'refresh'; index: number; capture: number }> = [];
    // Establish a 75 fps line (13.33 ms, 4/5 of 60 fps), then switch to steady 60 fps.
    let t = 0;
    let index = 0;
    for (; index < 24; index += 1) {
      t = index * fast;
      events.push({ t: t + 8, kind: 'frame', index, capture: t });
    }
    const switchAt = t;
    for (let k = 1; switchAt + k * slow < 8000; k += 1, index += 1) {
      t = switchAt + k * slow;
      events.push({ t: t + 8, kind: 'frame', index, capture: t });
    }
    for (let r = 0; phase + r * refresh < 8000; r += 1) {
      const rt = phase + r * refresh;
      events.push({ t: rt + 0.3, kind: 'refresh', index: r, capture: rt });
    }
    events.sort((a, b) => a.t - b.t || Number(a.kind === 'refresh') - Number(b.kind === 'refresh') || a.index - b.index);
    let shown = -1;
    let steadyRepeats = 0;
    let steadySkips = 0;
    for (const event of events) {
      if (event.kind === 'frame') {
        const dropped = presenter.add(Math.round(event.capture * 1000), event.index, event.t);
        if (event.t >= 2000) steadySkips += dropped.length;
      } else {
        const decision = presenter.refresh(event.capture, event.t);
        if (event.capture >= 2000) {
          steadySkips += decision.skipped.length;
          if (!decision.show && shown >= 0) steadyRepeats += 1;
        }
        if (decision.show) shown = decision.show.value;
      }
    }
    assert.equal(steadyRepeats, 0, `phase ${phase}: locked onto an alias (${steadyRepeats} repeats)`);
    assert.equal(steadySkips, 0, `phase ${phase}: locked onto an alias (${steadySkips} skips)`);
  }
});

check('switching from dropping every third frame to steady 60 fps settles cleanly', () => {
  const interval = 1000 / 60;
  for (const phase of [1, 6, 11, 15]) {
    const presenter = new Presenter<number>();
    const events: Array<{ t: number; kind: 'frame' | 'refresh'; index: number; capture: number }> = [];
    let index = 0;
    // 3 s of 40 fps (every third 60 Hz frame omitted), then 5 s of steady 60 fps.
    for (let slot = 0; slot * interval < 8000; slot += 1) {
      if (slot * interval < 3000 && slot % 3 === 2) continue;
      const capture = slot * interval;
      events.push({ t: capture + 8, kind: 'frame', index, capture });
      index += 1;
    }
    for (let r = 0; phase + r * interval < 8000; r += 1) {
      const rt = phase + r * interval;
      events.push({ t: rt + 0.3, kind: 'refresh', index: r, capture: rt });
    }
    events.sort((a, b) => a.t - b.t || Number(a.kind === 'refresh') - Number(b.kind === 'refresh') || a.index - b.index);
    let shown = -1;
    let steadyRepeats = 0;
    let steadySkips = 0;
    for (const event of events) {
      if (event.kind === 'frame') {
        const dropped = presenter.add(Math.round(event.capture * 1000), event.index, event.t);
        if (event.t >= 4000) steadySkips += dropped.length;
      } else {
        const decision = presenter.refresh(event.capture, event.t);
        if (event.capture >= 4000) {
          steadySkips += decision.skipped.length;
          if (!decision.show && shown >= 0) steadyRepeats += 1;
        }
        if (decision.show) shown = decision.show.value;
      }
    }
    assert.equal(steadyRepeats, 0, `phase ${phase}: ${steadyRepeats} repeats after returning to 60 fps`);
    assert.equal(steadySkips, 0, `phase ${phase}: ${steadySkips} skips after returning to 60 fps`);
  }
});

check('bunched frames at the start of a stream do not establish a fraction of the cadence', () => {
  const interval = 1000 / 60;
  for (const phase of [0, 4, 8, 12]) {
    const next = random(phase + 7);
    const presenter = new Presenter<number>();
    const events: Array<{ t: number; kind: 'frame' | 'refresh'; index: number; capture: number }> = [];
    let index = 0;
    let extrasInWindow = 0;
    // Two bursts separated by a pause, each opening with bunched captures 3 ms apart.
    for (const start of [0, 3000]) {
      for (let k = 0; k < 120; k += 1) {
        const capture = start + k * interval + (next() - 0.5) * 4;
        events.push({ t: capture + 8, kind: 'frame', index, capture });
        index += 1;
        if (k === 0 || k === 2 || k % 30 === 15) {
          const extra = capture + 2.5 + next() * 2;
          events.push({ t: extra + 8, kind: 'frame', index, capture: extra });
          index += 1;
          if ((extra >= 500 && extra < 2000) || (extra >= 3500 && extra < 5000)) extrasInWindow += 1;
        }
      }
    }
    for (let r = 0; phase + r * interval < 5000; r += 1) {
      const rt = phase + r * interval;
      events.push({ t: rt + 0.3, kind: 'refresh', index: r, capture: rt });
    }
    events.sort((a, b) => a.t - b.t || Number(a.kind === 'refresh') - Number(b.kind === 'refresh') || a.index - b.index);
    let shown = -1;
    let steadyRepeats = 0;
    let steadySkips = 0;
    const inWindow = (t: number) => (t >= 500 && t < 2000) || (t >= 3500 && t < 5000);
    for (const event of events) {
      if (event.kind === 'frame') {
        const dropped = presenter.add(Math.round(event.capture * 1000), event.index, event.t);
        if (inWindow(event.t)) steadySkips += dropped.length;
      } else {
        const decision = presenter.refresh(event.capture, event.t);
        if (inWindow(event.capture)) {
          steadySkips += decision.skipped.length;
          if (!decision.show && shown >= 0) steadyRepeats += 1;
        }
        if (decision.show) shown = decision.show.value;
      }
    }
    assert.ok(steadyRepeats <= 6, `phase ${phase}: ${steadyRepeats} repeats after bunched start`);
    assert.ok(steadySkips <= extrasInWindow + 6, `phase ${phase}: ${steadySkips} skips (only ${extrasInWindow} extra frames)`);
  }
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
