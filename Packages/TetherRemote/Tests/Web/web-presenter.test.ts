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
  /** How much faster the host's clock runs than the page's, in parts per million. */
  hostClockPpm?: number;
  /**
   * How much later than `latencyMs` frame `index`, captured at `captureMs`, is decoded, in place
   * of up to `noiseMs`: a model of a link or a decoder. `next` gives repeatable numbers in [0, 1).
   */
  delivery?: (index: number, captureMs: number, next: () => number) => number;
  /** The person's finger is on the device in this period: the page says so at every refresh. */
  touching?: { from: number; to: number; lateLimit?: number };
  /** Submit an eligible frame between two animation callbacks. */
  earlyPaint?: boolean;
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
  hidden, clockOffsetMs = 123_456.789, hostClockPpm = 0, delivery, seed = 1, late = {}, offCadence = {}, touching,
  earlyPaint = false,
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
    const noise = delivery ? delivery(index, stamped, next) : next() * noiseMs;
    const ready = Math.max(blockedUntil(stamped + latencyMs + noise + (late[index] ?? 0)), lastReady + 0.2);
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
  let submitted: number | undefined;
  let maxQueue = 0;
  for (const event of events) {
    if (event.kind === 'frame') {
      const hostMs = event.stamp * (1 + hostClockPpm / 1e6) + clockOffsetMs;
      const pushed = presenter.add(hostMs * 1000, event.index, event.t, { hidden: isHidden(event.t) });
      for (const frame of pushed) skipped.add(frame.value);
      if (earlyPaint && !isHidden(event.t)) {
        const early = presenter.takeEarly(event.t);
        if (early) {
          assert.equal(submitted, undefined);
          for (const frame of early.skipped) skipped.add(frame.value);
          submitted = early.show.value;
        }
      }
      maxQueue = Math.max(maxQueue, presenter.length);
      continue;
    }
    // A pointer move is handled just before the animation frame that follows it.
    if (touching && event.t >= touching.from && event.t < touching.to) presenter.interacted(event.t, touching.lateLimit);
    const decision = presenter.refresh(event.stamp, event.t);
    for (const frame of decision.skipped) skipped.add(frame.value);
    if (submitted !== undefined) assert.equal(decision.show, null, 'early picture overwritten');
    const nextPicture = submitted ?? decision.show?.value;
    submitted = undefined;
    const isNew = nextPicture !== undefined;
    if (isNew) {
      shown = nextPicture;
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
/** The value a fraction `q` of the way through the sorted values. */
const quantile = (values: number[], q: number) => {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
};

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

check('early painting preserves 60 distinct pictures per second at every refresh phase', () => {
  for (let phaseMs = 0; phaseMs < 16.6; phaseMs += 0.5) {
    const stream = { fps: 60, phaseMs, seed: Math.round(phaseMs * 10 + 1) };
    const outcome = simulate({ ...stream, earlyPaint: true });
    assert.equal(repeats(outcome), 0, `phase ${phaseMs}: repeats`);
    assert.equal(skips(outcome), 0, `phase ${phaseMs}: skips`);
    assert.deepEqual(outcome.presentedAt.slice(60), simulate(stream).presentedAt.slice(60));
  }
});

/** What the page says of a simulator's frames: it can publish a step twice. */
const simulator = { stepMs: 1000 / 60 };

function steadyPresenter(refreshMs = 1000 / 60) {
  const presenter = new Presenter<number>();
  for (let i = 0; i < 30; i++) {
    presenter.add(i * 1_000_000 / 60, i, i * 1000 / 60 + 2);
    presenter.refresh(i * 1000 / 60 + 10);
    if (refreshMs < 10) presenter.refresh(i * 1000 / 60 + 10 + refreshMs);
  }
  return presenter;
}

check('a steady stream can paint before refresh, with just one picture assigned to that refresh', () => {
  const presenter = steadyPresenter();
  for (let i = 30; i < 630; ++i) {
    const now = i * 1000 / 60 + 2;
    presenter.add(i * 1_000_000 / 60, i, now);
    const wait = presenter.earlyDelayMs(now);
    assert.ok(wait !== null && wait < 8);
    const early = presenter.takeEarly(now + wait + 0.01);
    assert.equal(early?.show.value, i);
    assert.equal(presenter.takeEarly(now + wait + 0.1), null);
    assert.deepEqual(presenter.refresh(now + 8), { show: null, skipped: [] });
  }
});

check('a second arrival cannot overwrite a submitted picture, and clearing a stream frees its slot', () => {
  const presenter = steadyPresenter();
  presenter.add(500_000, 30, 502);
  assert.equal(presenter.takeEarly(502), null, 'too close to the last paint');
  assert.equal(presenter.takeEarly(506)?.show.value, 30);
  presenter.add(516_667, 31, 508);
  assert.equal(presenter.takeEarly(509), null);
  assert.equal(presenter.refresh(510).show, null);
  assert.equal(presenter.refresh(527).show?.value, 31);
  presenter.add(533_333, 32, 536);
  assert.equal(presenter.takeEarly(540)?.show.value, 32);
  assert.deepEqual(presenter.clear(), []);
  presenter.add(100, 0, 541);
  assert.equal(presenter.refresh(543).show?.value, 0);
});

check('during a gesture the answer to a touch is painted over the tick it belongs to', () => {
  const touched = steadyPresenter();
  touched.interacted(501, 5);
  touched.add(500_000, 30, 502);
  assert.equal(touched.takeEarly(506)?.show.value, 30);
  touched.add(504_000, 31, 507, simulator);
  assert.equal(touched.earlyDelayMs(507), 0);
  assert.equal(touched.takeEarly(507)?.show.value, 31);
  assert.equal(touched.length, 0);
  assert.deepEqual(touched.refresh(510), { show: null, skipped: [] });
  // The next tick goes on as usual.
  touched.add(516_667, 32, 519);
  assert.equal(touched.takeEarly(520)?.show.value, 32);
  touched.add(533_333, 33, 525);
  assert.equal(touched.takeEarly(525), null, 'the next step keeps its own refresh');

  const watched = steadyPresenter();
  watched.add(500_000, 30, 502);
  assert.equal(watched.takeEarly(506)?.show.value, 30);
  watched.add(504_000, 31, 507);
  assert.equal(watched.takeEarly(507), null, 'nobody waits for an answer');
});

check('of two waiting pictures of the same tick, the newer one is painted', () => {
  const presenter = steadyPresenter();
  presenter.interacted(501, 5);
  presenter.add(500_000, 30, 502);
  presenter.add(504_000, 31, 505, simulator);
  const early = presenter.takeEarly(506);
  assert.equal(early?.show.value, 31);
  assert.deepEqual(early?.skipped.map((frame) => frame.value), [30]);
});

check('a simulator that publishes every tick twice keeps its timeline and shows every answer', () => {
  const presenter = steadyPresenter();
  const step = 1000 / 60;
  const shown: number[] = [];
  let painted: number | undefined;
  let latest: number | undefined;
  for (let i = 30; i < 330; i++) {
    const tick = i * step;
    // The person drags; the tick shows the old position, the app's answer follows 5 ms later.
    presenter.interacted(tick, 5);
    for (const [captured, value] of [[tick, i - 0.5], [tick + 5, i]]) {
      presenter.add(captured * 1000, value, captured + 2, simulator);
      const wait = presenter.earlyDelayMs(captured + 2);
      if (wait === null || captured + 2 + wait >= tick + 9.5) continue;
      painted = presenter.takeEarly(captured + 2 + wait + 0.01)?.show.value ?? painted;
    }
    if (painted !== undefined && painted !== latest) shown.push(latest = painted);
    const late = presenter.refresh(tick + 10).show?.value;
    if (late !== undefined) painted = late;
  }
  // Each refresh shows the answer to the touch of its own tick.
  assert.deepEqual(shown.slice(-200), Array.from({ length: 200 }, (_, n) => 130 + n));
});

interface Drag {
  hz?: number;
  phaseMs: number;
  /** Every how many ticks the app's answer comes as a second picture (0: never). */
  secondEvery: number;
  stepMs?: number;
}

/**
 * Three seconds of a drag on a simulator whose screen was still before, with what `Mirror` paints
 * between refreshes. Returns how long after it was published each step's last picture, or a later
 * one, was on the display, and the refreshes that showed nothing new.
 */
function dragFromRest({ hz = 60, phaseMs, secondEvery, stepMs = simulator.stepMs }: Drag): { lags: number[]; repeats: number } {
  const presenter = new Presenter<number>();
  const next = random(Math.round(phaseMs * 100) + secondEvery);
  const pictures: Array<{ made: number; ready: number; last: boolean }> = [];
  for (let step = 0; step < 180; step += 1) {
    const made = 50 + step * 1000 / 60 + next();
    const answered = secondEvery > 0 && step % secondEvery === 0;
    pictures.push({ made, ready: made + 5 + next(), last: !answered });
    if (answered) pictures.push({ made: made + 5 + next(), ready: made + 11 + next(), last: true });
  }
  const refreshMs = 1000 / hz;
  const shownAt: number[] = [];
  const painted: Array<{ at: number; index: number }> = [];
  let added = 0;
  let timer = Infinity;
  let shown = -1;
  let repeats = 0;
  const paintEarly = (now: number, afterRefresh = false) => {
    const wait = timer === Infinity ? presenter.earlyDelayMs(now) : null;
    if (wait === null) return;
    if (afterRefresh || wait > 0) {
      timer = now + Math.max(0.5, Math.ceil(wait));
      return;
    }
    const early = presenter.takeEarly(now);
    if (early) painted.push({ at: now, index: early.show.value });
  };
  for (let refresh = phaseMs; added < pictures.length; refresh += refreshMs) {
    for (;;) {
      const now = Math.min(timer, pictures[added]?.ready ?? Infinity);
      if (now >= refresh) break;
      presenter.interacted(now, 5);
      if (now === timer) timer = Infinity;
      else presenter.add(pictures[added].made * 1000, added++, now, { stepMs });
      // The early paint is for a display that keeps the stream's pace.
      if (hz === 60) paintEarly(now);
    }
    // The display takes what was painted before this refresh.
    const before = shown;
    while (painted.length && painted[0].at < refresh) shown = painted.shift()!.index;
    if (refresh > pictures[0].ready + refreshMs && shown === before) repeats += 1;
    for (let index = shownAt.length; index <= shown; index += 1) shownAt.push(refresh);
    timer = Infinity;
    const show = presenter.refresh(refresh, refresh + 0.3).show;
    if (show) painted.push({ at: refresh + 0.3, index: show.value });
    if (hz === 60 && presenter.length) paintEarly(refresh + 0.3, true);
  }
  return { lags: shownAt.flatMap((at, index) => (pictures[index].last ? [at - pictures[index].made] : [])), repeats };
}

const mean = (values: number[]) => values.reduce((a, b) => a + b, 0) / values.length;

for (const hz of [60, 120]) {
  check(`a drag from a still screen answers as soon when ticks have second pictures, at ${hz} Hz`, () => {
    const run = (secondEvery: number, stepMs?: number) => {
      const runs = Array.from({ length: 16 }, (_, k) => dragFromRest({ hz, phaseMs: k / 16 * 1000 / hz, secondEvery, stepMs }));
      return { lag: mean(runs.flatMap((drag) => drag.lags)), repeats: mean(runs.map((drag) => drag.repeats)) };
    };
    const plain = run(0);
    for (const secondEvery of [1, 2, 4]) {
      const drag = run(secondEvery);
      const label = `every ${secondEvery}: ${JSON.stringify(drag)}, without any ${JSON.stringify(plain)}`;
      assert.ok(drag.lag <= plain.lag + 1, label);
      assert.ok(drag.repeats <= plain.repeats + 1, label);
    }
  });
}

check('a second picture that missed the refresh of its tick takes none from the next tick', () => {
  const step = 1000 / 60;
  const touched = steadyPresenter();
  touched.interacted(501, 5);
  touched.add(500_000, 30, 506);
  assert.equal(touched.takeEarly(506)?.show.value, 30);
  assert.equal(touched.refresh(510).show, null);
  // The answer comes when the display has just shown its tick: it is painted for the next refresh,
  touched.add(505_000, 31, 511, simulator);
  assert.ok(touched.earlyDelayMs(511)! > 0, 'not on top of the tick being shown');
  assert.equal(touched.takeEarly(519)?.show.value, 31);
  // and the next tick, which shows it as well, is painted over it.
  touched.add((500 + step) * 1000, 32, 500 + step + 6);
  assert.equal(touched.earlyDelayMs(500 + step + 6), 0);
  assert.equal(touched.takeEarly(500 + step + 6)?.show.value, 32);
  assert.deepEqual(touched.refresh(510 + step), { show: null, skipped: [] });

  // When both wait, the tick is painted and the answer before it passed over.
  touched.add((505 + step) * 1000, 33, 511 + step, simulator);
  touched.add((500 + 2 * step) * 1000, 34, 505.5 + 2 * step);
  const early = touched.takeEarly(505.5 + 2 * step);
  assert.equal(early?.show.value, 34);
  assert.deepEqual(early?.skipped.map((frame) => frame.value), [33]);
});

check('a later frame in the queue does not delay the single picture due next', () => {
  const presenter = new Presenter<number>();
  const step = 1000 / 60;
  // The decoder normally finishes just after refresh. Then one picture finishes
  // much faster, before the previous one has been submitted.
  for (let i = 0; i <= 40; i++) {
    presenter.refresh(i * step + 10);
    presenter.add(i * step * 1000, i, i * step + 12);
  }
  presenter.add(41 * step * 1000, 41, 41 * step + 2);
  assert.equal(presenter.takeEarly(40 * step + 24)?.show.value, 40);
  assert.equal(presenter.length, 1);
  assert.equal(presenter.refresh(41 * step + 10).show, null);
  assert.equal(presenter.refresh(42 * step + 10).show?.value, 41);
});

check('after input delayed delivery, the next picture can paint without waiting behind the missed one', () => {
  const presenter = steadyPresenter();
  presenter.interacted(501, 5);
  assert.equal(presenter.refresh(510).show, null);
  presenter.add(500_000, 30, 512);
  assert.equal(presenter.takeEarly(512), null);
  presenter.add(516_667, 31, 519);
  assert.equal(presenter.earlyDelayMs(519), 0);
  const early = presenter.takeEarly(519);
  assert.equal(early?.show.value, 31);
  assert.deepEqual(early?.skipped.map(f => f.value), [30]);
  assert.equal(presenter.length, 0);
  assert.deepEqual(presenter.refresh(527), { show: null, skipped: [] });
  presenter.add(533_333, 32, 536);
  assert.equal(presenter.takeEarly(536)?.show.value, 32);
});

check('a late pair close to refresh leaves the final choice to the callback', () => {
  const presenter = steadyPresenter();
  presenter.interacted(501, 5);
  presenter.refresh(510);
  presenter.add(500_000, 30, 511);
  presenter.add(516_667, 31, 524);
  assert.equal(presenter.earlyDelayMs(524), null);
  assert.equal(presenter.takeEarly(524), null);
  const next = presenter.refresh(527);
  assert.equal(next.show?.value, 31);
  assert.deepEqual(next.skipped.map(f => f.value), [30]);
});

check('after an early paint, an older update cannot reserve the next refresh during a gesture', () => {
  const presenter = steadyPresenter();
  presenter.interacted(501, 5);
  presenter.add(500_000, 30, 502);
  assert.equal(presenter.takeEarly(506)?.show.value, 30);
  presenter.add(501_000, 31, 508);
  assert.equal(presenter.refresh(510).show, null);
  presenter.add(516_667, 32, 520);
  const next = presenter.takeEarly(520);
  assert.equal(next?.show.value, 32);
  assert.deepEqual(next?.skipped.map(f => f.value), [31]);
  // The newest picture is the one the refresh finds painted.
  presenter.add(518_000, 33, 523);
  assert.equal(presenter.takeEarly(523)?.show.value, 33);
  assert.deepEqual(presenter.refresh(527), { show: null, skipped: [] });
});

check('closely spaced captures across an occupied refresh leave room for a newer update', () => {
  const presenter = steadyPresenter();
  presenter.interacted(501, 5);
  presenter.add(500_000, 30, 502);
  assert.equal(presenter.takeEarly(506)?.show.value, 30);
  presenter.add(505_000, 31, 508);
  assert.equal(presenter.refresh(510).show, null);
  presenter.add(513_000, 32, 519);
  const next = presenter.takeEarly(519);
  assert.equal(next?.show.value, 32);
  assert.deepEqual(next?.skipped.map(f => f.value), [31]);
  presenter.add(516_667, 33, 522);
  assert.equal(presenter.takeEarly(522)?.show.value, 33);
  assert.deepEqual(presenter.refresh(527), { show: null, skipped: [] });
});

check('a late pair outside the interaction window still waits for the refresh', () => {
  const presenter = steadyPresenter();
  presenter.interacted(-600);
  presenter.refresh(510);
  presenter.add(500_000, 30, 512);
  presenter.add(516_667, 31, 519);
  assert.equal(presenter.takeEarly(519), null);
  const decision = presenter.refresh(527);
  assert.equal(decision.show?.value, 31);
  assert.deepEqual(decision.skipped.map(f => f.value), [30]);
});

check('a picture already due on an occupied refresh cannot keep the stream one refresh behind', () => {
  const presenter = steadyPresenter();
  presenter.add(500_000, 30, 502);
  assert.equal(presenter.takeEarly(506)?.show.value, 30);
  presenter.add(501_000, 31, 508); // A second update to the step just submitted.
  assert.equal(presenter.refresh(510).show, null);
  assert.equal(presenter.takeEarly(519), null);
  presenter.add(516_667, 32, 520);
  const next = presenter.refresh(527);
  assert.equal(next.show?.value, 32);
  assert.deepEqual(next.skipped.map(({ value }) => value), [31]);
});

check('when a late sample is about to expire, the next arrival can still win the refresh', () => {
  const presenter = new Presenter<number>({ requirementWindowMs: 60 });
  const step = 1000 / 60;
  for (let i = 0; i <= 33; i++) {
    const t = i * step;
    const late = i === 30 || i === 31;
    if (!late) presenter.add(t * 1000, i, t + 2);
    presenter.refresh(t + 5);
    if (late) presenter.add(t * 1000, i, t + 8);
  }
  // The first late sample expires at 568 ms, between the early paint and the refresh.
  assert.equal(presenter.length, 1);
  assert.ok(presenter.addedDelayMs(567.6) > 10);
  assert.equal(presenter.takeEarly(567.6), null);
  assert.ok(presenter.addedDelayMs(567.6) > 10, 'looking ahead must not expire the sample now');
  presenter.add(34 * step * 1000, 34, 34 * step + 2);
  const next = presenter.refresh(34 * step + 5);
  assert.equal(next.show?.value, 34);
  assert.deepEqual(next.skipped.map(({ value }) => value), [33]);
});

check('an apparent missing step waits for the following picture to settle its place', () => {
  const presenter = steadyPresenter();
  presenter.refresh(510);
  presenter.add(511_000, 30, 513);
  assert.equal(presenter.takeEarly(514), null);
  presenter.add(516_667, 31, 519);
  const next = presenter.refresh(527);
  assert.equal(next.show?.value, 31);
  assert.deepEqual(next.skipped.map(({ value }) => value), [30]);
});

check('a late capture that is ready for its own refresh need not wait for the next picture', () => {
  const presenter = steadyPresenter();
  // The 26 ms gap from picture 29 rounds up to two ticks, but picture 30
  // is already decoded when its refresh runs. Picture 31 confirms it was late.
  presenter.add(509_400, 30, 509.9);
  assert.equal(presenter.takeEarly(509.9), null);
  assert.equal(presenter.refresh(510).show?.value, 30);
  for (let i = 31; i <= 90; ++i) {
    const t = i * 1000 / 60;
    presenter.add(t * 1000, i, t + 2);
    const next = presenter.refresh(t + 10);
    assert.equal(next.show?.value, i);
    assert.equal(next.skipped.length, 0);
  }
});

check('after a source stall, an update before the next refresh can replace the first capture', () => {
  const presenter = steadyPresenter();
  presenter.interacted(500, 5);
  for (const t of [510, 527]) assert.equal(presenter.refresh(t).show, null);
  presenter.add(533_333, 32, 535.4);
  assert.equal(presenter.refresh(534, 536).show, null);
  presenter.add(534_333, 33, 537);
  const next = presenter.refresh(551);
  assert.equal(next.show?.value, 33);
  assert.deepEqual(next.skipped.map(f => f.value), [32]);
  assert.equal(presenter.length, 0);
});

check('a genuine two-tick source gap keeps its place even if the next decode is fast', () => {
  const presenter = new Presenter<number>();
  for (let i = 0; i < 30; i++) {
    const t = i * 1000 / 60;
    presenter.add(t * 1000, i, t + 18);
    presenter.refresh(t + 20);
  }
  presenter.add(516_667, 31, 518);
  assert.equal(presenter.refresh(520).show, null);
  assert.equal(presenter.refresh(537).show?.value, 31);
});

check('early paint leaves the queue intact across a stall, an unproven cadence or a faster display', () => {
  for (const presenter of [new Presenter<number>(), steadyPresenter(1000 / 120)]) {
    presenter.add(500_000, 30, 502);
    assert.equal(presenter.takeEarly(506), null);
    assert.equal(presenter.refresh(510).show?.value, 30);
  }
  const stalled = steadyPresenter();
  stalled.add(500_000, 30, 502);
  assert.equal(stalled.takeEarly(506)?.show.value, 30);
  stalled.add(600_000, 36, 602);
  assert.equal(stalled.takeEarly(606), null);
  assert.equal(stalled.refresh(610).show?.value, 36);
});

check('the first picture ready between the refresh stamp and its callback is shown on that refresh', () => {
  const presenter = new Presenter<number>();
  presenter.add(0, 1, 10.25);
  assert.equal(presenter.refresh(10, 10.5).show?.value, 1);
  assert.equal(presenter.wantsRefresh(300), false);
  presenter.add(400_000, 2, 410.25);
  assert.equal(presenter.refresh(410, 410.5).show?.value, 2);
  presenter.clear();
  presenter.add(0, 3, 435.25);
  assert.equal(presenter.refresh(435, 435.5).show?.value, 3);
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
    // Each frame far off its step costs at most one repeat and one skip: a late one (rare, so the
    // delay does not wait for it) misses its refresh, and an early one is taken for a newer
    // picture of the step before, which a source stamping on arrival sends but never an early
    // one. The frames after them are shown as they are without them.
    assert.ok(repeats(outcome) <= repeats(even) + 4, `phase ${phase}: ${repeats(outcome)} repeats against ${repeats(even)}`);
    assert.ok(skips(outcome) <= skips(even) + 4, `phase ${phase}: ${skips(outcome)} skips against ${skips(even)}`);
    for (const at of [200, 320, 440, 560]) {
      const t = outcome.captureMs[at];
      assert.ok(repeats(outcome, t + 300, t + 1500) <= repeats(even, t + 300, t + 1500), `phase ${phase}: repeats after frame ${at}`);
    }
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
      // One frame (and so the frames queued behind it) late at 3 s, another at 15 s. (Late frames
      // that recur within ten seconds do raise it: that is what the delay is for.)
      const outcome = simulate({ fps: 60, phaseMs: phase, late: { 180: lateMs, 900: lateMs }, seconds: 18 });
      const steady = simulate({ fps: 60, phaseMs: phase, seconds: 18 });
      const after = (o: Outcome, from: number) => max(latencies(o, from));
      // From half a second after each, latency is what it is without them.
      for (const at of [3000, 15_000]) {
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
    // Establish a 75 fps line (13.33 ms, 4/5 of 60 fps), then switch to steady 60 fps. Counted
    // from 3 s: the switch may hold the delay up for the two seconds the presenter remembers it,
    // and coming back down costs one skip.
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
        if (event.t >= 3000) steadySkips += dropped.length;
      } else {
        const decision = presenter.refresh(event.capture, event.t);
        if (event.capture >= 3000) {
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

/** A stream given frame by frame: capture and ready times in ms, shown on a 60 Hz display. */
interface Played {
  /** For each frame: the refresh that showed it, or undefined. */
  presentedAt: Array<number | undefined>;
  /** For each frame: the page's clock when the refresh that showed it ran. */
  shownNow: Array<number | undefined>;
  /** Frame indices in the order they were shown. */
  order: number[];
  skipped: Set<number>;
  refreshes: Array<{ t: number; isNew: boolean; addedDelay: number }>;
  maxQueue: number;
}

function play(frames: Array<{ capture: number; ready: number }>, { phaseMs = 0, seconds = 10, hz = 60 } = {}): Played {
  const presenter = new Presenter<number>();
  type Event = { t: number; kind: 'frame' | 'refresh'; index: number; stamp: number };
  const events: Event[] = frames.map((frame, index) => ({ t: frame.ready, kind: 'frame', index, stamp: frame.capture }));
  for (let k = 0; phaseMs + k * (1000 / hz) < seconds * 1000; k += 1) {
    const t = phaseMs + k * (1000 / hz);
    events.push({ t: t + 0.3, kind: 'refresh', index: k, stamp: t });
  }
  events.sort((a, b) => a.t - b.t || Number(a.kind === 'refresh') - Number(b.kind === 'refresh') || a.index - b.index);
  const played: Played = { presentedAt: [], shownNow: [], order: [], skipped: new Set(), refreshes: [], maxQueue: 0 };
  for (const event of events) {
    if (event.kind === 'frame') {
      for (const frame of presenter.add(Math.round((event.stamp + 98_765.4) * 1000), event.index, event.t)) played.skipped.add(frame.value);
      played.maxQueue = Math.max(played.maxQueue, presenter.length);
      continue;
    }
    const decision = presenter.refresh(event.stamp, event.t);
    for (const frame of decision.skipped) played.skipped.add(frame.value);
    if (decision.show) {
      played.presentedAt[decision.show.value] = event.stamp;
      played.shownNow[decision.show.value] = event.t;
      played.order.push(decision.show.value);
    }
    played.refreshes.push({ t: event.stamp, isNew: decision.show !== null, addedDelay: presenter.addedDelayMs(event.t) });
  }
  return played;
}

const playedRepeats = (played: Played, fromMs: number, toMs = Infinity) =>
  played.refreshes.filter((r) => r.t >= fromMs && r.t < toMs && !r.isNew).length;

check('returning to 60 fps after a slow stretch does not mistake every few frames for duplicates', () => {
  for (const rate of [48, 50, 52.5, 54, 55, 56, 57]) {
    const frames: Array<{ capture: number; ready: number }> = [];
    const lastSlow = 95 * 1000 / rate;
    for (let i = 0; ; i++) {
      const capture = i < 96 ? i * 1000 / rate : lastSlow + (i - 95) * 1000 / 60;
      if (capture >= 6000) break;
      frames.push({ capture, ready: capture + 6 });
    }
    for (const phaseMs of [1, 4, 9, 13]) {
      const played = play(frames, { phaseMs, seconds: 6 });
      // Allow the two-second delay window to expire and the presenter to settle.
      const from = lastSlow + 2500;
      const label = `${rate} fps, phase ${phaseMs}`;
      assert.equal(playedRepeats(played, from), 0, label);
      assert.equal([...played.skipped].filter(i => frames[i].capture >= from).length, 0, label);
    }
  }
});

check('late frames that recur are shown on the source\'s cadence, one refresh before the next', () => {
  // Phases away from the refreshes these frames arrive on: within the half millisecond of noise
  // either side of one, a frame is late at some refreshes and not at others, so fewer are late.
  for (const phase of [0, 5, 10, 16]) {
    for (const lateMs of [6, 12]) {
      // Four frames a second stamped and delivered late, as a source that missed its tick does.
      const offCadence: Record<number, number> = {};
      for (let index = 30; index < 600; index += 15) offCadence[index] = lateMs;
      const outcome = simulate({ fps: 60, phaseMs: phase, offCadence, seconds: 10, seed: phase + lateMs });
      const label = `phase ${phase}, ${lateMs} ms late`;
      assert.equal(repeats(outcome, 2000), 0, `${label}: repeats`);
      assert.equal(skips(outcome, 2000), 0, `${label}: skips`);
      for (const index of Object.keys(offCadence).map(Number).filter((index) => outcome.captureMs[index] > 2000)) {
        const [before, at, after] = [index - 1, index, index + 1].map((i) => outcome.presentedAt[i]);
        assert.ok(before !== undefined && at !== undefined && after !== undefined, `${label}: frame ${index} or a neighbour not shown`);
        assert.ok(Math.abs(at - before - 1000 / 60) < 1 && Math.abs(after - at - 1000 / 60) < 1, `${label}: frame ${index} off its refresh`);
      }
    }
  }
});

check('a late frame rarer than one in ten seconds costs at most a repeat, never the latency of the others', () => {
  for (const phase of [0, 4, 8, 12]) {
    for (const lateMs of [6, 12]) {
      const offCadence: Record<number, number> = { 150: lateMs, 870: lateMs, 1590: lateMs };
      const outcome = simulate({ fps: 60, phaseMs: phase, offCadence, seconds: 28, seed: phase + 1 });
      const steady = simulate({ fps: 60, phaseMs: phase, seconds: 28, seed: phase + 1 });
      const label = `phase ${phase}, ${lateMs} ms late`;
      assert.ok(repeats(outcome) <= repeats(steady) + 3, `${label}: ${repeats(outcome)} repeats`);
      // Every other frame is shown as soon as without them.
      const others = (o: Outcome) => latencies(o).filter((_, index) => ![150, 151, 870, 871, 1590, 1591].includes(index));
      assert.ok(max(others(outcome)) <= max(others(steady)) + 0.5, `${label}: ${max(others(outcome))} ms against ${max(others(steady))}`);
    }
  }
});

check('late frames that recur within ten seconds raise the delay rather than each costing a repeat', () => {
  for (const phase of [0, 4, 8, 12]) {
    for (const lateMs of [6, 12]) {
      // One late frame every three seconds, six in all: six repeats if each cost one.
      const offCadence: Record<number, number> = {};
      for (let index = 150; index < 1200; index += 180) offCadence[index] = lateMs;
      const outcome = simulate({ fps: 60, phaseMs: phase, offCadence, seconds: 20, seed: phase + 1 });
      const steady = simulate({ fps: 60, phaseMs: phase, seconds: 20, seed: phase + 1 });
      const label = `phase ${phase}, ${lateMs} ms late`;
      // The first is left late, the delay rises once the late frames recur (a rise shows the
      // picture before one refresh longer), and the rest are covered.
      assert.ok(repeats(outcome) <= repeats(steady) + 3, `${label}: ${repeats(outcome)} repeats, ${repeats(steady)} steady`);
      // What it costs: the others wait at most one refresh more.
      assert.ok(max(latencies(outcome)) <= max(latencies(steady)) + 1000 / 60 + lateMs + 0.5);
    }
  }
});

// Links and decoders as the page meets them, each a function of a seeded generator.
const deliveries: Record<string, NonNullable<Simulation['delivery']>> = {
  none: () => 0,
  // Up to 0.6 ms, and one frame in a hundred 2 to 8 ms late.
  'tails': (_index, _capture, next) => next() * 0.6 + (next() < 0.01 ? 2 + next() * 6 : 0),
  '2 ms': (_index, _capture, next) => next() * 2,
};

/** Wi-Fi: twice a second the link holds everything back for `holdMs`, then delivers it at once. */
function wifi(holdMs: number): NonNullable<Simulation['delivery']> {
  return (_index, capture, next) => {
    const period = 500;
    const k = Math.floor(capture / period);
    const from = k * period + (((k * 7919) % 9) / 9) * (period - holdMs);
    return capture >= from && capture < from + holdMs ? from + holdMs - capture : next() * 0.6;
  };
}

/**
 * Frames passed over that the rates do not force (a faster source must skip), per 1,200 frames,
 * and the cadence error of what was shown: frames captured from 1 s on, until 200 ms before the
 * end (the last ones are still waiting when it comes).
 */
function evenness(outcome: Outcome, fps: number, hz: number): { lostPer1200: number; cadence: number[] } {
  const end = outcome.refreshes[outcome.refreshes.length - 1].t - 200;
  const counted = (capture: number) => capture >= 1000 && capture < end;
  const shown = outcome.presentedAt
    .map((at, index) => ({ at, index }))
    .filter(({ at, index }) => at !== undefined && counted(outcome.captureMs[index])) as Array<{ at: number; index: number }>;
  const frames = outcome.captureMs.filter(counted).length;
  const forced = frames * Math.max(0, 1 - hz / fps);
  const cadence = shown.slice(1).map((frame, k) => Math.abs(frame.at - shown[k].at - (outcome.captureMs[frame.index] - outcome.captureMs[shown[k].index])));
  return { lostPer1200: ((frames - shown.length - forced) / frames) * 1200, cadence };
}

/** The cadence error of the best a display can do: each frame at the first refresh after a fixed delay. */
function idealCadence(outcome: Outcome, hz: number, phaseMs: number): number[] {
  const refresh = 1000 / hz;
  const end = outcome.refreshes[outcome.refreshes.length - 1].t - 200;
  const captures = outcome.captureMs.filter((capture) => capture >= 1000 && capture < end);
  const at = captures.map((capture) => phaseMs + Math.ceil((capture + 20 - phaseMs) / refresh) * refresh);
  const shown: Array<{ at: number; capture: number }> = [];
  captures.forEach((capture, index) => {
    if (shown.length && shown[shown.length - 1].at === at[index]) shown.pop();
    shown.push({ at: at[index], capture });
  });
  return shown.slice(1).map((frame, k) => Math.abs(frame.at - shown[k].at - (frame.capture - shown[k].capture)));
}

check('sources at 59.94, 60 and 120 fps on 60, 90, 120 and 144 Hz, with jitter and clock drift, lose at most 2 frames in 1,200', () => {
  for (const [name, delivery] of Object.entries(deliveries)) {
    for (const fps of [59.94, 60, 120]) {
      for (const hz of [60, 90, 120, 144]) {
        for (const hostClockPpm of [-200, 0, 200]) {
          const phaseMs = 3.3;
          const outcome = simulate({ fps, hz, phaseMs, delivery, hostClockPpm, seconds: 21, seed: 5 });
          const label = `${name}, ${fps} fps on ${hz} Hz, host clock ${hostClockPpm} ppm`;
          const { lostPer1200, cadence } = evenness(outcome, fps, hz);
          assert.ok(lostPer1200 <= 2, `${label}: ${lostPer1200.toFixed(1)} lost per 1,200`);
          // As even as the rates allow: a 60 fps source on 90 Hz alternates one and two refreshes.
          const ideal = quantile(idealCadence(outcome, hz, phaseMs), 0.95);
          const p95 = quantile(cadence, 0.95);
          assert.ok(p95 <= ideal + 0.5, `${label}: cadence error p95 ${p95.toFixed(2)} ms, ideal ${ideal.toFixed(2)} ms`);
        }
      }
    }
  }
});

check('Wi-Fi holds of up to 20 ms twice a second are covered; longer ones cost frames but never the latency', () => {
  for (const fps of [60, 120]) {
    for (const hz of [60, 120]) {
      const label = `${fps} fps on ${hz} Hz`;
      const covered = simulate({ fps, hz, phaseMs: 3.3, delivery: wifi(20), seconds: 21, seed: 5 });
      const { lostPer1200 } = evenness(covered, fps, hz);
      assert.ok(lostPer1200 <= 2, `${label}, 20 ms holds: ${lostPer1200.toFixed(1)} lost per 1,200`);
      // A 50 ms hold is beyond the delay's bound: a stall, after which the newest frame is shown,
      // and the frames between holds are shown as soon as without them.
      const held = simulate({ fps, hz, phaseMs: 3.3, delivery: wifi(50), seconds: 21, seed: 5 });
      const quiet = simulate({ fps, hz, phaseMs: 3.3, delivery: deliveries.tails, seconds: 21, seed: 5 });
      const median = (o: Outcome) => quantile(latencies(o), 0.5);
      assert.ok(median(held) <= median(quiet) + 0.5, `${label}, 50 ms holds: median latency ${median(held).toFixed(1)} ms against ${median(quiet).toFixed(1)}`);
      assert.ok(held.maxQueue <= 3);
    }
  }
});

check('a newer picture of a step, published late, is shown on that step and the older one passed over', () => {
  // A source that sometimes publishes a step twice: a small change on time, then the step's real
  // picture a few ms later and slower to arrive. Four times a second, so the delay waits for it.
  for (const phase of [0, 3, 6, 9, 12, 15]) {
    const frames: Array<{ capture: number; ready: number }> = [];
    const second: number[] = [];
    for (let tick = 0; tick * (1000 / 60) < 10_000; tick += 1) {
      const capture = tick * (1000 / 60);
      frames.push({ capture, ready: capture + 8 });
      if (tick % 15 === 7) {
        second.push(frames.length);
        frames.push({ capture: capture + 4, ready: capture + 4 + 15 });
      }
    }
    const played = play(frames, { phaseMs: phase });
    const late = second.filter((index) => frames[index].capture >= 2000);
    assert.deepEqual(late.filter((index) => played.presentedAt[index] === undefined), [], `phase ${phase}: second pictures passed over`);
    assert.deepEqual(late.filter((index) => !played.skipped.has(index - 1)), [], `phase ${phase}: first pictures shown`);
    assert.equal(playedRepeats(played, 2000), 0, `phase ${phase}: repeats`);
  }
});

check('a source without a cadence is shown as it comes: no frame moved, passed over or held long', () => {
  for (const seed of [1, 2, 3, 4]) {
    const next = random(seed);
    const frames: Array<{ capture: number; ready: number }> = [];
    for (let capture = 0; capture < 10_000; capture += 20 + next() * 280) frames.push({ capture, ready: capture + 8 + next() * 2 });
    for (const phase of [0, 7, 13]) {
      const played = play(frames, { phaseMs: phase });
      assert.equal(played.skipped.size, 0, `seed ${seed}, phase ${phase}: skips`);
      frames.forEach((frame, index) => {
        const at = played.shownNow[index];
        assert.ok(at !== undefined, `seed ${seed}, phase ${phase}: frame ${index} not shown`);
        // By the second refresh after it was ready (the first, unless it came quicker than most
        // and so right on a refresh): never held for a cadence the source does not have.
        assert.ok(at >= frame.ready && at - frame.ready < 2 * (1000 / 60), `seed ${seed}, phase ${phase}: frame ${index} shown ${(at - frame.ready).toFixed(1)} ms after it was ready`);
      });
    }
  }
});

check('frames are shown in order and never before they were ready, whatever the stream does', () => {
  for (let seed = 1; seed <= 24; seed += 1) {
    const next = random(seed);
    const frames: Array<{ capture: number; ready: number }> = [];
    let lastReady = -Infinity;
    const push = (capture: number, delivery: number) => {
      const ready = Math.max(capture + delivery, lastReady + 0.2);
      lastReady = ready;
      frames.push({ capture, ready });
    };
    for (let tick = 0; tick * (1000 / 60) < 8000; tick += 1) {
      const roll = next();
      const capture = tick * (1000 / 60) + next() * 6;
      if (roll < 0.05) continue; // a step the source left out
      if (roll < 0.12) push(capture + 8 + next() * 12, 8); // published late
      else push(capture, 6 + next() * (roll < 0.2 ? 30 : 4)); // sometimes held up on the way
      if (next() < 0.06) push(frames[frames.length - 1].capture + 2 + next() * 5, 12 + next() * 6); // a second picture
      if (next() < 0.01) lastReady += 60 + next() * 100; // the main thread blocked
    }
    for (const phase of [0, 5, 11]) {
      const played = play(frames, { phaseMs: phase, seconds: 8 });
      for (let i = 1; i < played.order.length; i += 1) {
        assert.ok(played.order[i] > played.order[i - 1], `seed ${seed}, phase ${phase}: frame ${played.order[i]} shown after ${played.order[i - 1]}`);
      }
      played.order.forEach((index) => {
        assert.ok((played.shownNow[index] as number) >= frames[index].ready, `seed ${seed}, phase ${phase}: frame ${index} shown before it was ready`);
      });
      assert.ok(played.maxQueue <= 3, `seed ${seed}, phase ${phase}: ${played.maxQueue} frames queued`);
    }
  }
});

check('after a brief disturbance the delay is back down within about ten seconds', () => {
  for (const phase of [0, 4, 8, 12]) {
    // A third of a second of frames held up 20 ms on the way, from 1 s on.
    const late: Record<number, number> = {};
    for (let index = 60; index < 80; index += 1) late[index] = 20;
    const outcome = simulate({ fps: 60, phaseMs: phase, late, seconds: 14 });
    const steady = simulate({ fps: 60, phaseMs: phase, seconds: 14 });
    const during = max(outcome.refreshes.filter((r) => r.t >= 1000 && r.t < 2000).map((r) => r.addedDelay));
    assert.ok(during > max(steady.refreshes.filter((r) => r.t >= 1000).map((r) => r.addedDelay)) + 5, `phase ${phase}: the delay did not rise (${during} ms)`);
    const window = (o: Outcome) => o.presentedAt
      .map((t, index) => (t !== undefined && t >= 11_800 ? t - o.captureMs[index] : -Infinity));
    assert.ok(max(window(outcome)) <= max(window(steady)) + 0.5, `phase ${phase}: ${max(window(outcome))} ms at 12 s against ${max(window(steady))}`);
    assert.equal(repeats(outcome, 11_800), 0, `phase ${phase}: repeats after the return`);
  }
});

check('a source whose every frame jitters keeps its smoothing', () => {
  for (const phase of [0, 4, 8, 12]) {
    const outcome = simulate({ fps: 60, phaseMs: phase, jitterMs: 8, seconds: 12, seed: phase + 3 });
    const later = outcome.refreshes.filter((r) => r.t >= 2000);
    assert.ok(later.every((r) => r.addedDelay > 0), `phase ${phase}: the delay fell to nothing`);
    assert.ok(repeats(outcome, 2000) <= later.length * 0.01, `phase ${phase}: ${repeats(outcome, 2000)} repeats`);
  }
});

check('filling an isolated gap preserves smoothing when later pictures straddle the callback', () => {
  const offCadence: Record<number, number> = {};
  for (let i = 30; i < 480; i += 15) offCadence[i] = 12;
  // Late frames are ready 20 to 20.5 ms after their intended capture. The
  // following callbacks fall within that range, so some frames just miss.
  for (const phaseMs of [3.2, 3.3, 3.4, 3.43, 3.5]) {
    const played = simulate({ fps: 60, seconds: 8, phaseMs, offCadence, earlyPaint: true, seed: 20 });
    assert.equal(repeats(played, 2000), 0, `phase ${phaseMs}: repeats after warmup`);
    assert.equal(skips(played, 2000), 0, `phase ${phaseMs}: skips after warmup`);
  }
});

check('while a finger is on the device, recurring late frames cost repeats and not latency', () => {
  for (const phase of [0, 5, 10, 16]) {
    // Four frames a second stamped and delivered 12 ms late; a finger down from 4 s to 8 s.
    const offCadence: Record<number, number> = {};
    for (let index = 30; index < 840; index += 15) offCadence[index] = 12;
    const touching = { from: 4000, to: 8000 };
    const outcome = simulate({ fps: 60, phaseMs: phase, offCadence, touching, seconds: 14, seed: phase + 2 });
    const watched = simulate({ fps: 60, phaseMs: phase, offCadence, seconds: 14, seed: phase + 2 });
    const steady = simulate({ fps: 60, phaseMs: phase, seconds: 14, seed: phase + 2 });
    const onTime = (o: Outcome, fromMs: number, toMs: number) => o.presentedAt
      .map((t, index) => (t !== undefined && t >= fromMs && t < toMs && !(index in offCadence) && !(index - 1 in offCadence) ? t - o.captureMs[index] : -Infinity));
    // Watching only, the delay waits for the late frames: none is shown a refresh late.
    assert.equal(repeats(watched, 2000), 0, `phase ${phase}: repeats while only watching`);
    // With the finger down, the frames that are on time are shown as soon as on a steady stream,
    // and each late one costs at most a repeat.
    assert.ok(max(onTime(outcome, 4500, 8000)) <= max(onTime(steady, 4500, 8000)) + 0.5,
      `phase ${phase}: ${max(onTime(outcome, 4500, 8000))} ms with a finger down against ${max(onTime(steady, 4500, 8000))}`);
    assert.ok(max(onTime(watched, 4500, 8000)) > max(onTime(steady, 4500, 8000)) + 5, `phase ${phase}: watching was not smoothed`);
    assert.ok(repeats(outcome, 4500, 8000) <= 14 + 1, `phase ${phase}: ${repeats(outcome, 4500, 8000)} repeats with a finger down`);
    // A second after the finger lifts the smoothing is back.
    assert.equal(repeats(outcome, 9500), 0, `phase ${phase}: repeats after the finger lifted`);
    assert.equal(skips(outcome, 9500), 0, `phase ${phase}: skips after the finger lifted`);
  }
});

check('the simulator input limit smooths repeated late updates without holding isolated ones', () => {
  const touching = { from: 0, to: 10_000 };
  const offCadence: Record<number, number> = {};
  // About seven late updates per second, followed by several seconds on time.
  for (let i = 30; i < 360; i += 8) offCadence[i] = 12;
  const options = { fps: 60, phaseMs: 12, offCadence };
  const normal = simulate({ ...options, touching });
  const limited = simulate({ ...options, touching: { ...touching, lateLimit: 5 } });
  assert.ok(repeats(normal, 2000, 5900) > 20);
  assert.equal(repeats(limited, 2000, 5900), 0);
  assert.equal(skips(limited, 2000, 5900), 0);
  assert.deepEqual(limited.presentedAt.slice(510), normal.presentedAt.slice(510));
});

/**
 * A second of motion at 60 fps, `still` ms without any, twenty times over: the moving frames'
 * median capture-to-refresh time, averaged over twenty such runs, as it depends on where the
 * refreshes fall. With `sharpened`, the host sends the still picture again 150 ms
 * after the motion and every 100 ms from then on, each arriving `lateMs` later than a moving frame.
 */
function stopAndGo(still: number, sharpened: boolean, lateMs = 0): { median: number; shown: number } {
  const runs = Array.from({ length: 20 }, (_, seed) => stopAndGoRun(still, sharpened, lateMs, seed + 1));
  const mean = (values: number[]) => values.reduce((sum, value) => sum + value, 0) / values.length;
  return { median: mean(runs.map((run) => run.median)), shown: mean(runs.map((run) => run.shown)) };
}

function stopAndGoRun(still: number, sharpened: boolean, lateMs: number, seed: number): { median: number; shown: number } {
  const next = random(seed);
  const presenter = new Presenter<number>();
  const interval = 1000 / 60;
  const frames: Array<{ capture: number; ready: number; moving: boolean }> = [];
  let start = 0;
  for (let cycle = 0; cycle < 20; cycle += 1) {
    for (let index = 0; index < 60; index += 1) {
      const capture = start + index * interval;
      frames.push({ capture, ready: capture + 9 + next() * 3, moving: true });
    }
    const stop = start + 59 * interval;
    for (let after = 150; sharpened && after < Math.min(still - 5, 900); after += 100) {
      frames.push({ capture: stop + after, ready: stop + after + 9 + next() * 3 + lateMs, moving: false });
    }
    start = stop + still + next() * interval;
  }
  frames.sort((a, b) => a.ready - b.ready);
  const latencies: number[] = [];
  let arrived = 0;
  for (let t = 3; t < start; t += interval) {
    for (; arrived < frames.length && frames[arrived].ready <= t; arrived += 1) {
      presenter.add(frames[arrived].capture * 1000, arrived, frames[arrived].ready);
    }
    const shown = presenter.refresh(t).show;
    if (shown && frames[shown.value].moving) latencies.push(t - frames[shown.value].capture);
  }
  latencies.sort((a, b) => a - b);
  return { median: latencies[latencies.length >> 1], shown: latencies.length };
}

check('a still picture sent again to sharpen it does not delay the motion after it', () => {
  for (const still of [300, 500, 700, 1500]) {
    const plain = stopAndGo(still, false);
    for (const lateMs of [0, 10, 40]) {
      const sharpened = stopAndGo(still, true, lateMs);
      assert.ok(sharpened.median <= plain.median + 1, `still ${still} ms, late ${lateMs} ms: ${sharpened.median} ms against ${plain.median}`);
      assert.ok(sharpened.shown >= 1190, `${sharpened.shown} of 1200 moving frames shown`);
    }
  }
});

/** A still screen tapped `taps` times: each answer is one picture, sent again to sharpen it. */
function tappedAtRest(taps: number, { touched, early }: { touched: boolean; early: boolean }): number[] {
  const presenter = new Presenter<number>();
  presenter.refresh(-14);
  const next = random(taps);
  const pictures: Array<{ made: number; ready: number; tap: boolean }> = [];
  let at = 100;
  for (let tap = 0; tap < taps; tap += 1) {
    const interval = 700 + next() * 500;
    for (let after = 0; after < Math.min(interval - 100, 850); after += after ? 100 : 150) {
      // A picture with more detail takes longer to encode and send than the answer.
      const made = at + after + next();
      pictures.push({ made, ready: made + (after ? 12 + next() * 14 : 7 + next()), tap: after === 0 });
    }
    at += interval;
  }
  const waits: number[] = [];
  let added = 0;
  const drawn = (index: number, now: number) => {
    if (pictures[index].tap) waits.push(now - pictures[index].ready);
  };
  for (let refresh = 3; added < pictures.length; refresh += 1000 / 60) {
    for (; added < pictures.length && pictures[added].ready < refresh; added += 1) {
      const { made, ready, tap } = pictures[added];
      if (touched && tap) presenter.interacted(made - 40, 5);
      presenter.add(made * 1000, added, ready, simulator);
      const painted = early && presenter.earlyDelayMs(ready) === 0 ? presenter.takeEarly(ready) : null;
      if (painted) drawn(painted.show.value, ready);
    }
    // The loop stops when nothing has come for a while, and starts again with a picture.
    if (!presenter.wantsRefresh(refresh)) continue;
    const show = presenter.refresh(refresh, refresh + 0.3).show;
    if (show) drawn(show.value, refresh);
  }
  return waits;
}

check('the pictures that sharpen a still screen do not delay the answers to taps on it', () => {
  for (const touched of [true, false]) {
    const waits = tappedAtRest(60, { touched, early: false });
    assert.equal(waits.length, 60);
    assert.ok(max(waits) <= 1000 / 60 + 0.5, `an answer waited ${max(waits)} ms for its refresh`);
  }
});

check('the first pictures after a rest are painted at once while the person touches the device', () => {
  const waits = tappedAtRest(60, { touched: true, early: true });
  assert.equal(waits.length, 60);
  assert.equal(max(waits), 0);
  // Nobody waits for the others: they keep to the refreshes.
  assert.ok(mean(tappedAtRest(60, { touched: false, early: true })) > 5);
});

check('before a stream has a rhythm, the newest picture replaces the one painted during a gesture', () => {
  const presenter = new Presenter<number>();
  presenter.refresh(0);
  presenter.interacted(1000, 5);
  // The loop has long stopped.
  presenter.add(1_003_000, 0, 1010, simulator);
  assert.equal(presenter.takeEarly(1010)?.show.value, 0);
  presenter.add(1_008_000, 1, 1014, simulator);
  assert.equal(presenter.earlyDelayMs(1014), 0);
  assert.equal(presenter.takeEarly(1014)?.show.value, 1);
  assert.equal(presenter.refresh(1016).show, null);
  // Not right after a refresh that showed one, whose picture is still on its way.
  presenter.add(1_019_700, 2, 1020, simulator);
  assert.ok(presenter.earlyDelayMs(1020)! > 0);
  assert.equal(presenter.takeEarly(1020), null);
  presenter.add(1_036_000, 3, 1028, simulator);
  const early = presenter.takeEarly(1028);
  assert.equal(early?.show.value, 3);
  assert.deepEqual(early?.skipped.map((frame) => frame.value), [2]);
});

check('a stream that slows to ten frames a second is soon taken at its own cadence', () => {
  const presenter = new Presenter<number>();
  const next = random(3);
  let capture = 0;
  const shownAt: number[] = [];
  let refresh = 3;
  const deliver = (ready: number, record: boolean) => {
    for (; refresh < ready; refresh += 1000 / 60) if (presenter.refresh(refresh).show && record) shownAt.push(refresh);
    presenter.add(capture * 1000, 0, ready);
  };
  for (let index = 0; index < 120; index += 1, capture += 1000 / 60) deliver(capture + 9, false);
  // Delivered up to 12 ms unevenly: only a delay learned on this cadence evens it out.
  for (let index = 0; index < 100; index += 1, capture += 100) deliver(capture + 9 + next() * 12, index >= 60);
  const gaps = shownAt.slice(1).map((at, index) => at - shownAt[index]);
  assert.ok(gaps.filter((gap) => Math.abs(gap - 100) > 1).length <= 1, `gaps ${gaps.map(Math.round).join(' ')}`);
});

check('a finger on the device changes nothing for a steady stream', () => {
  for (const phase of [0, 4, 8, 12]) {
    const touching = { from: 2000, to: 6000 };
    const outcome = simulate({ fps: 60, phaseMs: phase, touching, seconds: 8, seed: phase + 5 });
    const steady = simulate({ fps: 60, phaseMs: phase, seconds: 8, seed: phase + 5 });
    assert.equal(repeats(outcome), repeats(steady), `phase ${phase}: repeats`);
    assert.equal(skips(outcome), skips(steady), `phase ${phase}: skips`);
    assert.ok(Math.abs(max(latencies(outcome)) - max(latencies(steady))) < 0.5, `phase ${phase}: latency`);
  }
});

check('pictures that waited while the page did not refresh for seconds are not left waiting', () => {
  for (const [waiting, pauseMs] of [[1, 3000], [2, 3000], [1, 60_000], [3, 60_000]]) {
    const presenter = new Presenter<number>();
    // The host's clock is far from the page's: only what came lately says how the two relate.
    const captureUs = (index: number) => 100_000_000_000 + Math.round((index * 1_000_000) / 60);
    presenter.add(captureUs(0), 0, 0);
    assert.equal(presenter.refresh(1).show?.value, 0);
    for (let index = 1; index <= waiting; index += 1) presenter.add(captureUs(index), index, 17 + index);
    const back = 20 + pauseMs;
    assert.equal(presenter.earlyDelayMs(back), null);
    const { show, skipped } = presenter.refresh(back);
    assert.equal(show?.value, waiting, `${waiting} waiting for ${pauseMs} ms: the newest is shown`);
    assert.deepEqual(skipped.map(({ value }) => value), Array.from({ length: waiting - 1 }, (_, index) => index + 1));
    assert.equal(presenter.wantsRefresh(back + 5000), false);
    // And the stream goes on from there.
    presenter.add(captureUs(0) + (back + 40) * 1000, 9, back + 45);
    assert.equal([back + 50, back + 67, back + 84].map((at) => presenter.refresh(at).show?.value).find(Boolean), 9);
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
