import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FOLD_SEND_INTERVAL_MS, FoldSender } from '../../Web/src/lib/foldSender.ts';

/** A sender over a clock and timers the test moves, with answers the test gives. */
function harness() {
  let nowMs = 1000;
  const timers: { at: number; run: () => void }[] = [];
  const sent: { degrees: number; answer: () => void; refuse: (error: Error) => void }[] = [];
  const failures: { degrees: number; message: string }[] = [];
  let idles = 0;
  const sender = new FoldSender<number>({
    send: (degrees) => new Promise<void>((resolve, reject) => {
      sent.push({ degrees, answer: resolve, refuse: reject });
    }),
    failed: (degrees, error) => failures.push({ degrees, message: (error as Error).message }),
    idle: () => { idles += 1; },
    now: () => nowMs,
    setTimer: (run, ms) => {
      const timer = { at: nowMs + ms, run };
      timers.push(timer);
      return timer;
    },
    clearTimer: (timer) => {
      const index = timers.indexOf(timer as (typeof timers)[number]);
      if (index >= 0) timers.splice(index, 1);
    },
  });
  /** Moves the clock on, running the timers that come due. */
  function advance(ms: number) {
    const end = nowMs + ms;
    for (;;) {
      const due = timers.filter((timer) => timer.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      timers.splice(timers.indexOf(due), 1);
      nowMs = due.at;
      due.run();
    }
    nowMs = end;
  }
  const settle = () => new Promise((resolve) => setImmediate(resolve));
  return { sender, sent, failures, advance, settle, idles: () => idles, timers };
}

test('a dragged slider is sent on while the device still folds, the newest angle each interval', async () => {
  const { sender, sent, advance, settle, idles } = harness();
  sender.request(10);
  assert.deepEqual(sent.map((fold) => fold.degrees), [10]);

  // Moves faster than the pace: only the newest of them goes out, and without any answer yet.
  advance(10);
  sender.request(20);
  advance(10);
  sender.request(30);
  assert.deepEqual(sent.map((fold) => fold.degrees), [10]);
  assert.equal(sender.queued, 30);
  advance(FOLD_SEND_INTERVAL_MS);
  assert.deepEqual(sent.map((fold) => fold.degrees), [10, 30]);

  advance(FOLD_SEND_INTERVAL_MS);
  sender.request(45);
  assert.deepEqual(sent.map((fold) => fold.degrees), [10, 30, 45]);

  // Idle only once the last answer is in.
  sent[0].answer();
  sent[1].answer();
  await settle();
  assert.equal(idles(), 0);
  sent[2].answer();
  await settle();
  assert.equal(idles(), 1);
});

test('the angle where the drag stops is sent even when it came right after another', async () => {
  const { sender, sent, advance, settle, idles } = harness();
  sender.request(90);
  sent[0].answer();
  await settle();
  assert.equal(idles(), 1);
  advance(1);
  sender.request(120);
  assert.deepEqual(sent.map((fold) => fold.degrees), [90]);
  advance(FOLD_SEND_INTERVAL_MS);
  assert.deepEqual(sent.map((fold) => fold.degrees), [90, 120]);
  sent[1].answer();
  await settle();
  assert.equal(idles(), 2);
});

test('a refused fold is reported and does not hold back the next', async () => {
  const { sender, sent, failures, advance, settle, idles } = harness();
  sender.request(50);
  advance(FOLD_SEND_INTERVAL_MS);
  sender.request(60);
  sent[0].refuse(new Error('The hinge is read-only.'));
  await settle();
  assert.deepEqual(failures, [{ degrees: 50, message: 'The hinge is read-only.' }]);
  assert.equal(idles(), 0);
  sent[1].answer();
  await settle();
  assert.equal(idles(), 1);
});

test('cancelling drops the fold not yet sent', async () => {
  const { sender, sent, advance, settle, idles, timers } = harness();
  sender.request(10);
  advance(5);
  sender.request(20);
  sender.cancel();
  assert.equal(timers.length, 0);
  advance(FOLD_SEND_INTERVAL_MS * 2);
  assert.deepEqual(sent.map((fold) => fold.degrees), [10]);
  assert.equal(idles(), 0);
  sent[0].answer();
  await settle();
  assert.equal(idles(), 1);
});
