// Plays the iPhone Duo's host-rendered 3D shells by time rather than by arrival.
//
// While the shell moves, the host steps its springs in fixed steps of animation time and stamps
// each frame with the time it should be shown at (`presentationUs`, microseconds on the host's
// animation clock). The page anchors that clock to its own refresh clock at the first moving frame
// after rest, a couple of refreshes ahead so frames that arrive unevenly still arrive in time but
// no later than a bound after the host's stamp, and on each refresh shows the newest decoded
// shell that is due. A 30 Hz or stalled page drops the older due ones; a 120 Hz page holds a
// shell over the refreshes between two of them. When the host falls behind by more than that
// buffer the queue runs dry: the page then re-anchors on the late frame instead of racing through
// the backlog, and the settled frame ends the anchoring.

/** What the clock needs to know about one queued shell. */
export interface TimedShell {
  /** When to show it, on the host's animation clock; absent from an older host. */
  presentationUs?: number;
  settled: boolean;
  /** The shell's picture is decoded and can be shown. */
  ready: boolean;
}

/** How many refreshes the page plays behind the first moving frame of a motion. */
export const SHELL_BUFFER_REFRESHES = 2;
/**
 * The latest a moving shell is shown after the time the host stamped it, as the page's clock
 * reads that time. The host renders a little ahead of its stamps, so a page that keeps up shows
 * them well within this (about 45 ms after the stamp on one Mac); the bound only drops shells
 * when the page was busy as the motion began.
 */
export const SHELL_MAX_LATENCY_MS = 100;
/** One step of the host's animation clock. */
const HOST_STEP_MS = 1000 / 60;
const DEFAULT_REFRESH_MS = 1000 / 60;
const REFRESH_HISTORY = 9;

export class ShellClock {
  /** Which page time a host time maps to, while a motion plays. */
  #anchor: { hostUs: number; pageMs: number } | null = null;
  /** The moving shell shown last, and when it was due. */
  #shown: { hostUs: number; dueMs: number } | null = null;
  /** The successor of the shown shell was due at a refresh and was not there. */
  #dry = false;
  #lastRefreshMs: number | undefined;
  #refreshGaps: number[] = [];
  #refreshMs = DEFAULT_REFRESH_MS;

  /**
   * Turns a time on the host's clock into the page's `performance.now()` clock, or undefined
   * while the offset between the two is unknown. Without it the page anchors on arrival alone.
   */
  hostToPageMs: ((hostUs: number) => number | undefined) | null = null;

  /** True while a motion plays by the host's clock. */
  get anchored(): boolean {
    return this.#anchor !== null;
  }

  /** The display's refresh interval as measured from the refreshes seen so far. */
  get refreshIntervalMs(): number {
    return this.#refreshMs;
  }

  reset(): void {
    this.#anchor = null;
    this.#shown = null;
    this.#dry = false;
  }

  /**
   * Decides what a refresh at `refreshMs` shows. Returns how many shells to take from the front
   * of `queue`: the last one taken is shown and the ones before it are dropped. 0 keeps the shell
   * on screen. Call it once per refresh; `isRefresh` is false when `refreshMs` is only the time
   * now, outside an animation frame, so it does not count toward the refresh interval.
   */
  pick(queue: readonly TimedShell[], refreshMs: number, isRefresh = true): number {
    if (isRefresh) this.#measureRefresh(refreshMs);
    const first = queue[0];
    if (!first?.ready) {
      this.#noteNothingDue(refreshMs);
      return 0;
    }
    // A frame from an older host: show it when it arrives, one per refresh.
    if (first.presentationUs === undefined) {
      this.reset();
      return 1;
    }
    if (!this.#anchor) {
      // At rest, a settled frame (a new layout or appearance) shows at once.
      if (first.settled) return 1;
      // Play a couple of refreshes behind the first moving shell, but never later after the host
      // stamped it than a short bound: when the page was busy as the motion began, the oldest
      // shells waiting here are late already and are dropped instead of keeping the motion late.
      let pageMs = refreshMs + SHELL_BUFFER_REFRESHES * this.#refreshMs;
      const stampedMs = this.hostToPageMs?.(first.presentationUs);
      if (stampedMs !== undefined) pageMs = Math.min(pageMs, stampedMs + SHELL_MAX_LATENCY_MS);
      this.#anchor = { hostUs: first.presentationUs, pageMs };
    } else if (this.#dry && this.#dueMs(first.presentationUs) < refreshMs) {
      // The host fell behind: play on from this late frame rather than catch up with it.
      this.#anchor = { hostUs: first.presentationUs, pageMs: refreshMs };
    }
    this.#dry = false;

    const tolerance = this.#refreshMs / 2;
    let take = 0;
    for (const shell of queue) {
      if (!shell.ready || shell.presentationUs === undefined) break;
      if (this.#dueMs(shell.presentationUs) > refreshMs + tolerance) break;
      take += 1;
    }
    if (take === 0) return 0;
    const shown = queue[take - 1];
    if (shown.settled) {
      this.reset();
    } else {
      const hostUs = shown.presentationUs as number;
      this.#shown = { hostUs, dueMs: this.#dueMs(hostUs) };
    }
    return take;
  }

  #dueMs(hostUs: number): number {
    const anchor = this.#anchor as { hostUs: number; pageMs: number };
    return anchor.pageMs + (hostUs - anchor.hostUs) / 1000;
  }

  /** Nothing is ready: if the shown shell's successor should be on screen by now, the queue ran dry. */
  #noteNothingDue(refreshMs: number): void {
    if (this.#anchor && this.#shown && refreshMs > this.#shown.dueMs + HOST_STEP_MS + this.#refreshMs / 2) {
      this.#dry = true;
    }
  }

  #measureRefresh(refreshMs: number): void {
    const last = this.#lastRefreshMs;
    this.#lastRefreshMs = refreshMs;
    if (last === undefined) return;
    const gap = refreshMs - last;
    if (!(gap > 2 && gap < 100)) return;
    this.#refreshGaps.push(gap);
    if (this.#refreshGaps.length > REFRESH_HISTORY) this.#refreshGaps.shift();
    const sorted = [...this.#refreshGaps].sort((a, b) => a - b);
    this.#refreshMs = sorted[Math.floor(sorted.length / 2)];
  }
}
