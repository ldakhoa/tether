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
//   the line starts again. Nor may most frames be two steps or more apart: a line at a fraction of
//   the cadence (half of it, after a burst of frames that came in pairs) fits every frame within a
//   quarter of the real interval, so it would never re-place a late one, and it starts again. A
//   frame more than half an interval from where the line expects it is placed on the line's step
//   without moving it; three among eight (a pause, a new rate, a line gone wrong) start a new line.
//   A frame within half an interval of the step the frame before took is a newer picture of that
//   step (a source that published a step twice, the second time late): it takes the same place, so
//   that the refresh shows it and passes over the older picture, rather than taking the next step
//   and being passed over itself. A frame that comes right behind one that jumped a step, and
//   nearer to that step, shows that the one before was late: that one moves back to the step it
//   jumped over, one interval before the new one, which takes its step, so that a late frame is
//   shown on the source's cadence rather than where its late stamp put it. Until a line has a dozen
//   frames, frames are placed at their capture times, and their steps are counted from the median
//   gap between them: one step, unless a gap is within a quarter of two median gaps or longer.
//   A simulator publishes a step twice whenever the app's own change follows the display's tick.
//   Such a stream comes with its step (`stepMs`): a frame less than half a step behind the one
//   before is then a second picture of that step from the stream's first frame on. It says nothing
//   about the cadence, neither to a line that is still finding it nor to one that keeps it, and
//   nothing about how late the stream's frames are (below).
//   A gap of more than five frames of the cadence is a pause and starts a new line at once: a host
//   that sends a still picture again to sharpen it does so a tenth of a second apart, and those
//   pictures must not count as late frames of the movement that follows. Nor do they make a line
//   of their own, whose late frames would hold back the answer to the next touch: only more such
//   gaps of one length than a still screen is ever sent again are a stream that has slowed.
// - **The delay.** A frame is due at its place on the timeline plus one delay, the same for all
//   frames. With the smallest delay it is due as soon as it is decoded. For every frame decoded
//   while the loop runs, the presenter notes the refresh that came just before the frame was ready:
//   the frame must not be due at or before that refresh, or that refresh came up empty. A frame
//   moved back to an earlier step notes it again against its new place, and if it was still
//   waiting, against the refresh before the frame that moved it: until then it was due a step
//   later, so it could not be shown on its own step any sooner. The delay meets all of the last ten
//   seconds' requirements but one every ten seconds, plus half a refresh interval: it is the
//   smallest that loses about one or two frames in every 1,200 (a repeat, and a skip when the next
//   one comes). Ordinary unevenness of encoding and decoding (a few ms) is then covered: where a
//   refresh falls among the times frames are ready, the frames ready just before it wait for the
//   next one, so that the frames ready just after it do not miss theirs. A rarer late frame is shown
//   a refresh late and costs the others nothing, and once the late frames are ten seconds old the
//   delay is down again. A source whose frames are late several times a second, or where every
//   frame jitters, sets the delay to cover them, for as long as that goes on. Not while the person's hand is on the device, though (`interacted`, on every touch and
//   key the page sends, and for a second after the last): what they watch then answers their own
//   finger, and a delay that waits for the late frames holds every frame back by most of a refresh
//   to save a repeat a few times a second. So then the delay meets only the last two seconds'
//   requirements, and leaves the latest twelve frames a second of them late by default. A caller can cap this allowance for a stream that needs more
//   smoothing even during input.
//   While the requirements span less than the window, the allowance shrinks with them, but never to
//   nothing: a stream that has just started (a burst of motion after a still screen) leaves its
//   first late frame late, rather than holding the whole burst back for it. The half interval costs
//   nothing, as a frame due anywhere between two refreshes is shown at the second, and it puts due
//   times midway between refreshes, as far as possible from the edges where the smallest unevenness
//   would move a frame to the refresh before or after (for a stream faster than the display, half
//   the stream's interval does the same). The delay rises at once and falls when it can fall by a
//   quarter of a refresh interval or more, so that it does not flutter as requirements come and go.
//   It is bounded to two refresh intervals above the quickest frame's (less for a stream so fast
//   that the frames it would hold back overflow the queue), and a frame later than that bound says
//   nothing about it: it is a stall, not unevenness. Nor does a frame decoded right behind another,
//   catching up after a hiccup. A new timeline starts the requirements afresh: places on a line
//   that did not hold (a source without a cadence fits one now and then, for a few frames) say
//   nothing about how late frames are on the next.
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
  /** How long a requirement on the delay is remembered, in ms. */
  requirementWindowMs?: number;
  /** How many late frames a second the delay leaves late rather than holding every frame back. */
  lateFramesPerSecond?: number;
  /** The same while the person's hand is on the device, when latency comes before smoothness. */
  interactiveLateFramesPerSecond?: number;
  /** How long a requirement counts while the person's hand is on the device, in ms. */
  interactiveRequirementWindowMs?: number;
  /** How long after the last touch or key the person's hand still counts as on the device, in ms. */
  interactiveHoldMs?: number;
  /** How long the quickest frame's delivery is remembered, in ms. */
  baseWindowMs?: number;
  /** How long the loop keeps running after the last frame arrived, in ms. */
  idleStopMs?: number;
}

const DEFAULT_REFRESH_MS = 1000 / 60;
/** Relative interval error within which the source and display have the same cadence. */
const CADENCE_TOLERANCE = 0.05;
/** Minimum spacing for a paint between refreshes, as a fraction of the display interval. */
const EARLY_SPACING = 0.75;
/** A gap within a quarter step of two ticks can be a missing picture. */
const MISSING_STEP_GAP = 1.75;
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
/**
 * So is a shorter one that spans more than this many frames of the stream's cadence. The host sends
 * a still screen's picture again several times, a tenth of a second apart, to sharpen it: those
 * are not steps of a movement, and must not say anything about how late its frames are.
 */
const PAUSE_FRAMES = 5;
/** So is one longer than this, in ms, while no cadence is known. */
const PAUSE_WITHOUT_CADENCE_MS = 80;
/**
 * This many such pauses in a row of one length (within a quarter) are a slower stream, whose own
 * cadence then counts. A still screen is sent again fewer times than that after each change.
 */
const SLOWER_AFTER_PAUSES = 10;
/** Frames a line needs before it is checked for a fraction of the cadence. */
const ALIAS_CHECK_FRAMES = 24;
/** The least fall of the delay, in refresh intervals. */
const FALL_REFRESHES = 0.25;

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
 * The requirement that all recent samples meet but a few: samples newer than a window, and the
 * one after the `allowance` largest, the allowance being so many a second of the time the samples
 * span (at most the window), rounded down but never less than one. Null when there are no more
 * samples than the allowance.
 */
class Allowance {
  readonly #window: number;
  #samples: Sample[] = [];

  constructor(windowMs: number) {
    this.#window = windowMs;
  }

  add(t: number, value: number): void {
    this.#forget(t);
    this.#samples.push({ t, value });
  }

  /** `windowMs` can be shorter than the window the samples are kept for, never longer. */
  value(now: number, allowedPerSecond: number, at = now, windowMs = this.#window): number | null {
    this.#forget(now);
    const window = Math.min(windowMs, this.#window);
    // A prediction must leave samples that still matter now in the window.
    let start = 0;
    while (start < this.#samples.length && this.#samples[start].t < at - window) start += 1;
    if (start === this.#samples.length) return null;
    const perMs = Math.max(0, allowedPerSecond) / 1000;
    const allowance = Math.max(1, Math.floor(perMs * Math.min(window, at - this.#samples[start].t)));
    if (allowance >= this.#samples.length - start) return null;
    // The largest `allowance + 1` values in one pass, largest first.
    const top: number[] = [];
    for (let i = start; i < this.#samples.length; i++) {
      const value = this.#samples[i].value;
      if (top.length > allowance && value <= top[top.length - 1]) continue;
      let index = top.length;
      while (index > 0 && top[index - 1] < value) index -= 1;
      top.splice(index, 0, value);
      if (top.length > allowance + 1) top.pop();
    }
    return top[allowance];
  }

  clear(): void {
    this.#samples = [];
  }

  #forget(now: number): void {
    let drop = 0;
    while (drop < this.#samples.length && this.#samples[drop].t < now - this.#window) drop += 1;
    if (drop > 0) this.#samples.splice(0, drop);
  }
}

export class Presenter<T> {
  readonly #maxQueue: number;
  readonly #maxAddedRefreshes: number;
  readonly #margin: number;
  readonly #idleStop: number;
  readonly #lateAllowed: number;
  readonly #interactiveLateAllowed: number;
  readonly #interactiveHold: number;
  readonly #interactiveWindow: number;
  readonly #requirementWindow: number;
  #queue: QueuedFrame<T>[] = [];

  // The smoothed timeline: recent frames' capture times (ms on the host's clock) and their number
  // on the cadence, counted from the line's first frame.
  #captures: number[] = [];
  #steps: number[] = [];
  /** Recent gaps between frames, each divided by the steps it spans: their median is a step. */
  #stepGaps: number[] = [];
  /** The interval of the last trusted line, a first guess for the next. */
  #lastPeriod: number | null = null;
  /** Pauses in a row, of one length, that were only long for the stream's cadence. */
  #shortPauses = 0;
  /** The last of them, in ms. */
  #shortPause = 0;
  /** For the last few frames, whether each was on the line's cadence. */
  #fits: boolean[] = [];
  #line: { intercept: number; period: number } | null = null;
  /** Whether the line has enough frames to place frames by. */
  #established = false;
  /** Whether the frame before went on the line (rather than being placed off its cadence). */
  #previousOnLine = false;
  /** The interval of a source that can publish a step twice, else 0. */
  #stepMs = 0;
  /** The capture time of the frame before, as given. */
  #previousUs: number | null = null;
  /** Counts timelines: the delay and its requirements are worked out afresh for each. */
  #generation = 0;

  // Refreshes.
  #refreshGaps: number[] = [];
  #refreshMs = DEFAULT_REFRESH_MS;
  #lastRefresh: number | null = null;
  #submitted = false;
  #lastDrawMs = -Infinity;
  /** The place on the timeline of the picture painted last. */
  #paintedMs = -Infinity;

  // The delay. A frame is due at its place on the timeline plus an offset, which also holds the
  // difference between the host's clock and the page's and the time it takes a frame to arrive.
  readonly #requirements: Allowance;
  /** How soon after its place on the timeline a frame was ready, at the quickest. */
  readonly #base: WindowMinimum;
  /** The offset in use, which ignores small falls. */
  #held: number | null = null;
  #lastFrameAt = -Infinity;
  /** The refresh the frame before had to miss, if it noted a requirement: it may move back. */
  #previousMissed: number | null = null;
  /** When the person last touched or typed on the device. */
  #interactedAt = -Infinity;
  #interactionAllowance = 0;

  constructor({
    maxQueue = 3,
    maxAddedDelayRefreshes = 2,
    marginRefreshes = 0.5,
    requirementWindowMs = 10_000,
    lateFramesPerSecond = 0.1,
    interactiveLateFramesPerSecond = 12,
    interactiveHoldMs = 1000,
    interactiveRequirementWindowMs = 2000,
    baseWindowMs = 2000,
    idleStopMs = 250,
  }: PresenterOptions = {}) {
    this.#maxQueue = Math.max(1, maxQueue);
    this.#maxAddedRefreshes = maxAddedDelayRefreshes;
    this.#margin = marginRefreshes;
    this.#idleStop = idleStopMs;
    this.#lateAllowed = lateFramesPerSecond;
    this.#interactiveLateAllowed = Math.max(lateFramesPerSecond, interactiveLateFramesPerSecond);
    this.#interactiveHold = interactiveHoldMs;
    this.#interactiveWindow = interactiveRequirementWindowMs;
    this.#requirementWindow = requirementWindowMs;
    this.#requirements = new Allowance(Math.max(requirementWindowMs, interactiveRequirementWindowMs));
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
   * The person touched or typed on the device at `nowMs`. From now until a while after the last
   * such call, what the screen shows answers their own hand, so the delay puts latency first.
   * A stream can limit the number of late frames per second it accepts during input.
   */
  interacted(nowMs: number, limit = this.#interactiveLateAllowed): void {
    this.#interactedAt = nowMs;
    this.#interactionAllowance = Math.max(this.#lateAllowed, Math.min(limit, this.#interactiveLateAllowed));
  }

  /**
   * A frame came out of the decoder at `nowMs`. `hidden` says the page gets no animation frames
   * now: then only the newest frame is kept. `stepMs` is the interval of a source that can publish
   * a step twice (a simulator), 0 for any other. Returns the frames it pushed out, to be closed as
   * skipped.
   */
  add(
    captureUs: number, value: T, nowMs: number,
    { hidden = false, stepMs = 0 }: { hidden?: boolean; stepMs?: number } = {},
  ): QueuedFrame<T>[] {
    const generation = this.#generation;
    this.#stepMs = stepMs;
    const { timeline, previous, second } = this.#follow(captureUs / 1000);
    if (this.#generation !== generation) {
      this.#held = null;
      this.#requirements.clear();
    }
    // This frame showed that the one before it was late: if that one still waits, it moves back
    // to its own step, so that the two are not due at the same refresh.
    const waiting = this.#queue[this.#queue.length - 1];
    const movedBack = previous !== null && waiting !== undefined && waiting.captureUs === this.#previousUs;
    if (movedBack) waiting.timelineMs = previous;
    this.#previousUs = captureUs;
    // A frame ready right after the one before is catching up after a hiccup: after the first of
    // such a burst, its lateness says nothing new. Nor does the second picture of a step, whose
    // refresh has the first: a delay that waited for it would hold every step back.
    const catchingUp = second || nowMs - this.#lastFrameAt < this.#marginMs();
    this.#lastFrameAt = nowMs;
    this.#base.add(nowMs, nowMs - timeline);
    // The refresh just before this frame was ready came up empty if the frame was due by then.
    // Only while the page refreshes: after a pause that refresh is stale and says nothing. And
    // only within the delay's bound: a frame later than that is a stall.
    const last = this.#lastRefresh;
    const base = this.#base.value(nowMs) ?? 0;
    const note = (missed: number, place: number) => {
      if (missed - place + this.#marginMs() <= base + this.#maxAddedMs()) this.#requirements.add(nowMs, missed - place);
    };
    // The frame before, moved back a step, had to miss the same refresh from an earlier place: to
    // be shown there it needed that much more delay. While it still waited, it was on its own step
    // only from now on: until this frame came it was due a step later, so it also missed every
    // refresh since it was ready.
    if (previous !== null && this.#previousMissed !== null) {
      note(movedBack && last !== null ? Math.max(last, this.#previousMissed) : this.#previousMissed, previous);
    }
    this.#previousMissed = null;
    if (!hidden && !catchingUp && this.#established && last !== null && nowMs - last <= 1.5 * this.#refreshMs) {
      note(last, timeline);
      this.#previousMissed = last;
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
   * A desynchronized canvas can start painting between refreshes. Only do this when
   * the source is keeping pace with the display and one picture is due at the next
   * refresh. A picture due at the previous refresh may still be in front of it.
   */
  #earlyIndex(nowMs: number): 0 | 1 | null {
    if (this.#submitted || !this.#queue.length || this.#lastRefresh === null || !this.#matchesRefresh()
      || this.#base.value(nowMs) === null) return null;
    // After a missing step the next arrival can still move this picture back a step.
    const count = this.#steps.length;
    if (this.#steps[count - 1] - this.#steps[count - 2] > 1) return null;
    const next = this.#lastRefresh + this.#refreshMs;
    if (nowMs >= next) return null;
    const offset = this.#offset(nowMs);
    const dueThrough = next - offset;
    if (this.#queue[0].timelineMs > dueThrough) return null;
    let index: 0 | 1 = 0;
    if (this.#queue.length === 2 && this.#queue[1].timelineMs - this.#queue[0].timelineMs < this.#refreshMs / 2) {
      // Two pictures of the same step: the newer one has all that the older one shows.
      index = 1;
    } else if (this.#queue.length > 1 && this.#queue[1].timelineMs <= dueThrough) {
      // Input can delay delivery until just after a refresh. If its picture
      // and the next one then arrive together, the first already missed its
      // slot. Paint the second now instead of waiting a full refresh to skip
      // the first. Both must have arrived in this interval. In its last
      // quarter the callback is close enough to let it settle the queue.
      if (nowMs - this.#interactedAt >= this.#interactiveHold || this.#queue.length !== 2
        || this.#queue[0].readyMs < this.#lastRefresh || nowMs - this.#lastRefresh > this.#refreshMs * EARLY_SPACING
        || this.#queue[0].timelineMs + offset > this.#lastRefresh
        || this.#queue[1].timelineMs - this.#queue[0].timelineMs < this.#refreshMs * EARLY_SPACING) return null;
      index = 1;
    }
    // When a late sample expires, the delay can fall by a whole refresh. Don't
    // reserve it for a picture that is already overdue or will be by the time
    // the callback runs. A newer arrival may take its place at that refresh.
    const overdueAt = this.#lastRefresh - this.#queue[index].timelineMs;
    if (offset <= overdueAt) return null;
    if ((this.#base.value(nowMs) ?? 0) <= overdueAt
      && this.#offset(nowMs, next + this.#marginMs()) <= overdueAt) return null;
    return index;
  }

  /**
   * The waiting picture to paint because it renews the one painted last. A simulator can publish its
   * display's tick and, a few milliseconds later, what the app made of a touch. The page would show
   * the tick, and pass over the answer when the next tick comes. So while the person's hand is on
   * the device, the answer is painted when it comes: over its tick, or for the next refresh when
   * the display has shown the tick. There it takes no refresh from the next tick, which shows the
   * answer as well: that one is painted instead of it, or over it, as soon as it is due.
   *
   * On a screen that was still, the first pictures are the answer to the touch, and there is no
   * rhythm yet that painting could disturb: then the newest is painted at once, whatever waits.
   */
  #renewal(nowMs: number): number | null {
    if (!this.#queue.length || this.#lastRefresh === null || nowMs - this.#interactedAt >= this.#interactiveHold) return null;
    if (!this.#established) return this.#queue.length - 1;
    if (!this.#matchesRefresh() || this.#base.value(nowMs) === null) return null;
    const next = this.#lastRefresh + this.#refreshMs;
    if (nowMs >= next) return null;
    const due = (index: number) => this.#queue[index].timelineMs + this.#offset(nowMs) <= next;
    if (this.#submitted) {
      return this.#queue.length === 1 && (this.#samePlace(this.#queue[0]) || due(0)) ? 0 : null;
    }
    if (this.#queue.length > 2 || !this.#samePlace(this.#queue[0])) return null;
    return this.#queue.length === 2 && due(1) ? 1 : 0;
  }

  /** Whether a frame is on the step of the picture painted last. */
  #samePlace(frame: QueuedFrame<T>): boolean {
    return Math.abs(frame.timelineMs - this.#paintedMs) < this.#refreshMs / 2;
  }

  earlyDelayMs(nowMs: number): number | null {
    const renewal = this.#renewal(nowMs);
    if (this.#submitted && renewal !== null) return 0;
    if (renewal === null && this.#earlyIndex(nowMs) === null) return null;
    // Don't follow a late frame with a second paint only a few milliseconds later.
    return Math.max(0, this.#lastDrawMs + this.#refreshMs * EARLY_SPACING - nowMs);
  }

  takeEarly(nowMs: number): { show: QueuedFrame<T>; skipped: QueuedFrame<T>[] } | null {
    const index = this.#renewal(nowMs) ?? this.#earlyIndex(nowMs);
    if (index === null) return null;
    // A picture painted over another one goes to the display with it, so the spacing stays.
    if (!this.#submitted) {
      if (nowMs < this.#lastDrawMs + this.#refreshMs * EARLY_SPACING) return null;
      this.#lastDrawMs = nowMs;
    }
    const skipped = this.#queue.splice(0, index);
    const show = this.#queue.shift()!;
    this.#paintedMs = show.timelineMs;
    this.#submitted = true;
    return { show, skipped };
  }

  #matchesRefresh(): boolean {
    return this.#established && this.#line !== null
      && Math.abs(this.#line.period - this.#refreshMs) <= this.#refreshMs * CADENCE_TOLERANCE;
  }

  /**
   * A late capture can round up to the next step. If it still arrived in time for
   * the empty refresh, waiting for the following picture to correct the fit would
   * cost both a repeat and a skip. Keep the fit intact for that next arrival.
   */
  #canFillGap(dueThrough: number): boolean {
    if (this.#queue.length !== 1 || !this.#previousOnLine || !this.#line || !this.#matchesRefresh()) return false;
    const last = this.#steps.length - 1;
    const period = this.#line.period;
    return this.#steps[last] - this.#steps[last - 1] === 2
      && this.#captures[last] - this.#captures[last - 1] < MISSING_STEP_GAP * period
      && this.#queue[0].timelineMs <= dueThrough + period;
  }

  /**
   * A refresh: its animation frame's `timestampMs`, and the page's clock now. Shows the newest due
   * frame and passes over the older ones.
   */
  refresh(timestampMs: number, nowMs: number = timestampMs): RefreshDecision<T> {
    const occupied = this.#submitted && this.#lastRefresh !== null
      && timestampMs - this.#lastRefresh < this.#refreshMs * 1.5;
    this.#submitted = false;
    if (this.#lastRefresh !== null) {
      const gap = timestampMs - this.#lastRefresh;
      if (gap > 0 && gap < 100) {
        this.#refreshGaps.push(gap);
        if (this.#refreshGaps.length > REFRESH_SAMPLES) this.#refreshGaps.shift();
        this.#refreshMs = median(this.#refreshGaps);
      }
    }
    this.#lastRefresh = timestampMs;
    if (occupied) return { show: null, skipped: [] };
    const offset = this.#offset(nowMs);
    let newest = -1;
    if (this.#base.value(nowMs) === null) {
      // No picture has come for so long that nothing says any more how the capture times relate to
      // the page's clock (a page that did not refresh meanwhile). What waits is long due.
      newest = this.#queue.length - 1;
    } else {
      for (let index = 0; index < this.#queue.length; index += 1) {
        if (this.#queue[index].timelineMs + offset <= timestampMs) newest = index;
      }
    }
    if (newest < 0 && this.#queue.length) {
      // On the first picture after an idle screen, the earliest delivery estimate
      // can be the decode time itself, between the refresh stamp and this callback.
      // Nothing is playing yet, so there is no reason to wait another refresh.
      const first = this.#queue.length === 1 && this.#captures.length === 1 && nowMs - this.#lastDrawMs >= this.#idleStop;
      // A full queue must also show its oldest picture before a new one pushes it out.
      if (first || this.#queue.length >= this.#maxQueue) newest = 0;
      else if (this.#canFillGap(timestampMs - offset)) {
        newest = 0;
        // If the next capture confirms the late step, keep the same timing
        // sample as a queued correction. Recurring close calls still need
        // smoothing even when this individual picture made the deadline.
        if (this.#previousMissed !== null) this.#previousMissed = timestampMs;
      }
    }
    if (newest < 0) return { show: null, skipped: [] };
    this.#lastDrawMs = nowMs;
    const taken = this.#queue.splice(0, newest + 1);
    const show = taken.pop() as QueuedFrame<T>;
    this.#paintedMs = show.timelineMs;
    return { show, skipped: taken };
  }

  /** Whether the animation-frame loop should keep running: frames wait, or one came lately. */
  wantsRefresh(nowMs: number): boolean {
    return this.#queue.length > 0 || nowMs - this.#lastFrameAt < this.#idleStop;
  }

  /** Forgets the stream (a new stream, a new display): returns the waiting frames to discard. */
  clear(): QueuedFrame<T>[] {
    this.#submitted = false;
    this.#lastDrawMs = -Infinity;
    this.#paintedMs = -Infinity;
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
    this.#previousMissed = null;
    this.#base.clear();
    this.#lastFrameAt = -Infinity;
    this.#interactedAt = -Infinity;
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

  /** A frame is due at its place on the timeline plus this. Looking ahead never changes the held delay. */
  #offset(nowMs: number, at = nowMs): number {
    const base = this.#base.value(nowMs);
    if (base === null) return 0;
    const interactive = at - this.#interactedAt < this.#interactiveHold;
    const requirement = interactive
      ? this.#requirements.value(nowMs, this.#interactionAllowance, at, this.#interactiveWindow)
      : this.#requirements.value(nowMs, this.#lateAllowed, at, this.#requirementWindow);
    const wanted = Math.min(
      requirement === null ? base : Math.max(base, requirement + this.#marginMs()),
      base + this.#maxAddedMs(),
    );
    // Rise at once; fall once it can fall by a quarter of a refresh interval, so that the delay
    // does not flutter as requirements come and go and move due times back and forth across a
    // refresh.
    const held = this.#held;
    const delay = held === null || wanted > held || wanted <= held - FALL_REFRESHES * this.#refreshMs ? wanted : held;
    if (at === nowMs) this.#held = delay;
    return Math.min(delay, base + this.#maxAddedMs());
  }

  /**
   * Takes in a capture time (ms on the host's clock) and returns its place on the smoothed
   * timeline, and, when this frame shows that the frame before it was late, the place that frame
   * moves back to. `second` says that it is a second picture of the step before.
   */
  #follow(capture: number): { timeline: number; previous: number | null; second?: boolean } {
    const count = this.#captures.length;
    if (count === 0) return { timeline: this.#restart(capture), previous: null };
    const lastCapture = this.#captures[count - 1];
    const lastStep = this.#steps[count - 1];
    const gap = capture - lastCapture;
    if (gap <= 0 || gap > PAUSE_MS) {
      this.#shortPauses = 0;
      return { timeline: this.#restart(capture), previous: null };
    }
    const line = this.#line;
    const cadence = this.#established && line ? line.period : this.#lastPeriod;
    if (gap <= (cadence === null ? PAUSE_WITHOUT_CADENCE_MS : PAUSE_FRAMES * cadence)) {
      this.#shortPauses = 0;
    } else {
      const alike = Math.abs(gap - this.#shortPause) <= this.#shortPause / 4;
      this.#shortPauses = alike ? this.#shortPauses + 1 : 1;
      this.#shortPause = gap;
      if (cadence !== null || this.#shortPauses < SLOWER_AFTER_PAUSES) {
        const timeline = this.#restart(capture);
        if (this.#shortPauses >= SLOWER_AFTER_PAUSES) this.#lastPeriod = null;
        return { timeline, previous: null };
      }
    }
    const second = gap < this.#stepMs / 2;
    if (!this.#established || !line) {
      if (second) return { timeline: lastCapture, previous: null, second };
      // Steps on the cadence between frames: the gap in typical gaps, the median of the recent
      // ones (which resists uneven delivery), or the last line's interval, or for the second frame
      // its own gap. One step, unless the gap is within a quarter step of two typical gaps or
      // longer: a line that starts by counting uneven gaps as several steps can settle on a wrong
      // interval that the frames still fit within half a step (seven steps for six frames, say),
      // while a stream that leaves out every third frame of its source has gaps of one and two
      // steps. Until the line is trusted its frames are counted afresh with every new typical gap,
      // so that the first few, counted before there was one, do not stay a step off.
      const typical = this.#stepGaps.length >= 3 ? median(this.#stepGaps) : this.#lastPeriod ?? gap;
      const stepsFor = (span: number) => (span > MISSING_STEP_GAP * typical ? Math.round(span / typical) : 1);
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
      // Otherwise the source published this step twice, the second time late (or sent one frame
      // more than its cadence): this frame is the newer picture of the step the one before took,
      // and goes there without taking it, so that a refresh shows it and passes over the older
      // one. On the next step it would be due with the next frame and passed over itself.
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
      // A slow stretch can fit a longer interval than the display's. When the
      // source speeds up, dropping every few pictures as duplicates keeps that
      // slow fit alive indefinitely. A gap larger than half a step contradicts
      // the duplicate, unless the previous picture jumped a step (handled above).
      if (!jumped && gap > line.period / 2 && line.period > this.#refreshMs * (1 + CADENCE_TOLERANCE)) {
        return { timeline: this.#restart(capture), previous: null };
      }
      if (second) return { timeline: at(lastStep), previous: null, second };
      return { timeline: this.#misfit(capture, at(lastStep)), previous: null };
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
    } else if (this.#captures.length >= ALIAS_CHECK_FRAMES) {
      // A line whose frames are mostly two steps apart or more has taken a fraction of the cadence
      // for the cadence (frames that came in pairs while it started): every frame fits it within a
      // quarter of the real interval, its steps drift against the frames, and a late frame is
      // never re-placed. Start again from this frame, without its interval as a guess. A stream
      // that leaves out every other frame of its source starts again too, at the slower rate.
      const increments = this.#steps.slice(1).map((step, index) => step - this.#steps[index]);
      if (median(increments) >= 2) {
        this.#lastPeriod = null;
        return this.#restart(capture);
      }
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
