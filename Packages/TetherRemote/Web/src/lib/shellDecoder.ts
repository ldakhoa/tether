// Decodes iPhone Duo shells in workers, so the page's main thread only uploads the finished
// pixels (see `shellPng.ts` for why the browser's own image decoder is not used).
//
// A worker does not always answer promptly. In WebKit one that has rested for some seconds can
// stop taking messages for a whole second right after its next shell, and workers that rested
// together stop together. A fold cannot wait that long: its shells are played in order as they
// arrive, and the host sends no more while they are not decoded. So a worker that has owed a
// shell for longer than a decode takes is *quiet*: the page decodes what it owes itself, and
// gives it nothing more until it answers again. While every worker is quiet the page decodes
// each shell as it comes. The first answer for a shell counts.
//
// Decoding on the page costs its main thread a few milliseconds a shell: affordable for the
// second the workers are away, and the reason they do the work the rest of the time.

import { decodeShellPng } from './shellPng.ts';
import type { ShellPixels } from './shellPng.ts';

export interface DecodeRequest {
  id: number;
  png: Uint8Array<ArrayBuffer>;
}

export type DecodeReply =
  | { id: number; width: number; height: number; buffer: ArrayBuffer; length: number }
  | { id: number; error: string };

/** What `ShellDecoder` needs of a worker; a test passes its own. */
export interface DecoderWorker {
  onmessage: ((event: MessageEvent<DecodeReply>) => void) | null;
  onerror: ((event: unknown) => void) | null;
  postMessage(message: DecodeRequest): void;
  terminate(): void;
}

/** The clock and timer a decoder runs by; a test passes its own. */
export interface DecoderTiming {
  /** Milliseconds on any steady clock. */
  now(): number;
  /** Runs `run` once, `ms` from now; the function returned cancels it. */
  after(ms: number, run: () => void): () => void;
}

/** Two, so a shell that arrives while another is being decoded does not wait for it. */
const WORKER_COUNT = 2;
/**
 * How long a worker has for a shell before it counts as quiet: several times what a decode takes
 * on a computer, and about the sixtieth of a second between two shells of a fold, so the page
 * still has the shell decoded before the refresh it is due at.
 */
export const QUIET_AFTER_MS = 16;
/** On a slower device a worker has this many times what its answers usually take. */
const QUIET_AFTER_USUAL = 3;
/** How many answers the usual time is the median of. */
const USUAL_HISTORY = 9;
/** A timer this late means the page was busy, and the answers may be waiting behind it. */
const BUSY_PAGE_MS = 8;
/** How long the answers have to reach a page that was busy before a worker is judged again. */
export const AFTER_BUSY_PAGE_MS = 30;
/**
 * How many times each worker decodes the first shell. A WebKit worker that has decoded only a
 * shell or two is the likeliest to go quiet after its next one, which would be the first fold.
 */
export const FIRST_SHELL_RUNS = 3;

const pageTiming: DecoderTiming = {
  now: () => performance.now(),
  after(ms, run) {
    const timer = setTimeout(run, ms);
    return () => clearTimeout(timer);
  },
};

function startWorker(): DecoderWorker {
  return new Worker(new URL('./shellDecoder.worker.ts', import.meta.url), { type: 'module' }) as DecoderWorker;
}

interface Slot {
  worker: DecoderWorker;
  /** The shells it was sent and has not answered, oldest first. */
  owed: Set<number>;
  /** When it turned to the oldest of them: when it last answered, or was sent it while idle. */
  sinceMs: number;
  /** It has owed a shell too long, and has not answered since. */
  quiet: boolean;
  /** It has answered before: a first answer also waits for the worker to start. */
  answered: boolean;
}

interface Waiting {
  png: Uint8Array<ArrayBuffer>;
  /** The page is decoding it, or about to. */
  onPage: boolean;
  resolve: (pixels: ShellPixels) => void;
  reject: (error: Error) => void;
}

export class ShellDecoder {
  #slots: Slot[] = [];
  #waiting = new Map<number, Waiting>();
  #timing: DecoderTiming;
  #decodeOnPage: (png: Uint8Array<ArrayBuffer>) => Promise<ShellPixels>;
  /** The page decodes one shell at a time, in the order they came. */
  #pageTurn: Promise<void> = Promise.resolve();
  #nextId = 1;
  #failed = false;
  #firstShellRepeated = false;
  #answerTimes: number[] = [];
  #usualMs = 0;
  #judgeFromMs = 0;
  #cancelWatch: (() => void) | null = null;

  /** A decoder, or null where the page cannot start workers. */
  static create(
    start: () => DecoderWorker = startWorker,
    timing: DecoderTiming = pageTiming,
    decodeOnPage: (png: Uint8Array<ArrayBuffer>) => Promise<ShellPixels> = decodeShellPng,
  ): ShellDecoder | null {
    if (start === startWorker && typeof Worker !== 'function') return null;
    try {
      return new ShellDecoder(start, timing, decodeOnPage);
    } catch {
      return null;
    }
  }

  private constructor(
    start: () => DecoderWorker,
    timing: DecoderTiming,
    decodeOnPage: (png: Uint8Array<ArrayBuffer>) => Promise<ShellPixels>,
  ) {
    this.#timing = timing;
    this.#decodeOnPage = decodeOnPage;
    try {
      for (let index = 0; index < WORKER_COUNT; index += 1) {
        const worker = start();
        worker.onmessage = ({ data }) => this.#answered(index, data);
        // The script did not load or threw: nothing sent to this worker will come back.
        worker.onerror = () => this.#fail();
        this.#slots.push({ worker, owed: new Set(), sinceMs: 0, quiet: false, answered: false });
      }
    } catch (error) {
      this.destroy();
      throw error;
    }
  }

  /** False once a worker has failed: the caller decodes another way from then on. */
  get usable(): boolean {
    return !this.#failed;
  }

  /**
   * Decodes one shell's PNG. Rejects when the picture cannot be decoded here or the workers have
   * stopped; shells may finish out of order.
   */
  decode(png: Uint8Array<ArrayBuffer>): Promise<ShellPixels> {
    if (this.#failed) return Promise.reject(new Error('shell decoder stopped'));
    const id = this.#takeId();
    return new Promise<ShellPixels>((resolve, reject) => {
      const waiting: Waiting = { png, onPage: false, resolve, reject };
      this.#waiting.set(id, waiting);
      const index = this.#pick();
      if (index === undefined) {
        this.#decodeHere(id, waiting);
        return;
      }
      const now = this.#timing.now();
      try {
        this.#give(id, png, index, now);
      } catch (error) {
        this.#waiting.delete(id);
        reject(error instanceof Error ? error : new Error(String(error)));
        return;
      }
      if (!this.#firstShellRepeated) {
        this.#firstShellRepeated = true;
        this.#repeatFirstShell(png, index, now);
      }
      this.#watch();
    });
  }

  destroy(): void {
    this.#fail();
  }

  #takeId(): number {
    const id = this.#nextId;
    this.#nextId += 1;
    return id;
  }

  /** The worker to give a shell to: of those not quiet, the one that owes the fewest. */
  #pick(): number | undefined {
    let best: number | undefined;
    this.#slots.forEach((slot, index) => {
      if (slot.quiet) return;
      if (best === undefined || slot.owed.size < this.#slots[best].owed.size) best = index;
    });
    return best;
  }

  #give(id: number, png: Uint8Array<ArrayBuffer>, index: number, now: number): void {
    const slot = this.#slots[index];
    // Copied, not transferred: the PNG is small and the frame it came in keeps its bytes.
    slot.worker.postMessage({ id, png });
    if (slot.owed.size === 0) slot.sinceMs = now;
    slot.owed.add(id);
  }

  /** Sends the first shell again, until every worker has it `FIRST_SHELL_RUNS` times. */
  #repeatFirstShell(png: Uint8Array<ArrayBuffer>, first: number, now: number): void {
    this.#slots.forEach((_, index) => {
      for (let run = index === first ? 1 : 0; run < FIRST_SHELL_RUNS; run += 1) {
        try {
          this.#give(this.#takeId(), png, index, now);
        } catch {
          // Only a precaution; the shell itself was taken.
        }
      }
    });
  }

  #answered(index: number, reply: DecodeReply): void {
    const slot = this.#slots[index];
    const now = this.#timing.now();
    if (slot.owed.delete(reply.id) && slot.answered && !slot.quiet) this.#noteAnswerTime(now - slot.sinceMs);
    slot.sinceMs = now;
    slot.quiet = false;
    slot.answered = true;
    this.#watch();
    // Not there when the page decoded it first, or for a repeat of the first shell.
    const waiting = this.#waiting.get(reply.id);
    if (!waiting) return;
    this.#waiting.delete(reply.id);
    if ('error' in reply) {
      waiting.reject(new Error(reply.error));
    } else {
      waiting.resolve({
        width: reply.width,
        height: reply.height,
        pixels: new Uint8Array(reply.buffer, 0, reply.length),
      });
    }
  }

  #noteAnswerTime(ms: number): void {
    this.#answerTimes.push(ms);
    if (this.#answerTimes.length > USUAL_HISTORY) this.#answerTimes.shift();
    const sorted = [...this.#answerTimes].sort((a, b) => a - b);
    this.#usualMs = sorted[sorted.length >> 1];
  }

  #quietAfterMs(): number {
    return Math.max(QUIET_AFTER_MS, QUIET_AFTER_USUAL * this.#usualMs);
  }

  /** Arms the look at the workers for when the first of them will have owed a shell too long. */
  #watch(): void {
    if (this.#cancelWatch || this.#failed) return;
    let due = Infinity;
    for (const slot of this.#slots) {
      if (!slot.quiet && slot.owed.size > 0) due = Math.min(due, slot.sinceMs + this.#quietAfterMs());
    }
    if (due === Infinity) return;
    const now = this.#timing.now();
    const expected = Math.max(now, due, this.#judgeFromMs);
    this.#cancelWatch = this.#timing.after(expected - now, () => {
      this.#cancelWatch = null;
      this.#look(expected);
    });
  }

  /** Takes over what the workers that have owed a shell too long owe. */
  #look(expected: number): void {
    const now = this.#timing.now();
    if (now - expected > BUSY_PAGE_MS) {
      // The page could not run on time, so it has not taken the workers' answers either.
      this.#judgeFromMs = now + AFTER_BUSY_PAGE_MS;
    } else {
      for (const slot of this.#slots) {
        if (slot.quiet || slot.owed.size === 0 || now - slot.sinceMs < this.#quietAfterMs()) continue;
        slot.quiet = true;
        for (const id of slot.owed) {
          const waiting = this.#waiting.get(id);
          if (waiting && !waiting.onPage) this.#decodeHere(id, waiting);
        }
      }
    }
    this.#watch();
  }

  /** Decodes a shell on the page, after those already waiting for that. */
  #decodeHere(id: number, waiting: Waiting): void {
    waiting.onPage = true;
    const stillWaiting = (): boolean => this.#waiting.get(id) === waiting;
    this.#pageTurn = this.#pageTurn.then(async () => {
      // Not when its worker answered in the meantime.
      if (!stillWaiting()) return;
      try {
        const pixels = await this.#decodeOnPage(waiting.png);
        if (!stillWaiting()) return;
        this.#waiting.delete(id);
        waiting.resolve(pixels);
      } catch (error) {
        if (!stillWaiting()) return;
        this.#waiting.delete(id);
        waiting.reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  #fail(): void {
    this.#failed = true;
    this.#cancelWatch?.();
    this.#cancelWatch = null;
    for (const { worker } of this.#slots) {
      worker.onmessage = null;
      worker.onerror = null;
      worker.terminate();
    }
    this.#slots.length = 0;
    const waiting = [...this.#waiting.values()];
    this.#waiting.clear();
    for (const { reject } of waiting) reject(new Error('shell decoder stopped'));
  }
}
