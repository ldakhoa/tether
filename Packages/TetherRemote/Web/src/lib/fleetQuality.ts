const LEVELS = [
  { fps: Infinity, scale: 1, ceiling: Infinity },
  { fps: 24, scale: 1, ceiling: Infinity },
  { fps: 15, scale: 1, ceiling: Infinity },
  { fps: 15, scale: 0.75, ceiling: 960 },
  { fps: 15, scale: 0.5, ceiling: 640 },
];

export class FleetQuality {
  #level = 0;
  #running = 0;
  #start: number | null = null;
  #frames = 0;
  #late = 0;
  #missed = 0;
  #bad = 0;
  #good = 0;
  #resumeAt = 0;

  /** The level wanted. */
  get level() { return this.#level; }

  /**
   * The level of the stream that runs. A new stream can have to wait, and what is measured until
   * then says how this one does: the level wanted is never more than one away from it.
   */
  get running() { return this.#running; }

  /** The stream runs at the level wanted. */
  started() {
    this.#running = this.#level;
  }

  fps(limit: number) {
    return Math.min(limit, LEVELS[this.#level].fps);
  }

  longSide(wanted: number) {
    const { scale, ceiling } = LEVELS[this.#level];
    return Math.min(wanted, ceiling, Math.max(320, Math.floor(wanted * scale)));
  }

  resetSamples() {
    this.#start = null;
    this.#frames = this.#late = this.#missed = this.#bad = this.#good = 0;
  }

  rejected(now: number) {
    this.#level = this.#running;
    this.resetSamples();
    this.#resumeAt = now + 15_000;
  }

  missed() {
    if (this.#start !== null) this.#missed++;
  }

  decoded(now: number, decodeMs: number, transitMs: number | undefined, maxFps: number) {
    if (!Number.isFinite(now) || !Number.isFinite(decodeMs) || decodeMs < 0 || now < this.#resumeAt) return false;
    if (this.#start !== null && (now < this.#start || now - this.#start > 2000)) this.resetSamples();
    this.#start ??= now;
    this.#frames++;
    const slow = decodeMs > Math.max(40, 1000 / Math.min(maxFps, LEVELS[this.#running].fps));
    if (slow || (transitMs !== undefined && transitMs > 180 && transitMs < 10_000)) this.#late++;
    if (now - this.#start < 1000) return false;

    const busy = this.#frames >= 4 && (this.#late > this.#frames / 2 || this.#missed >= this.#frames / 4);
    const clear = this.#frames >= 4 && this.#late * 10 <= this.#frames && !this.#missed;
    this.#bad = busy ? this.#bad + 1 : 0;
    this.#good = clear ? this.#good + 1 : 0;
    this.#frames = this.#late = this.#missed = 0;
    this.#start = now;
    const next = this.#bad >= 3 ? Math.min(this.#running + 1, LEVELS.length - 1)
      : this.#good >= 10 ? Math.max(0, this.#running - 1) : this.#level;
    if (next === this.#level) return false;
    this.#level = next;
    this.resetSamples();
    this.#resumeAt = now + 1500;
    return true;
  }
}
