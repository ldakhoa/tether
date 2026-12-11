import assert from 'node:assert/strict';
import { test } from 'node:test';
import { SHELL_BUFFER_REFRESHES, SHELL_MAX_LATENCY_MS, ShellClock } from '../../Web/src/lib/shellClock.ts';
import type { TimedShell } from '../../Web/src/lib/shellClock.ts';

const STEP_US = 1_000_000 / 60;

interface Sent {
  /** Host step number; the presentation time is `step * STEP_US` after the motion's origin. */
  step: number;
  /** When the page has it decoded, in page ms. */
  readyMs: number;
  settled?: boolean;
  untimed?: boolean;
}

/**
 * Plays `sent` through a clock at refreshes every `refreshMs` from `startMs`, the way
 * `Foldable3DCanvas` does, and returns for each refresh the step it showed (or null before any).
 */
function play(sent: readonly Sent[], refreshMs: number, startMs: number, endMs: number): {
  shown: (number | null)[];
  takes: number[];
  dropped: number[];
} {
  const clock = new ShellClock();
  const queue: (TimedShell & { step: number })[] = [];
  let next = 0;
  let current: number | null = null;
  const shown: (number | null)[] = [];
  const takes: number[] = [];
  const dropped: number[] = [];
  for (let t = startMs; t <= endMs; t += refreshMs) {
    while (next < sent.length && sent[next].readyMs <= t) {
      const s = sent[next];
      queue.push({
        step: s.step,
        settled: Boolean(s.settled),
        ready: true,
        presentationUs: s.untimed ? undefined : 50_000_000 + s.step * STEP_US,
      });
      next += 1;
    }
    const take = clock.pick(queue, t);
    takes.push(take);
    if (take > 0) {
      const taken = queue.splice(0, take);
      current = taken[taken.length - 1].step;
      dropped.push(...taken.slice(0, -1).map((s) => s.step));
    }
    shown.push(current);
  }
  return { shown, takes, dropped };
}

/** A fold of `count` moving steps and a settled frame, ready at `readyMs(step)`. */
function fold(count: number, readyMs: (step: number) => number): Sent[] {
  const sent: Sent[] = [];
  for (let step = 1; step <= count; step += 1) sent.push({ step, readyMs: readyMs(step) });
  sent.push({ step: count + 1, readyMs: readyMs(count + 1), settled: true });
  return sent;
}

/** Steps shown from the first moving shell on, one entry per refresh. */
function motion(shown: readonly (number | null)[]): number[] {
  return shown.filter((s): s is number => s !== null);
}

test('on a 60 Hz page each refresh shows the next step, however unevenly the shells arrive', () => {
  // Shells arrive 18 to 21 ms apart after a fast start, as the host renders a short lead ahead.
  const jitter = [0, 3, 7, 1, 9, 4, 11, 2, 6, 10];
  const sent = fold(60, (step) => 100 + Math.max(0, (step - 3) * 16.667) + jitter[step % jitter.length]);
  const { shown, dropped } = play(sent, 1000 / 60, 100, 1400);
  // The first shells are ready at the second refresh, and the first is shown the buffer later.
  assert.equal(shown.findIndex((s) => s !== null), 1 + SHELL_BUFFER_REFRESHES);
  // Then one new step per refresh to the settled frame.
  const moving = motion(shown);
  assert.equal(moving[0], 1);
  const end = moving.indexOf(61);
  assert.ok(end > 0);
  for (let i = 1; i <= end; i += 1) assert.equal(moving[i] - moving[i - 1], 1, `refresh ${i}: ${moving.slice(0, end + 1)}`);
  assert.deepEqual(dropped, []);
});

test('a 30 Hz page shows the newest due shell and drops the one before it', () => {
  const sent = fold(30, (step) => 100 + step * 16.667 - 40);
  const { takes, dropped, shown } = play(sent, 1000 / 30, 100, 1400);
  const moving = takes.slice(takes.indexOf(1) + SHELL_BUFFER_REFRESHES + 1).filter((t) => t > 0);
  assert.ok(moving.length > 10);
  // Once the page has measured its refresh interval, which takes a few refreshes.
  assert.ok(moving.slice(3, -1).every((t) => t === 2), `${moving}`);
  assert.ok(dropped.length >= 10);
  assert.equal(shown[shown.length - 1], 31);
});

test('a 120 Hz page holds each shell for two refreshes', () => {
  const sent = fold(30, (step) => 100 + step * 16.667 - 40);
  const { shown } = play(sent, 1000 / 120, 100, 1000);
  const steps = motion(shown);
  const from = steps.indexOf(2);
  const to = steps.indexOf(31);
  const counts = new Map<number, number>();
  for (const step of steps.slice(from, to)) counts.set(step, (counts.get(step) ?? 0) + 1);
  assert.ok([...counts.values()].every((n) => n === 2), JSON.stringify([...counts]));
});

test('after the host stalls the page plays on from the late shell, never backwards or at double speed', () => {
  // Steps 1 to 12 come on time, then the host stalls for 80 ms and renders the missed steps as fast
  // as it can before it catches up with its lead.
  const onTime = (step: number) => 100 + step * 16.667 - 40;
  const stallEnd = onTime(13) + 80;
  const sent = fold(60, (step) => step <= 12 ? onTime(step) : Math.max(onTime(step), stallEnd + (step - 13) * 6));
  const { shown, takes, dropped } = play(sent, 1000 / 60, 100, 1800);
  const steps = motion(shown);
  for (let i = 1; i < steps.length; i += 1) {
    assert.ok(steps[i] >= steps[i - 1], 'never backwards');
    assert.ok(steps[i] - steps[i - 1] <= 1, `no catching up at double speed: ${steps.slice(i - 3, i + 3)}`);
  }
  assert.ok(takes.every((t) => t <= 1));
  assert.deepEqual(dropped, []);
  // The stall shows as one held shell, and the rest of the fold plays out.
  assert.equal(steps[steps.length - 1], 61);
});

test('a stalled page skips to the shell that is due', () => {
  const sent = fold(40, (step) => 100 + step * 16.667 - 40);
  const clock = new ShellClock();
  const queue = sent.map((s) => ({ settled: Boolean(s.settled), ready: true, presentationUs: s.step * STEP_US }));
  assert.equal(clock.pick(queue.slice(0, 1), 100), 0); // anchors two refreshes ahead
  assert.equal(clock.pick(queue.slice(0, 2), 116.7), 0);
  assert.equal(clock.pick(queue.slice(0, 3), 133.3), 1);
  // The page's main thread was busy for 100 ms: the six steps due meanwhile go at once.
  assert.equal(clock.pick(queue.slice(1), 233.3), 6);
});

test('a page busy as the motion starts drops the shells already late instead of playing late', () => {
  // The host stamps step s at 100 + s × 16.7 ms on the page's clock and sends it 40 ms early.
  const hostToPageMs = (hostUs: number) => 100 + hostUs / 1000;
  const onTime = (step: number) => 100 + step * 16.667 - 40;
  const sent = fold(40, onTime);
  function playFrom(firstRefreshMs: number) {
    const clock = new ShellClock();
    clock.hostToPageMs = hostToPageMs;
    const queue: (TimedShell & { step: number })[] = [];
    let next = 0;
    const shown: number[] = [];
    const dropped: number[] = [];
    let deepest = 0;
    for (let t = firstRefreshMs; t < 1200; t += 1000 / 60) {
      while (next < sent.length && onTime(sent[next].step) <= t) {
        const s = sent[next];
        queue.push({ step: s.step, settled: Boolean(s.settled), ready: true, presentationUs: s.step * STEP_US });
        next += 1;
      }
      const take = clock.pick(queue, t);
      if (take > 0) {
        const taken = queue.splice(0, take);
        shown.push(taken[taken.length - 1].step);
        dropped.push(...taken.slice(0, -1).map((s) => s.step));
      }
      if (shown.length > 0) deepest = Math.max(deepest, queue.length);
    }
    for (let i = 1; i < shown.length; i += 1) assert.equal(shown[i] - shown[i - 1], 1, `${shown}`);
    assert.equal(shown[shown.length - 1], 41);
    return { shown, dropped, deepest };
  }

  // A page that is free plays every step a couple of refreshes behind the first arrival.
  const free = playFrom(80);
  assert.equal(free.shown[0], 1);
  assert.deepEqual(free.dropped, []);

  // A page busy until 300 ms finds fourteen shells waiting. Step 1 is due at most the bound after
  // its stamp, so the steps due by then go in one jump and the rest of the motion plays on time.
  const busy = playFrom(300);
  const firstDueMs = hostToPageMs(STEP_US) + SHELL_MAX_LATENCY_MS;
  const due = 1 + Math.floor((300 + 1000 / 120 - firstDueMs) / 16.667);
  assert.ok(due > 3);
  assert.equal(busy.shown[0], due);
  assert.deepEqual(busy.dropped, Array.from({ length: due - 1 }, (_, i) => i + 1));
  assert.ok(busy.deepest <= Math.ceil((SHELL_MAX_LATENCY_MS + 40) / 16.667), `${busy.deepest} waiting`);
});

test('a settled shell at rest shows at once, and shells without a time play on arrival', () => {
  const clock = new ShellClock();
  assert.equal(clock.pick([{ settled: true, ready: true, presentationUs: 1_000 }], 10), 1);
  assert.equal(clock.anchored, false);
  assert.equal(clock.pick([{ settled: false, ready: false, presentationUs: 2_000 }], 26), 0);
  const untimed = [{ settled: false, ready: true }, { settled: false, ready: true }];
  assert.equal(clock.pick(untimed, 42), 1);
  assert.equal(clock.pick(untimed.slice(1), 58), 1);
  assert.equal(clock.anchored, false);
  // A moving shell anchors; the settled one that follows ends the anchoring when it is shown.
  const motion = [
    { settled: false, ready: true, presentationUs: 5_000_000 },
    { settled: true, ready: true, presentationUs: 5_016_667 },
  ];
  assert.equal(clock.pick(motion, 100), 0);
  assert.equal(clock.anchored, true);
  assert.equal(clock.pick(motion, 116.7), 0);
  assert.equal(clock.pick(motion, 133.3), 1);
  assert.equal(clock.pick(motion.slice(1), 150), 1);
  assert.equal(clock.anchored, false);
});
