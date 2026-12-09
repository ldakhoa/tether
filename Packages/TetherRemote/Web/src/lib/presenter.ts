// Decides which decoded video frame each display refresh shows. No DOM here: `Mirror` keeps the
// `VideoFrame` objects, runs the animation-frame loop and draws; this module only says, at each
// refresh, which waiting frame to show and which to pass over, so that it runs under Node with a
// made-up clock.
//
// Drawing a frame the moment the decoder returns it ties what the screen shows to when frames
// happen to arrive: when they arrive close to the refresh, one refresh gets none and the next gets
// two, so one frame is never seen and the one before is shown twice. Instead every frame gets a
// due time on a smooth timeline, and a refresh shows the newest frame that is due:
//
// - **The timeline.** A frame's capture time (the host's clock) says how far apart frames are meant
//   to be. A real device delivers them unevenly and stamps them when they arrive, so the capture
//   times are smoothed: a straight line is fitted through the recent frames' capture times against
//   their number on the stream's cadence (how far the frame is from where the line put the frame
//   before, in the line's interval, so a frame the source left out counts as a step), and a frame's
//   place on the timeline is the line's value for it. A frame never counts more steps than its gap
//   from the frame before holds, so a line whose interval is too short (four steps for every three
//   frames, say) cannot keep fitting the frames by adding a step now and then: the drift shows, and
//   the line starts again. A frame more than half an interval from where the line expects it is
//   placed on the line's next step without moving it; three among eight (a pause, a new rate, a
//   line gone wrong) start a new line. A frame that comes right behind one that jumped a step, and
//   nearer to that step, shows that the one before was late: that one moves back to the step it
//   jumped over and the new one takes its step, so that two frames never share a place. Until a
//   line has a dozen frames, frames are placed at their capture times, and their steps are counted
//   from the median gap between them: one step, unless a gap is within a quarter of two median
//   gaps or longer.
// - **The delay.** A frame is due at its place on the timeline plus one delay, the same for all
//   frames. With the smallest delay it is due as soon as it is decoded. For every frame decoded
//   while the loop runs, the presenter notes the refresh that came just before the frame was ready:
//   the frame must not be due at or before that refresh, or that refresh came up empty. Each such
//   requirement fades by a quarter of a refresh interval a second, and the delay is the second
//   largest of them plus half a refresh interval: enough that recent frames did not miss their
//   refresh, whatever phase the stream holds against the display, without letting a single frame
//   that came very late raise the latency of all the others. Requirements more than one and a half
//   refresh intervals above the median of the recent ones are left out altogether: such a frame was
//   held up (a hiccup in the network or the decoder), and holding every frame back for it would
//   cost latency all the time to save a repeat now and then. The half interval costs nothing, as a
//   frame due anywhere between two refreshes is shown at the second, and it puts due times midway
//   between refreshes, as far as possible from the edges where the smallest unevenness would move a
//   frame to the refresh before or after (for a stream faster than the display, half the stream's
//   interval does the same). Fading slowly keeps the delay from falling and rising again when
//   frames are ready just around a refresh, which would cost a skipped and a repeated frame each
//   time; and the delay falls only a whole refresh interval at a time, so that due times do not
//   creep across a refresh while the requirements fade. The delay is bounded to two refresh
//   intervals above the quickest frame's (less for a stream so fast that the frames it would hold
//   back overflow the queue), and a frame later than that bound says nothing about it: it is a
//   stall, not unevenness. Nor does a frame decoded right behind another, catching up after a
//   hiccup. The requirements are measured against the timeline, so a new timeline starts them
//   afresh, and so does a new stream.
// - **The refresh.** The newest due frame is shown and the older due ones are passed over, so a
//   stream faster than the display skips evenly and the page jumps to the newest picture after a
//   pause instead of replaying the backlog. A frame that is not due yet waits, unless the queue is
//   full: then the oldest is shown rather than nothing. A frame that arrives a refresh past due
//   lets the frames before it go at once, so that the decoder gets its pictures back while it
//   catches up.
//
// Frames decoded while the page was not refreshing (hidden, or its main thread busy) say nothing
// about the delay, and the queue never holds more than a few frames: a decoder's output pool is
// small, and a hidden page keeps only the newest.

/** A decoded frame waiting to be shown. `T` is what the caller keeps with it (the picture). */
export interface QueuedFrame<T> {
  /** The host's capture time, in microseconds on the host's clock. */
  captureUs: number;
  /** When the decoder returned it, in ms on the page's clock. */
  readyMs: number;
  /** Its place on the smoothed timeline, in ms on the host's clock. */
  timelineMs: number;
  value: T;
}

/** What one refresh shows. */
export interface RefreshDecision<T> {
  /** The frame to show now, or null to keep showing the last one. */
  show: QueuedFrame<T> | null;
  /** Frames passed over for a newer one: close them, they are not drops. */
  skipped: QueuedFrame<T>[];
}

export interface PresenterOptions {
  /** Most decoded frames held at once. */
  maxQueue?: number;
  /** The added delay's bound, in refresh intervals. */
  maxAddedDelayRefreshes?: number;
  /**
   * How far a frame's due time stays after the refresh it must miss, in refresh intervals (or
   * frame intervals, when they are shorter).
   */
  marginRefreshes?: number;
  /** How fast a requirement on the delay fades, in refresh intervals a second. */
  requirementDecayRefreshesPerSecond?: number;
  /** Which of the largest requirements sets the delay: 1 for the largest, 2 for the second. */
  requirementRank?: number;
  /** How long the quickest frame's delivery is remembered, in ms. */
  baseWindowMs?: number;
  /** How long the loop keeps running after the last frame arrived, in ms. */
  idleStopMs?: number;
}

const DEFAULT_REFRESH_MS = 1000 / 60;
/** Frames the timeline's line is fitted through. */
const TIMELINE_FRAMES = 48;
/** Frames a line needs before its timeline is trusted; until then a frame's capture time is used. */
const TIMELINE_MIN_FRAMES = 12;
/** Refresh gaps kept for the interval estimate. */
const REFRESH_SAMPLES = 15;
/** Frames off the cadence among the last `MISFIT_WINDOW` that start a new timeline. */
const MISFITS = 3;
const MISFIT_WINDOW = 8;
/** Gaps between frames whose median is the timeline's step before it has a line. */
const STEP_GAPS = 9;
/** A gap between frames longer than this, in ms, is a pause: the timeline starts again. */
const PAUSE_MS = 250;

interface Sample {
  t: number;
  value: number;
}

/** The smallest value among samples newer than a window. */
class WindowMinimum {
  readonly #window: number;
  #samples: Sample[] = [];

  constructor(windowMs: number) {
    this.#window = windowMs;
  }

  add(t: number, value: number): void {
    // A monotonic deque: a sample that a newer, smaller one dominates can never be the answer.
    while (this.#samples.length > 0 && value <= this.#samples[this.#samples.length - 1].value) {
      this.#samples.pop();
    }
    this.#samples.push({ t, value });
  }

  value(now: number): number | null {
    while (this.#samples.length > 0 && this.#samples[0].t < now - this.#window) this.#samples.shift();
    return this.#samples.length > 0 ? this.#samples[0].value : null;
  }

  clear(): void {
    this.#samples = [];
  }
}

/**
 * The `rank`-th largest of recent samples, each lowered by `decay` for every millisecond of its
 * age, so that a requirement fades instead of ending at once. Samples more than `outlier` above
 * the median of the recent ones are left out: one frame far later than the rest is a hiccup,
 * not the spread the delay is for. Samples older than `windowMs` are forgotten.
 */
class DecayingRank {
  readonly #window: number;
  readonly #rank: number;
  readonly #decay: () => number;
  readonly #outlier: () => number;
  #samples: Sample[] = [];
  #median: number | null = null;

  constructor(windowMs: number, rank: number, decayPerMs: () => number, outlier: () => number) {
    this.#window = windowMs;
    this.#rank = Math.max(1, Math.round(rank));
    this.#decay = decayPerMs;
    this.#outlier = outlier;
  }

  add(t: number, value: number): void {
    this.#forget(t);
    this.#samples.push({ t, value });
    this.#median = median(this.#samples.map((sample) => sample.value));
  }

  value(now: number): number | null {
    if (this.#forget(now)) this.#median = this.#samples.length > 0 ? median(this.#samples.map((sample) => sample.value)) : null;
    if (this.#samples.length < this.#rank || this.#median === null) return null;
    const ceiling = this.#median + this.#outlier();
    const decay = this.#decay();
    // The largest `rank` decayed values in one pass, largest first.
    const top: number[] = [];
    for (const { t, value: raw } of this.#samples) {
      if (raw > ceiling) continue;
      const value = raw - decay * (now - t);
      if (top.length === this.#rank && value <= top[top.length - 1]) continue;
      let index = top.length;
      while (index > 0 && top[index - 1] < value) index -= 1;
      top.splice(index, 0, value);
      if (top.length > this.#rank) top.pop();
    }
    return top.length === this.#rank ? top[this.#rank - 1] : null;
  }

  clear(): void {
    this.#samples = [];
    this.#median = null;
  }

  /** Drops samples older than the window; returns whether any went. */
  #forget(now: number): boolean {
    let drop = 0;
    while (drop < this.#samples.length && this.#samples[drop].t < now - this.#window) drop += 1;
    if (drop > 0) this.#samples.splice(0, drop);
    return drop > 0;
  }
}

export class Presenter<T> {
  readonly #maxQueue: number;
  readonly #maxAddedRefreshes: number;
  readonly #margin: number;
  readonly #idleStop: number;
  #queue: QueuedFrame<T>[] = [];

  // The smoothed timeline: recent frames' capture times (ms on the host's clock) and their number
  // on the cadence, counted from the line's first frame.
  #captures: number[] = [];
  #steps: number[] = [];
  /** Recent gaps between frames, each divided by the steps it spans: their median is a step. */
  #stepGaps: number[] = [];
  /** The interval of the last trusted line, a first guess for the next. */
  #lastPeriod: number | null = null;
  /** For the last few frames, whether each was on the line's cadence. */
  #fits: boolean[] = [];
  #line: { intercept: number; period: number } | null = null;
  /** Whether the line has enough frames to place frames by. */
  #established = false;
  /** Whether the frame before went on the line (rather than being placed off its cadence). */
  #previousOnLine = false;
  /** The capture time of the frame before, as given. */
  #previousUs: number | null = null;
  /** Counts timelines: requirements measured against an earlier one no longer apply. */
  #generation = 0;

  // Refreshes.
  #refreshGaps: number[] = [];
  #refreshMs = DEFAULT_REFRESH_MS;
  #lastRefresh: number | null = null;

  // The delay. A frame is due at its place on the timeline plus an offset, which also holds the
  // difference between the host's clock and the page's and the time it takes a frame to arrive.
  readonly #requirements: DecayingRank;
  /** How soon after its place on the timeline a frame was ready, at the quickest. */
  readonly #base: WindowMinimum;
  /** The offset in use, which falls only in whole refresh intervals. */
  #held: number | null = null;
  #lastFrameAt = -Infinity;

  constructor({
    maxQueue = 3,
    maxAddedDelayRefreshes = 2,
    marginRefreshes = 0.5,
    requirementDecayRefreshesPerSecond = 0.25,
    requirementRank = 2,
    baseWindowMs = 2000,
    idleStopMs = 250,
  }: PresenterOptions = {}) {
    this.#maxQueue = Math.max(1, maxQueue);
    this.#maxAddedRefreshes = maxAddedDelayRefreshes;
    this.#margin = marginRefreshes;
    this.#idleStop = idleStopMs;
    // Forgotten once faded by more than the delay can hold.
    const decayPerMs = () => (requirementDecayRefreshesPerSecond * this.#refreshMs) / 1000;
    this.#requirements = new DecayingRank(
      ((maxAddedDelayRefreshes + 1) / requirementDecayRefreshesPerSecond) * 1000, requirementRank, decayPerMs,
      () => 1.5 * this.#refreshMs,
    );
    this.#base = new WindowMinimum(baseWindowMs);
  }

  /** The display's refresh interval as measured, in ms. */
  get refreshIntervalMs(): number {
    return this.#refreshMs;
  }

  /** Frames waiting. */
  get length(): number {
    return this.#queue.length;
  }

  /**
   * How much later than as soon as possible frames are due now, in ms (0 when they are due as
   * soon as the quickest of them is decoded).
   */
  addedDelayMs(nowMs: number): number {
    const base = this.#base.value(nowMs);
    return base === null ? 0 : Math.max(0, this.#offset(nowMs) - base);
  }

  /**
   * A frame came out of the decoder at `nowMs`. `hidden` says the page gets no animation frames
   * now: then only the newest frame is kept. Returns the frames it pushed out, to be closed as
   * skipped.
   */
  add(captureUs: number, value: T, nowMs: number, { hidden = false }: { hidden?: boolean } = {}): QueuedFrame<T>[] {
    const generation = this.#generation;
    const { timeline, previous } = this.#follow(captureUs / 1000);
    if (this.#generation !== generation) {
      this.#requirements.clear();
      this.#held = null;
    }
    // This frame showed that the one before it was late: if that one still waits, it moves back
    // to its own step, so that the two are not due at the same refresh.
    const waiting = this.#queue[this.#queue.length - 1];
    if (previous !== null && waiting && waiting.captureUs === this.#previousUs) waiting.timelineMs = previous;
    this.#previousUs = captureUs;
    // A frame ready right after the one before is catching up after a hiccup: after the first of
    // such a burst, its lateness says nothing new.
    const catchingUp = nowMs - this.#lastFrameAt < this.#marginMs();
    this.#lastFrameAt = nowMs;
    this.#base.add(nowMs, nowMs - timeline);
    // The refresh just before this frame was ready came up empty if the frame was due by then.
    // Only while the page refreshes: after a pause that refresh is stale and says nothing. And
    // only within the delay's bound: a frame later than that is a stall.
    const last = this.#lastRefresh;
    const base = this.#base.value(nowMs) ?? 0;
    if (!hidden && !catchingUp && this.#established && last !== null && nowMs - last <= 1.5 * this.#refreshMs) {
      const requirement = last - timeline;
      if (requirement + this.#marginMs() <= base + this.#maxAddedMs()) this.#requirements.add(nowMs, requirement);
    }
    const frame: QueuedFrame<T> = { captureUs, readyMs: nowMs, timelineMs: timeline, value };
    this.#queue.push(frame);
    // A frame already due at the last refresh, or a whole refresh ago, is due at the next, and
    // the frames before it will be passed over then: let them go now, so that the decoder gets
    // its pictures back while it catches up after a pause.
    const due = timeline + this.#offset(nowMs);
    const overdue = (last !== null && due <= last) || due <= nowMs - this.#refreshMs;
    const keep = hidden || overdue ? 1 : this.#maxQueue;
    return this.#queue.length > keep ? this.#queue.splice(0, this.#queue.length - keep) : [];
  }

  /**
   * A refresh: its animation frame's `timestampMs`, and the page's clock now. Shows the newest due
   * frame and passes over the older ones.
   */
  refresh(timestampMs: number, nowMs: number = timestampMs): RefreshDecision<T> {
    if (this.#lastRefresh !== null) {
      const gap = timestampMs - this.#lastRefresh;
      if (gap > 0 && gap < 100) {
        this.#refreshGaps.push(gap);
        if (this.#refreshGaps.length > REFRESH_SAMPLES) this.#refreshGaps.shift();
        this.#refreshMs = median(this.#refreshGaps);
      }
    }
    this.#lastRefresh = timestampMs;
    const offset = this.#offset(nowMs);
    let newest = -1;
    for (let index = 0; index < this.#queue.length; index += 1) {
      if (this.#queue[index].timelineMs + offset <= timestampMs) newest = index;
    }
    // A full queue shows its oldest frame rather than nothing: the next frame would push it out.
    if (newest < 0 && this.#queue.length >= this.#maxQueue) newest = 0;
    if (newest < 0) return { show: null, skipped: [] };
    const taken = this.#queue.splice(0, newest + 1);
    const show = taken.pop() as QueuedFrame<T>;
    return { show, skipped: taken };
  }

  /** Whether the animation-frame loop should keep running: frames wait, or one came lately. */
  wantsRefresh(nowMs: number): boolean {
    return this.#queue.length > 0 || nowMs - this.#lastFrameAt < this.#idleStop;
  }

  /** Forgets the stream (a new stream, a new display): returns the waiting frames to discard. */
  clear(): QueuedFrame<T>[] {
    const dropped = this.#queue;
    this.#queue = [];
    this.#captures = [];
    this.#steps = [];
    this.#stepGaps = [];
    this.#lastPeriod = null;
    this.#line = null;
    this.#established = false;
    this.#previousOnLine = false;
    this.#previousUs = null;
    this.#generation += 1;
    this.#requirements.clear();
    this.#held = null;
    this.#base.clear();
    this.#lastFrameAt = -Infinity;
    return dropped;
  }

  /** Half the spacing of due times: of refreshes, or of frames when they come faster. */
  #marginMs(): number {
    const period = this.#line && this.#line.period > 0 ? this.#line.period : Infinity;
    return this.#margin * Math.min(this.#refreshMs, period);
  }

  /** The delay's bound: two refreshes, or less when frames come so fast the queue would overflow. */
  #maxAddedMs(): number {
    const period = this.#line && this.#line.period > 0 ? this.#line.period : Infinity;
    return Math.min(this.#maxAddedRefreshes * this.#refreshMs, (this.#maxQueue - 1) * period);
  }

  /** A frame is due at its place on the timeline plus this, on the page's clock. */
  #offset(nowMs: number): number {
    const base = this.#base.value(nowMs);
    if (base === null) return 0;
    const requirement = this.#requirements.value(nowMs);
    const wanted = Math.min(
      requirement === null ? base : Math.max(base, requirement + this.#marginMs()),
      base + this.#maxAddedMs(),
    );
    // Rise at once; fall only by a refresh interval or more at a time. While the requirements
    // fade, a delay that followed them would move every due time slowly across a refresh, and
    // frames would change refresh one by one, each time with a repeat and a skip.
    const held = this.#held;
    if (held === null || wanted > held || wanted <= held - this.#refreshMs) this.#held = wanted;
    return Math.min(this.#held as number, base + this.#maxAddedMs());
  }

  /**
   * Takes in a capture time (ms on the host's clock) and returns its place on the smoothed
   * timeline, and, when this frame shows that the frame before it was late, the place that frame
   * moves back to.
   */
  #follow(capture: number): { timeline: number; previous: number | null } {
    const count = this.#captures.length;
    if (count === 0) return { timeline: this.#restart(capture), previous: null };
    const lastCapture = this.#captures[count - 1];
    const lastStep = this.#steps[count - 1];
    const gap = capture - lastCapture;
    if (gap <= 0 || gap > PAUSE_MS) return { timeline: this.#restart(capture), previous: null };
    const line = this.#line;
    if (!this.#established || !line) {
      // Steps on the cadence between frames: the gap in typical gaps, the median of the recent
      // ones (which resists uneven delivery), or the last line's interval, or for the second frame
      // its own gap. One step, unless the gap is within a quarter step of two typical gaps or
      // longer: a line that starts by counting uneven gaps as several steps can settle on a wrong
      // interval that the frames still fit within half a step (seven steps for six frames, say),
      // while a stream that leaves out every third frame of its source has gaps of one and two
      // steps. Until the line is trusted its frames are counted afresh with every new typical gap,
      // so that the first few, counted before there was one, do not stay a step off.
      const typical = this.#stepGaps.length >= 3 ? median(this.#stepGaps) : this.#lastPeriod ?? gap;
      const stepsFor = (span: number) => (span > 1.75 * typical ? Math.round(span / typical) : 1);
      const stepGaps: number[] = [];
      for (let index = 1; index < count; index += 1) {
        const span = this.#captures[index] - this.#captures[index - 1];
        const steps = stepsFor(span);
        this.#steps[index] = this.#steps[index - 1] + steps;
        stepGaps.push(span / steps);
      }
      this.#stepGaps = stepGaps.slice(-STEP_GAPS);
      const steps = stepsFor(gap);
      return { timeline: this.#record(capture, this.#steps[count - 1] + steps, gap / steps), previous: null };
    }
    const at = (step: number) => line.intercept + line.period * step;
    // Once the line is trusted, the steps since the last frame on it are how far this frame is
    // from where the line put that one, in the line's interval: measured from the line, not from
    // the frame before, whose own lateness would count twice.
    const nearest = Math.round((capture - at(lastStep)) / line.period);
    if (nearest <= 0) {
      // Too early for the next step. When the frame before jumped a step and is further from the
      // step it took than this frame is, it was late and its lateness made it look like the next
      // step's frame: it moves back to the step it skipped, and this frame takes the step.
      // Otherwise this frame came early or the source sent one more than its cadence: it goes on
      // the next step without taking it, and the next frame on the cadence passes it over.
      const jumped = count >= 2 && lastStep - this.#steps[count - 2] >= 2;
      if (nearest === 0 && this.#previousOnLine && jumped && Math.abs(capture - at(lastStep)) < Math.abs(lastCapture - at(lastStep))) {
        this.#captures.pop();
        this.#steps.pop();
        this.#stepGaps.pop();
        this.#fits[this.#fits.length - 1] = false;
        const before = this.#captures[count - 2];
        const timeline = this.#record(capture, lastStep, (capture - before) / (lastStep - this.#steps[count - 2]));
        const moved = this.#line as { intercept: number; period: number };
        return { timeline, previous: this.#established ? moved.intercept + moved.period * (lastStep - 1) : null };
      }
      return { timeline: this.#misfit(capture, at(lastStep + 1)), previous: null };
    }
    // Never more steps than the gap since that frame holds: the line's own error must not count as
    // a step the source left out. A line whose interval is too short (four steps for every three
    // frames, say) would otherwise add a step whenever the frames drift half an interval from it,
    // and so keep fitting them; this way the drift shows, and the line starts again.
    const steps = Math.min(nearest, Math.max(1, Math.round(gap / line.period)));
    const placed = at(lastStep + steps);
    if (Math.abs(capture - placed) > line.period / 2) return { timeline: this.#misfit(capture, placed), previous: null };
    this.#fits = [...this.#fits, true].slice(-MISFIT_WINDOW);
    return { timeline: this.#record(capture, lastStep + steps, gap / steps), previous: null };
  }

  /**
   * A frame off the cadence. Several among the last few are a jump, a new rate or a line gone
   * wrong: start again there. One now and then was held up or hurried on its way: it goes where
   * the line puts it, and the line is left as it was.
   */
  #misfit(capture: number, placed: number): number {
    this.#fits = [...this.#fits, false].slice(-MISFIT_WINDOW);
    if (this.#fits.filter((fit) => !fit).length >= MISFITS) return this.#restart(capture);
    this.#previousOnLine = false;
    return placed;
  }

  /** Adds a frame to the line at `step`; returns its place on the timeline. */
  #record(capture: number, step: number, stepGap: number): number {
    this.#previousOnLine = true;
    this.#stepGaps.push(stepGap);
    if (this.#stepGaps.length > STEP_GAPS) this.#stepGaps.shift();
    this.#captures.push(capture);
    this.#steps.push(step);
    if (this.#captures.length > TIMELINE_FRAMES) {
      this.#captures.shift();
      this.#steps.shift();
    }
    this.#line = fitLine(this.#steps, this.#captures);
    if (this.#captures.length < TIMELINE_MIN_FRAMES || !(this.#line.period > 0)) return capture;
    if (!this.#established) {
      // A stream's frames come a step apart at least as often as not, or every other one (a stream
      // that leaves out every third frame of its source): its interval is not much shorter than
      // the gap that the closest quarter of its frames come at. A line shorter than that has taken
      // a fraction of the cadence for the cadence (frames that came right behind others at its
      // start set the first steps, and the count kept to them), and frames fit such a line
      // wherever they fall: start again from this frame, without the old interval as a guess.
      const gaps = this.#captures.slice(1).map((at, index) => at - this.#captures[index]);
      if (this.#line.period < 0.75 * quantile(gaps, 0.25)) {
        this.#lastPeriod = null;
        return this.#restart(capture);
      }
      this.#established = true;
      this.#generation += 1;
    }
    return this.#line.intercept + this.#line.period * step;
  }

  #restart(capture: number): number {
    if (this.#established && this.#line) this.#lastPeriod = this.#line.period;
    this.#captures = [capture];
    this.#steps = [0];
    this.#stepGaps = [];
    this.#fits = [];
    this.#line = null;
    this.#previousOnLine = true;
    if (this.#established) {
      this.#established = false;
      this.#generation += 1;
    }
    return capture;
  }
}

/** The least-squares line through (x, y). */
function fitLine(xs: readonly number[], ys: readonly number[]): { intercept: number; period: number } {
  const n = xs.length;
  let sumX = 0;
  let sumY = 0;
  for (let index = 0; index < n; index += 1) {
    sumX += xs[index];
    sumY += ys[index];
  }
  const meanX = sumX / n;
  const meanY = sumY / n;
  let covariance = 0;
  let variance = 0;
  for (let index = 0; index < n; index += 1) {
    covariance += (xs[index] - meanX) * (ys[index] - meanY);
    variance += (xs[index] - meanX) ** 2;
  }
  const period = variance > 0 ? covariance / variance : 0;
  return { intercept: meanY - period * meanX, period };
}

function median(values: readonly number[]): number {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

/** The value a fraction `q` of the way through the sorted values. */
function quantile(values: readonly number[], q: number): number {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
}
