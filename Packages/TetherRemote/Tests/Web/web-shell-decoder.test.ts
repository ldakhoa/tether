import assert from 'node:assert/strict';
import { test } from 'node:test';
import { AFTER_BUSY_PAGE_MS, FIRST_SHELL_RUNS, QUIET_AFTER_MS, ShellDecoder } from '../../Web/src/lib/shellDecoder.ts';
import type { DecodeReply, DecodeRequest, DecoderTiming, DecoderWorker } from '../../Web/src/lib/shellDecoder.ts';
import type { ShellPixels } from '../../Web/src/lib/shellPng.ts';

/** A worker that keeps what it is sent until the test answers it. */
class FakeWorker implements DecoderWorker {
  onmessage: ((event: MessageEvent<DecodeReply>) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  received: DecodeRequest[] = [];
  terminated = false;

  postMessage(message: DecodeRequest): void {
    this.received.push(message);
  }

  terminate(): void {
    this.terminated = true;
  }

  reply(reply: DecodeReply): void {
    this.onmessage?.({ data: reply } as MessageEvent<DecodeReply>);
  }

  /** Answers every request with a picture one pixel wide, then forgets them all. */
  finishAll(): void {
    for (let index = 0; index < this.received.length; index += 1) this.finish(index, 1);
    this.received = [];
  }

  /** Answers the request at `index` with a picture `width` wide and one pixel high. */
  finish(index: number, width: number): void {
    const { id } = this.received[index];
    // A worker's buffer may be longer than the picture: the pixels are its first `length` bytes.
    const buffer = new ArrayBuffer(width * 4 + 5);
    new Uint8Array(buffer).fill(width);
    this.reply({ id, width, height: 1, buffer, length: width * 4 });
  }
}

/** A clock the test moves, with the timers set on it. */
class FakeTiming implements DecoderTiming {
  ms = 1000;
  #timers: { at: number; run: () => void }[] = [];

  now(): number {
    return this.ms;
  }

  after(ms: number, run: () => void): () => void {
    const timer = { at: this.ms + ms, run };
    this.#timers.push(timer);
    return () => {
      this.#timers = this.#timers.filter((other) => other !== timer);
    };
  }

  /** Runs the timer due first, if one is due; false when none is. */
  runNext(): boolean {
    const due = this.#timers.filter((timer) => timer.at <= this.ms).sort((a, b) => a.at - b.at)[0];
    if (!due) return false;
    this.#timers = this.#timers.filter((timer) => timer !== due);
    due.run();
    return true;
  }

  /** Lets `ms` pass, running each timer as it comes due. */
  advance(ms: number): void {
    const end = this.ms + ms;
    for (;;) {
      const next = this.#timers.filter((timer) => timer.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!next) break;
      this.ms = Math.max(this.ms, next.at);
      this.runNext();
    }
    this.ms = end;
  }

  /** Lets `ms` pass with the page too busy to run anything. */
  stall(ms: number): void {
    this.ms += ms;
  }
}

/** The page's own decoding, which keeps what it is asked for until the test finishes it. */
class FakePage {
  asked: { png: Uint8Array<ArrayBuffer>; resolve: (pixels: ShellPixels) => void; reject: (error: Error) => void }[] = [];

  decode = (png: Uint8Array<ArrayBuffer>): Promise<ShellPixels> =>
    new Promise((resolve, reject) => {
      this.asked.push({ png, resolve, reject });
    });

  /** Finishes the request at `index` with a picture `width` wide and one pixel high. */
  finish(index: number, width: number): void {
    this.asked[index].resolve({ width, height: 1, pixels: new Uint8Array(width * 4).fill(width) });
  }
}

/** Lets what was promised so far happen. */
function settle(): Promise<void> {
  return new Promise((resolve) => {
    setImmediate(resolve);
  });
}

/**
 * A decoder over fake workers. Unless `fresh`, its first shell is already decoded, repeats and
 * all, so the test starts with idle workers that have received nothing.
 */
function decoder({ fresh = false } = {}): { shells: ShellDecoder; workers: FakeWorker[]; timing: FakeTiming; page: FakePage } {
  const workers: FakeWorker[] = [];
  const timing = new FakeTiming();
  const page = new FakePage();
  const shells = ShellDecoder.create(
    () => {
      const worker = new FakeWorker();
      workers.push(worker);
      return worker;
    },
    timing,
    page.decode,
  );
  assert.ok(shells);
  if (!fresh) {
    void shells.decode(PNG);
    for (const worker of workers) worker.finishAll();
  }
  return { shells, workers, timing, page };
}

function counts(workers: FakeWorker[]): number[] {
  return workers.map((worker) => worker.received.length);
}

const PNG = new Uint8Array([1, 2, 3]);
/** Long enough for a worker that does not answer to be taken for quiet. */
const NOTICED_MS = QUIET_AFTER_MS + 1;

test('a shell goes to a worker and comes back as its pixels', async () => {
  const { shells, workers, page } = decoder();
  assert.equal(workers.length, 2);
  const decoding = shells.decode(PNG);
  assert.deepEqual(counts(workers), [1, 0]);
  assert.equal(workers[0].received[0].png, PNG);
  workers[0].finish(0, 3);
  const pixels = await decoding;
  assert.equal(pixels.width, 3);
  assert.equal(pixels.height, 1);
  assert.deepEqual([...pixels.pixels], new Array(12).fill(3));
  assert.equal(page.asked.length, 0);
});

test('every worker decodes the first shell several times, and one answer is the shell', async () => {
  const { shells, workers, timing, page } = decoder({ fresh: true });
  const decoding = shells.decode(PNG);
  assert.deepEqual(counts(workers), [FIRST_SHELL_RUNS, FIRST_SHELL_RUNS]);
  const requests = workers.flatMap((worker) => worker.received);
  assert.ok(requests.every((request) => request.png === PNG));
  assert.equal(new Set(requests.map((request) => request.id)).size, requests.length);
  // The answers to the repeats come to nothing, whatever their order.
  let decoded = false;
  void decoding.then(() => {
    decoded = true;
  });
  workers[1].finish(0, 9);
  workers[0].finish(2, 9);
  workers[0].finish(1, 9);
  await settle();
  assert.equal(decoded, false);
  workers[0].finish(0, 3);
  assert.equal((await decoding).width, 3);
  workers[1].finish(1, 9);
  workers[1].finish(2, 9);
  timing.advance(500);
  await settle();
  assert.deepEqual(counts(workers), [FIRST_SHELL_RUNS, FIRST_SHELL_RUNS]);
  assert.equal(page.asked.length, 0);
  // Only the first shell is repeated.
  void shells.decode(PNG);
  assert.deepEqual(counts(workers), [FIRST_SHELL_RUNS + 1, FIRST_SHELL_RUNS]);
});

test('the page decodes the first shell itself when the workers are slow to start', async () => {
  const { shells, workers, timing, page } = decoder({ fresh: true });
  const decoding = shells.decode(PNG);
  timing.advance(NOTICED_MS);
  await settle();
  // Once, not for each repeat.
  assert.equal(page.asked.length, 1);
  page.finish(0, 4);
  assert.equal((await decoding).width, 4);
  // The workers have started: they answer what they were sent and take the next shell.
  for (const worker of workers) worker.finishAll();
  const next = shells.decode(PNG);
  assert.deepEqual(counts(workers), [1, 0]);
  workers[0].finish(0, 5);
  assert.equal((await next).width, 5);
  assert.equal(page.asked.length, 1);
});

test('shells are shared between the workers, the idle one first', async () => {
  const { shells, workers } = decoder();
  const first = shells.decode(PNG);
  const second = shells.decode(PNG);
  assert.deepEqual(counts(workers), [1, 1]);
  const third = shells.decode(PNG);
  assert.deepEqual(counts(workers), [2, 1]);
  workers[0].finish(0, 1);
  workers[0].finish(1, 3);
  await Promise.all([first, third]);
  // The first worker is idle now and the second still has one.
  const fourth = shells.decode(PNG);
  assert.deepEqual(counts(workers), [3, 1]);
  workers[1].finish(0, 2);
  workers[0].finish(2, 4);
  assert.deepEqual((await Promise.all([first, second, third, fourth])).map((pixels) => pixels.width), [1, 2, 3, 4]);
});

test('shells that finish out of order each get their own pixels', async () => {
  const { shells, workers } = decoder();
  const first = shells.decode(PNG);
  const second = shells.decode(PNG);
  workers[1].finish(0, 7);
  assert.equal((await second).width, 7);
  workers[0].finish(0, 5);
  assert.equal((await first).width, 5);
});

test('a shell the worker cannot decode is refused and the rest go on', async () => {
  const { shells, workers } = decoder();
  const bad = shells.decode(PNG);
  const good = shells.decode(PNG);
  workers[0].reply({ id: workers[0].received[0].id, error: 'PNG is not plain 8-bit RGBA' });
  await assert.rejects(bad, /not plain 8-bit RGBA/);
  assert.equal(shells.usable, true);
  workers[1].finish(0, 2);
  assert.equal((await good).width, 2);
  // The refused shell no longer counts against its worker.
  void shells.decode(PNG);
  assert.deepEqual(counts(workers), [2, 1]);
});

test('an answer nobody waits for is ignored', async () => {
  const { shells, workers } = decoder();
  const decoding = shells.decode(PNG);
  workers[0].finish(0, 1);
  workers[0].finish(0, 9);
  workers[1].reply({ id: 4242, error: 'stray' });
  assert.equal((await decoding).width, 1);
  assert.equal(shells.usable, true);
});

test('the page decodes what a quiet worker owes', async () => {
  const { shells, workers, timing, page } = decoder();
  const png = new Uint8Array([7, 7]);
  const decoding = shells.decode(png);
  timing.advance(QUIET_AFTER_MS - 1);
  await settle();
  assert.equal(page.asked.length, 0, 'not before the worker has had its time');
  timing.advance(2);
  await settle();
  assert.equal(page.asked.length, 1);
  assert.equal(page.asked[0].png, png);
  page.finish(0, 6);
  assert.equal((await decoding).width, 6);
  // The worker answers at last: too late to matter.
  workers[0].finish(0, 9);
  timing.advance(500);
  await settle();
  assert.equal(shells.usable, true);
  assert.equal(page.asked.length, 1);
  assert.deepEqual(counts(workers), [1, 0]);
});

test('the answer of a worker taken for quiet still counts when it comes first', async () => {
  const { shells, workers, timing, page } = decoder();
  const decoding = shells.decode(PNG);
  timing.advance(NOTICED_MS);
  await settle();
  assert.equal(page.asked.length, 1);
  workers[0].finish(0, 3);
  assert.equal((await decoding).width, 3);
  page.finish(0, 9);
  await settle();
  assert.equal(shells.usable, true);
});

test('a quiet worker gets no shells until it answers again', async () => {
  const { shells, workers, timing, page } = decoder();
  const stuck = shells.decode(PNG);
  timing.advance(NOTICED_MS);
  await settle();
  page.finish(0, 1);
  await stuck;
  const second = shells.decode(PNG);
  const third = shells.decode(PNG);
  assert.deepEqual(counts(workers), [1, 2], 'both to the worker that answers, though it has more to do');
  workers[1].finish(0, 2);
  workers[1].finish(1, 3);
  assert.deepEqual([(await second).width, (await third).width], [2, 3]);
  workers[0].finish(0, 9);
  void shells.decode(PNG);
  assert.deepEqual(counts(workers), [2, 2]);
  assert.equal(page.asked.length, 1);
});

test('while every worker is quiet the page decodes each shell as it comes, one at a time', async () => {
  const { shells, workers, timing, page } = decoder();
  const first = shells.decode(PNG);
  const second = shells.decode(PNG);
  timing.advance(NOTICED_MS);
  await settle();
  // Both workers are quiet now. The page takes their shells in the order they came.
  assert.equal(page.asked.length, 1);
  const third = shells.decode(new Uint8Array([3]));
  assert.deepEqual(counts(workers), [1, 1], 'not sent to a worker');
  page.finish(0, 1);
  assert.equal((await first).width, 1);
  await settle();
  assert.equal(page.asked.length, 2);
  page.finish(1, 2);
  assert.equal((await second).width, 2);
  await settle();
  assert.equal(page.asked.length, 3);
  assert.deepEqual([...page.asked[2].png], [3]);
  page.finish(2, 3);
  assert.equal((await third).width, 3);
  // A worker answers again, and the next shell is its to decode.
  workers[1].finish(0, 9);
  void shells.decode(PNG);
  assert.deepEqual(counts(workers), [1, 2]);
  await settle();
  assert.equal(page.asked.length, 3);
});

test('a shell its worker answers while it waits its turn on the page is not decoded there', async () => {
  const { shells, workers, timing, page } = decoder();
  const first = shells.decode(PNG);
  const second = shells.decode(PNG);
  timing.advance(NOTICED_MS);
  await settle();
  assert.equal(page.asked.length, 1);
  workers[1].finish(0, 2);
  assert.equal((await second).width, 2);
  page.finish(0, 1);
  assert.equal((await first).width, 1);
  await settle();
  assert.equal(page.asked.length, 1);
});

test('a worker working through its shells is not quiet', async () => {
  const { shells, workers, timing, page } = decoder();
  void shells.decode(PNG);
  void shells.decode(PNG);
  void shells.decode(PNG);
  assert.deepEqual(counts(workers), [2, 1]);
  timing.advance(QUIET_AFTER_MS - 5);
  workers[0].finish(0, 1);
  workers[1].finish(0, 2);
  // The third shell has now waited longer than a worker has for one, behind one that was answered.
  timing.advance(10);
  await settle();
  assert.equal(page.asked.length, 0);
  timing.advance(QUIET_AFTER_MS);
  await settle();
  assert.equal(page.asked.length, 1, 'taken over once its worker stops answering');
});

test('a page too busy to take the answers does not take the workers for quiet', async () => {
  const { shells, workers, timing, page } = decoder();
  const decoding = shells.decode(PNG);
  // The page stalls; when it runs again the timer fires before the worker's answer is delivered.
  timing.stall(120);
  assert.equal(timing.runNext(), true);
  await settle();
  assert.equal(page.asked.length, 0);
  workers[0].finish(0, 4);
  assert.equal((await decoding).width, 4);
  timing.advance(500);
  await settle();
  assert.equal(page.asked.length, 0);

  // With no answer waiting after all, the page does decode the shell.
  const stuck = shells.decode(PNG);
  timing.stall(120);
  assert.equal(timing.runNext(), true);
  timing.advance(AFTER_BUSY_PAGE_MS - 1);
  await settle();
  assert.equal(page.asked.length, 0);
  timing.advance(2);
  await settle();
  assert.equal(page.asked.length, 1);
  page.finish(0, 5);
  assert.equal((await stuck).width, 5);
});

test('workers that usually answer slowly are given longer before they count as quiet', async () => {
  const { shells, workers, timing, page } = decoder();
  const usual = QUIET_AFTER_MS - 2;
  for (let shell = 0; shell < 5; shell += 1) {
    const decoding = shells.decode(PNG);
    timing.advance(usual);
    workers[0].finish(shell, 1);
    await decoding;
  }
  await settle();
  assert.equal(page.asked.length, 0);
  const slow = shells.decode(PNG);
  timing.advance(3 * usual - 1);
  await settle();
  assert.equal(page.asked.length, 0, 'under three times the usual is still an answer on its way');
  timing.advance(3);
  await settle();
  assert.equal(page.asked.length, 1);
  workers[0].finish(5, 2);
  assert.equal((await slow).width, 2);
});

test('a shell the page cannot decode either is refused', async () => {
  const { shells, timing, page } = decoder();
  const decoding = shells.decode(PNG);
  timing.advance(NOTICED_MS);
  await settle();
  page.asked[0].reject(new Error('PNG cut short'));
  await assert.rejects(decoding, /cut short/);
  assert.equal(shells.usable, true);
});

test('a worker that fails stops the decoder and refuses what was waiting', async () => {
  const { shells, workers, timing, page } = decoder();
  const first = shells.decode(PNG);
  const second = shells.decode(PNG);
  workers[1].onerror?.(new Error('script did not load'));
  await assert.rejects(first, /stopped/);
  await assert.rejects(second, /stopped/);
  assert.equal(shells.usable, false);
  assert.deepEqual(workers.map((worker) => worker.terminated), [true, true]);
  await assert.rejects(shells.decode(PNG), /stopped/);
  timing.advance(500);
  await settle();
  assert.deepEqual(counts(workers), [1, 1]);
  assert.equal(page.asked.length, 0);
});

test('destroying the decoder ends its workers and refuses what was waiting', async () => {
  const { shells, workers, timing, page } = decoder();
  const waiting = shells.decode(PNG);
  const onPage = shells.decode(PNG);
  timing.advance(NOTICED_MS);
  await settle();
  assert.equal(page.asked.length, 1);
  shells.destroy();
  await assert.rejects(waiting, /stopped/);
  await assert.rejects(onPage, /stopped/);
  assert.deepEqual(workers.map((worker) => worker.terminated), [true, true]);
  assert.equal(shells.usable, false);
  shells.destroy();
  // What the page was decoding comes to nothing, and it starts on nothing more.
  page.finish(0, 1);
  timing.advance(500);
  await settle();
  assert.equal(page.asked.length, 1);
});

test('a message the worker will not take is refused without blocking the worker', async () => {
  const { shells, workers } = decoder({ fresh: true });
  const post = workers[0].postMessage.bind(workers[0]);
  workers[0].postMessage = () => {
    throw new Error('could not be cloned');
  };
  await assert.rejects(shells.decode(PNG), /could not be cloned/);
  assert.equal(shells.usable, true);
  workers[0].postMessage = post;
  // The next shell is the first the workers take, so it is the one they repeat.
  void shells.decode(PNG);
  assert.deepEqual(counts(workers), [FIRST_SHELL_RUNS, FIRST_SHELL_RUNS]);
  for (const worker of workers) worker.finishAll();
  void shells.decode(PNG);
  assert.deepEqual(counts(workers), [1, 0]);
});

test('there is no decoder where workers cannot be started', () => {
  const started: FakeWorker[] = [];
  const shells = ShellDecoder.create(() => {
    if (started.length === 1) throw new Error('workers are blocked');
    const worker = new FakeWorker();
    started.push(worker);
    return worker;
  });
  assert.equal(shells, null);
  // The one that did start is not left running.
  assert.deepEqual(started.map((worker) => worker.terminated), [true]);

  const scope = globalThis as { Worker?: unknown };
  const saved = scope.Worker;
  scope.Worker = undefined;
  try {
    assert.equal(ShellDecoder.create(), null);
  } finally {
    scope.Worker = saved;
  }
});
