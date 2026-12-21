// A timeline of the video the page shows, for measuring how smoothly it shows it. Active only
// when the address has `?bench`: otherwise `bench` is null, nothing is recorded and no
// animation-frame loop runs, so the calls the page makes (`bench?.frameDrawn(...)`) cost a null
// check. When active it is also `globalThis.tetherBench`, and `tetherBench.report(fromMs, toMs)`
// summarises a window (see README.md, "Measuring the stream").
//
// The page tells it what happened to each video frame, by the frame's `captureTimeUs`:
//
//   frameReceived   the frame's bytes arrived from the socket (Connection)
//   frameDecoded    the decoder returned it (Mirror, or later a worker)
//   frameDrawn      it was drawn on the page's surface, at or before a refresh (Mirror)
//   frameSkipped    it was decoded and passed over for a newer one at a refresh (Mirror)
//   frameDropped    the page threw it away, and why
//
// and the animation frames (`requestAnimationFrame`) tell it which video frame each refresh
// shows. Nothing here depends on where decoding or drawing happens, only on these calls being
// made with the frame's `captureTimeUs` and the page's clock (`performance.now()`). A frame
// drawn in an animation frame names that refresh's timestamp, so it counts as shown by that
// refresh whichever of the page's animation-frame callbacks runs first.
//
// Times are milliseconds on the page's `performance.now()` clock unless a name ends in `Us`.
// All buffers are bounded: the newest records win.

/** Why a frame never reached the screen. */
export type DropCause = 'waiting' | 'queue' | 'error' | 'reset' | 'displaySwitch' | 'streamReplaced';

interface FrameRecord {
  captureUs: number;
  bytes: number;
  keyframe: boolean;
  arrivedMs: number;
  /** When the host captured the frame, on the page's clock; undefined before the clock is known. */
  captureMs?: number;
  decodedMs?: number;
  drawnMs?: number;
  /** When it was passed over for a newer frame at a refresh. */
  skippedMs?: number;
  droppedMs?: number;
  dropCause?: DropCause;
  /** The presenter's added delay when it drew the frame, in ms. */
  delayMs?: number;
  /** How much fine detail the decoded picture holds (see `Bench.frameSharpness`). */
  sharpness?: number;
  /** The decoded picture's size in pixels, "width x height". */
  size?: string;
  /** The mean brightness of the region `sharpness` reads, 0 to 255. */
  luma?: number;
}

interface Refresh {
  /** The animation frame's timestamp. */
  t: number;
  /** When the recorder's animation callback actually ran, absent on older traces. */
  callbackMs?: number;
  /** `captureTimeUs` of the last video frame drawn before it, or null when none was yet. */
  shown: number | null;
}

interface LongTask {
  start: number;
  duration: number;
}

/**
 * Why a model frame was never painted: its stream was replaced, the queue was full, its PNG did
 * not decode, or a newer frame was already due at the refresh that would have shown it (a page
 * slower than the host's 60 steps a second, or one that stalled).
 */
type ModelDiscardCause = 'streamReplaced' | 'queue' | 'decodeError' | 'late';

interface ModelFrameRecord {
  streamId: number;
  sequence: number;
  settled: boolean;
  display?: 'cover' | 'inner';
  hingeAngle?: number;
  wireBytes: number;
  bytes: number;
  arrivedMs: number;
  /** When the host asked for the shell to be shown, on its animation clock (protocol version 7). */
  presentationUs?: number;
  decodeMs?: number;
  decodedMs?: number;
  ackMs?: number;
  paintedMs?: number;
  refreshMs?: number;
  discard?: ModelDiscardCause;
  queueSize?: number;
}

interface TimedEvent {
  t: number;
}

/** A video frame drawn on the Duo's 3D model: the main thread's time to upload it and to paint. */
interface ModelVideoRecord {
  t: number;
  uploadMs: number;
  paintMs: number;
}

/** The 3D model's screen changed between showing a picture and showing black. */
interface ScreenState {
  t: number;
  black: boolean;
}

/** One fold of a foldable, from the page's request to the settled picture on the new screen. */
export interface FoldFigures {
  requestMs: number;
  /** From the request to the stream's switch to the other screen; null when it did not switch. */
  switchMs: number | null;
  /** From the request to the first picture of the new screen drawn. */
  firstPictureMs: number | null;
  /** How long the 3D model showed its active screen black after the request. */
  blackMs: number;
  /**
   * From the request to the first picture of the new screen at the size it settles at and with at
   * least 85 % of the detail of its settled pictures, detail being sharpness over brightness so
   * that the screen fading in does not count as blur.
   */
  sharpMs: number | null;
  /** The first new picture's detail as a share of the settled pictures'. */
  firstSharpness: number | null;
}

export interface Distribution {
  median: number;
  p95: number;
  p99: number;
  max: number;
  mean: number;
  stddev: number;
}

/** What `report` returns. Every figure is defined in README.md, "Measuring the stream". */
export interface BenchReport {
  window: { fromMs: number; toMs: number; seconds: number };
  rates: {
    /** Video frames a second whose bytes arrived in the window. */
    received: number;
    /** ... that the decoder returned. */
    decoded: number;
    /** ... that were drawn. */
    drawn: number;
    /** Refreshes a second that showed a video frame not shown by the previous refresh. */
    presented: number;
    /** Animation frames a second, whatever they showed. */
    animationFrames: number;
    /** Display refresh slots a second: animation frames plus the refreshes a busy page missed. */
    refreshes: number;
  };
  /**
   * Refresh slots that showed the same video frame as the one before while the stream was live,
   * the slots a busy main thread missed included; their share of all slots; how many a stream
   * with fewer frames than slots forces; and the rest.
   */
  repeated: { count: number; share: number; forced: number; excess: number; missed: number };
  /** Frames drawn and replaced by a newer one before any refresh showed them. */
  overwritten: number;
  /**
   * Frames decoded and passed over at a refresh for a newer one (a stream faster than the
   * display, or catching up after a pause). Not drops: nothing was wrong with them.
   */
  skipped: number;
  dropped: {
    waiting: number;
    queue: number;
    error: number;
    reset: number;
    displaySwitch: number;
    streamReplaced: number;
    total: number;
    keyframeRequests: number;
    decoderResets: number;
    /** Frames that arrived at least a second before the window's end and were neither decoded nor dropped. */
    vanished: number;
  };
  /**
   * What drawing each frame the moment the decoder returns it would have shown, worked out from
   * the same timeline (the page does not do this): every refresh slot is an interval, and the
   * frames whose decoding finished in it would all have been drawn at its end. A slot is
   * `delivering` when a frame was decoded in it, or when the frames decoded just before and just
   * after it are at most `LIVE_WINDOW_MS` apart: a still second between two frames is not. An
   * empty delivering slot is a repeat; each frame beyond the first in a slot is overwritten before
   * any refresh showed it. `forced` is how many repeats the stream's own rate forces (fewer
   * decodes than delivering slots). `pageRepeated` is the page's own repeats over the same slots,
   * to compare with `repeated` (the page's `repeated` figure above counts the 250 ms after the
   * last frame of a still second too). `overwritten` plus `skipped` compare with the page's.
   */
  onArrival: { slots: number; deliveringSlots: number; forced: number; repeated: number; overwritten: number; pageRepeated: number };
  /**
   * Gaps between the capture times of consecutive frames received in the window, in ms: how
   * evenly the device delivered the frames the host sent (a real device's capture time is when
   * its picture reached the host). A frame the host replaced or dropped widens a gap.
   */
  sourceGapMs: Distribution | null;
  /** The presenter's added delay at each drawn frame; null when the page did not report it. */
  addedDelayMs: { median: number; p95: number; max: number; thirds: (number | null)[]; bySecond: (number | null)[] } | null;
  /** Gaps between the refreshes that presented consecutive new frames, in ms. */
  presentationInterval: Distribution | null;
  displaySwitches: { formatMs: number; pictureGapMs: number | null; repeats: number | null }[];
  /** Each fold the page asked for in the window. */
  folds: FoldFigures[];
  /**
   * The main thread's time for each video frame drawn on the Duo's 3D model: uploading the
   * picture to its texture (with its mipmaps), and painting the model. Null when none was drawn.
   */
  modelVideo: { uploadMs: Distribution | null; paintMs: Distribution | null } | null;
  /** The main judder figure: |gap in presentation time - gap in capture time|, in ms. */
  cadenceError: { mean: number; p95: number; p99: number; max: number; samples: number } | null;
  /** The same for consecutive refresh slots, repeats and missed refreshes included. */
  slotCadenceError: { mean: number; p95: number; p99: number; max: number; samples: number } | null;
  latencyMs: {
    /** Host capture to drawn. */
    toDraw: { median: number; p95: number } | null;
    /** Host capture to the refresh that showed it. */
    toPresent: { median: number; p95: number } | null;
    /** The median of `toPresent` over each third of the window, to show a latency that grows. */
    toPresentThirds: (number | null)[];
    /**
     * For each frame presented, how much later the refresh that showed it came than the first
     * refresh after the decoder returned it, which is when drawing it on arrival would have shown
     * it: the delay the page's pacing adds. Median, 95th percentile and mean.
     */
    overArrival: { median: number; p95: number; mean: number } | null;
  };
  stageMs: {
    /** Bytes arrived to the decoder's output. */
    arrivalToDecoded: { median: number; p95: number } | null;
    /** Decoder's output to the draw, which can precede the refresh that shows it. */
    decodedToDrawn: { median: number; p95: number } | null;
  };
  mainThread: {
    longTasks: number;
    longTaskTotalMs: number;
    longTaskMaxMs: number;
    animationFrameIntervalP95Ms: number | null;
    animationFrameIntervalMaxMs: number | null;
  };
  bitrateMbps: number;
  /** The Duo's 3D model; null when no model frame arrived in the window. */
  model: {
    frames: number;
    /** Frames a second across the intervals between moving model frames. */
    fpsDuringMotion: number | null;
    paintedDuringMotion: number;
    /**
     * Gaps between the refreshes that painted consecutive shells while the model moved, from the
     * first moving shell painted to the settled one; null without such a gap.
     */
    paintIntervalMsInMotion: { median: number; p95: number; max: number; count: number } | null;
    /** Refreshes while the model moved that showed the same shell again, missed ones included. */
    repeatedRefreshesInMotion: number;
    /** Shells painted a second while the model moved. */
    paintsPerSecondInMotion: number | null;
    movingFrames: number;
    movingDiscards: Record<ModelDiscardCause, number>;
    peakShellQueue: number;
    wireBytesPerSecondDuringMotion: number | null;
    arrivalToDecodeMs: ReturnType<typeof medianAndP95>;
    decodeToAckMs: ReturnType<typeof medianAndP95>;
    ackToPaintMs: ReturnType<typeof medianAndP95>;
    bytesPerSecond: number;
    pngBytesMedian: number;
    pngDecodeMs: { median: number; p95: number; max: number } | null;
    painted: number;
    arrivalToPaintMs: { median: number; p95: number } | null;
  } | null;
}

export interface BenchSnapshot {
  frames: FrameRecord[];
  refreshes: Refresh[];
  longTasks: LongTask[];
  modelFrames: ModelFrameRecord[];
  keyframeRequests: number[];
  decoderResets: number[];
  displaySwitches?: number[];
  foldRequests?: number[];
  screenStates?: ScreenState[];
  modelVideo?: ModelVideoRecord[];
}

/** A refresh counts as having the stream live when a frame arrived within this long before it. */
export const LIVE_WINDOW_MS = 250;
/** How many parts a `thirds` figure divides the window into. */
const THIRDS = 3;
/** A frame that arrived this long before the window's end and still has no outcome vanished. */
export const VANISHED_AFTER_MS = 1000;

const FRAME_CAPACITY = 1 << 14;
const REFRESH_CAPACITY = 1 << 15;
const EVENT_CAPACITY = 1 << 12;

/** A list that keeps the newest `capacity` entries. */
export class Ring<T> {
  readonly #capacity: number;
  #items: T[] = [];
  #start = 0;

  constructor(capacity: number) {
    this.#capacity = capacity;
  }

  get length(): number {
    return this.#items.length;
  }

  /** Adds an entry; returns the one it pushed out, if any. */
  push(item: T): T | undefined {
    if (this.#items.length < this.#capacity) {
      this.#items.push(item);
      return undefined;
    }
    const evicted = this.#items[this.#start];
    this.#items[this.#start] = item;
    this.#start = (this.#start + 1) % this.#capacity;
    return evicted;
  }

  /** The newest entry. */
  last(): T | undefined {
    if (this.#items.length === 0) return undefined;
    return this.#items[(this.#start + this.#items.length - 1) % this.#items.length];
  }

  /** Oldest first. */
  toArray(): T[] {
    return [...this.#items.slice(this.#start), ...this.#items.slice(0, this.#start)];
  }

  clear(): void {
    this.#items = [];
    this.#start = 0;
  }
}

// MARK: Arithmetic (pure, tested under Node)

/**
 * The `fraction` quantile of `values` (any order) by linear interpolation between the closest
 * ranks (the "type 7" definition most tools use); 0 is the minimum, 1 the maximum. NaN for no values.
 */
export function quantile(values: readonly number[], fraction: number): number {
  if (values.length === 0) return NaN;
  const sorted = [...values].sort((a, b) => a - b);
  const position = Math.min(Math.max(fraction, 0), 1) * (sorted.length - 1);
  const below = Math.floor(position);
  const above = Math.ceil(position);
  return sorted[below] + (sorted[above] - sorted[below]) * (position - below);
}

export function mean(values: readonly number[]): number {
  return values.length === 0 ? NaN : values.reduce((sum, value) => sum + value, 0) / values.length;
}

/** Population standard deviation. */
export function stddev(values: readonly number[]): number {
  if (values.length === 0) return NaN;
  const centre = mean(values);
  return Math.sqrt(mean(values.map((value) => (value - centre) ** 2)));
}

export function distribution(values: readonly number[]): Distribution | null {
  if (values.length === 0) return null;
  return {
    median: quantile(values, 0.5),
    p95: quantile(values, 0.95),
    p99: quantile(values, 0.99),
    max: Math.max(...values),
    mean: mean(values),
    stddev: stddev(values),
  };
}

function errorFigures(values: readonly number[]): { mean: number; p95: number; p99: number; max: number; samples: number } | null {
  if (values.length === 0) return null;
  return {
    mean: mean(values), p95: quantile(values, 0.95), p99: quantile(values, 0.99), max: Math.max(...values), samples: values.length,
  };
}

export function medianAndP95(values: readonly number[]): { median: number; p95: number } | null {
  return values.length === 0 ? null : { median: quantile(values, 0.5), p95: quantile(values, 0.95) };
}

const inWindow = (t: number | undefined, from: number, to: number): t is number =>
  t !== undefined && t >= from && t < to;

/** The median of the samples in each of `parts` equal parts of the window; null for a part with none. */
function partMedians(samples: ReadonlyArray<{ t: number; value: number }>, from: number, to: number, parts: number): (number | null)[] {
  const buckets: number[][] = Array.from({ length: parts }, () => []);
  for (const { t, value } of samples) {
    if (!inWindow(t, from, to)) continue;
    buckets[Math.min(parts - 1, Math.floor(((t - from) / (to - from)) * parts))].push(value);
  }
  return buckets.map((bucket) => (bucket.length === 0 ? null : quantile(bucket, 0.5)));
}

/**
 * Summarises a window of a timeline. Pure: the page and the tests share it. `from`
 * and `to` are page times in ms; a record belongs to the window by the time of the event the
 * figure counts (a frame is "received" by when it arrived, "drawn" by when it was drawn).
 */
export function buildReport(data: BenchSnapshot, fromMs: number, toMs: number): BenchReport {
  const from = fromMs;
  const to = toMs;
  const seconds = Math.max((to - from) / 1000, 1e-9);
  const perSecond = (count: number) => count / seconds;
  const { frames, refreshes, longTasks, modelFrames } = data;

  const received = frames.filter((f) => inWindow(f.arrivedMs, from, to));
  const decoded = frames.filter((f) => inWindow(f.decodedMs, from, to));
  const drawn = frames.filter((f) => inWindow(f.drawnMs, from, to));

  // The display refreshes at a steady rate whether or not the page runs an animation frame: when
  // the main thread is busy the frame is late or missing and the screen shows what it showed
  // before. So the timeline is turned into refresh slots: each animation frame is a slot, and a
  // gap between two of them longer than 1.5 nominal intervals adds the slots the gap skipped,
  // which show the earlier frame again. The nominal interval is the median gap of the whole timeline.
  const sorted = [...refreshes].sort((a, b) => a.t - b.t);
  const gaps: number[] = [];
  for (let i = 1; i < sorted.length; i += 1) gaps.push(sorted[i].t - sorted[i - 1].t);
  const nominal = gaps.length === 0 ? 0 : quantile(gaps, 0.5);
  interface Slot { t: number; shown: number | null; callback: boolean }
  const slots: Slot[] = [];
  for (let i = 0; i < sorted.length; i += 1) {
    if (i > 0 && nominal > 0) {
      const missed = sorted[i].t - sorted[i - 1].t > 1.5 * nominal
        ? Math.round((sorted[i].t - sorted[i - 1].t) / nominal) - 1
        : 0;
      for (let k = 1; k <= missed; k += 1) {
        slots.push({ t: sorted[i - 1].t + k * nominal, shown: sorted[i - 1].shown, callback: false });
      }
    }
    slots.push({ t: sorted[i].t, shown: sorted[i].shown, callback: true });
  }

  // Which slot first showed which frame, over the whole timeline, so the window's first slot
  // knows what the one before it showed.
  const presentedAt = new Map<number, number>();
  const presentedRefreshes: Refresh[] = [];
  const windowSlots: Array<Slot & { repeated: boolean }> = [];
  let liveSlots = 0;
  const arrivals = frames.map((f) => f.arrivedMs).sort((a, b) => a - b);
  const decodes = frames.flatMap((f) => (f.decodedMs === undefined ? [] : [f.decodedMs])).sort((a, b) => a - b);
  const onArrival = { slots: 0, deliveringSlots: 0, forced: 0, repeated: 0, overwritten: 0, pageRepeated: 0 };
  let decodedInDelivering = 0;
  let decodeIndex = 0;
  let previousShown: number | null = null;
  let arrivalIndex = 0;
  let latestArrival = -Infinity;
  for (const [slotIndex, slot] of slots.entries()) {
    while (arrivalIndex < arrivals.length && arrivals[arrivalIndex] <= slot.t) {
      latestArrival = arrivals[arrivalIndex];
      arrivalIndex += 1;
    }
    const isNew = slot.shown !== null && slot.shown !== previousShown;
    if (isNew) presentedAt.set(slot.shown as number, slot.t);
    const live = slot.t - latestArrival <= LIVE_WINDOW_MS;
    const repeated = slot.shown !== null && slot.shown === previousShown && live;
    // The decodes that finished in the interval this slot ends (the first slot has no interval).
    let decodedHere = 0;
    while (decodeIndex < decodes.length && decodes[decodeIndex] <= slot.t) {
      decodedHere += 1;
      decodeIndex += 1;
    }
    if (slotIndex > 0 && inWindow(slot.t, from, to)) {
      onArrival.slots += 1;
      // Delivering: a frame came out in this interval, or the frames before and after it are close.
      const before = decodeIndex > 0 ? decodes[decodeIndex - 1] : undefined;
      const after = decodeIndex < decodes.length ? decodes[decodeIndex] : undefined;
      const delivering = decodedHere > 0 || (before !== undefined && after !== undefined && after - before <= LIVE_WINDOW_MS);
      if (delivering) {
        onArrival.deliveringSlots += 1;
        decodedInDelivering += decodedHere;
        if (decodedHere === 0) onArrival.repeated += 1;
        if (slot.shown !== null && slot.shown === previousShown) onArrival.pageRepeated += 1;
      }
      if (decodedHere > 1) onArrival.overwritten += decodedHere - 1;
    }
    if (inWindow(slot.t, from, to)) {
      if (live) liveSlots += 1;
      windowSlots.push({ ...slot, repeated });
      if (isNew) presentedRefreshes.push({ t: slot.t, shown: slot.shown });
    }
    previousShown = slot.shown;
  }
  // As for the page's own count: fewer decodes than delivering slots forces repeats.
  onArrival.forced = Math.max(0, onArrival.deliveringSlots - decodedInDelivering);
  const windowRefreshes = windowSlots.filter((slot) => slot.callback);
  const missedRefreshes = windowSlots.length - windowRefreshes.length;

  const repeatedCount = windowSlots.filter((slot) => slot.repeated).length;
  // Fewer decoded frames than live slots forces repeats; only the rest are the page's doing.
  // Decoded, not drawn: a page that passes over a frame and repeats another has not been forced.
  const forced = Math.max(0, liveSlots - decoded.length);
  const lastRefreshT = sorted.length > 0 ? sorted[sorted.length - 1].t : -Infinity;
  const overwritten = drawn.filter((f) => !presentedAt.has(f.captureUs) && (f.drawnMs as number) <= lastRefreshT).length;

  const skipped = frames.filter((f) => inWindow(f.skippedMs, from, to)).length;
  const dropped = frames.filter((f) => inWindow(f.droppedMs, from, to));
  const byCause = (cause: DropCause) => dropped.filter((f) => f.dropCause === cause).length;
  const vanished = frames.filter(
    (f) => inWindow(f.arrivedMs, from, to) && f.arrivedMs <= to - VANISHED_AFTER_MS
      && f.decodedMs === undefined && f.droppedMs === undefined,
  ).length;

  // Presentation: gaps between consecutive newly presented frames, and how far each gap is from
  // the gap between the frames' capture times.
  const intervals: number[] = [];
  const cadence: number[] = [];
  for (let i = 1; i < presentedRefreshes.length; i += 1) {
    const gap = presentedRefreshes[i].t - presentedRefreshes[i - 1].t;
    intervals.push(gap);
    const captureGap = ((presentedRefreshes[i].shown as number) - (presentedRefreshes[i - 1].shown as number)) / 1000;
    cadence.push(Math.abs(gap - captureGap));
  }
  // The same for every refresh slot, repeats included (a repeat moves the picture by nothing).
  const slotCadence: number[] = [];
  for (let i = 1; i < windowSlots.length; i += 1) {
    const [before, after] = [windowSlots[i - 1], windowSlots[i]];
    if (before.shown === null || after.shown === null) continue;
    slotCadence.push(Math.abs(after.t - before.t - (after.shown - before.shown) / 1000));
  }
  const refreshGaps: number[] = [];
  for (let i = 1; i < windowRefreshes.length; i += 1) {
    refreshGaps.push(windowRefreshes[i].t - windowRefreshes[i - 1].t);
  }

  const recordByCapture = new Map(frames.map((f) => [f.captureUs, f]));
  // The slot each presented frame would have had on arrival: the first one after its decoding.
  const overArrival: number[] = [];
  {
    const slotTimes = slots.map((slot) => slot.t);
    for (const refresh of presentedRefreshes) {
      const decodedMs = recordByCapture.get(refresh.shown as number)?.decodedMs;
      if (decodedMs === undefined) continue;
      let low = 0;
      let high = slotTimes.length;
      while (low < high) {
        const middle = (low + high) >> 1;
        if (slotTimes[middle] < decodedMs) low = middle + 1;
        else high = middle;
      }
      if (low < slotTimes.length) overArrival.push(Math.max(0, refresh.t - slotTimes[low]));
    }
  }
  const toDraw = drawn.filter((f) => f.captureMs !== undefined).map((f) => (f.drawnMs as number) - (f.captureMs as number));
  const toPresent: number[] = [];
  const toPresentOverTime: Array<{ t: number; value: number }> = [];
  for (const refresh of presentedRefreshes) {
    const record = recordByCapture.get(refresh.shown as number);
    if (record?.captureMs !== undefined) {
      toPresent.push(refresh.t - record.captureMs);
      toPresentOverTime.push({ t: refresh.t, value: refresh.t - record.captureMs });
    }
  }
  const byCapture = [...received].sort((a, b) => a.captureUs - b.captureUs);
  const sourceGaps: number[] = [];
  for (let i = 1; i < byCapture.length; i += 1) sourceGaps.push((byCapture[i].captureUs - byCapture[i - 1].captureUs) / 1000);
  const delays = drawn.flatMap((f) => (f.delayMs === undefined ? [] : [{ t: f.drawnMs as number, value: f.delayMs }]));
  const arrivalToDecoded = decoded.map((f) => (f.decodedMs as number) - f.arrivedMs);
  const decodedToDrawn = drawn.filter((f) => f.decodedMs !== undefined).map((f) => (f.drawnMs as number) - (f.decodedMs as number));

  const tasks = longTasks.filter((task) => inWindow(task.start, from, to));
  const bytes = received.reduce((sum, f) => sum + f.bytes, 0);

  return {
    window: { fromMs: from, toMs: to, seconds },
    rates: {
      received: perSecond(received.length),
      decoded: perSecond(decoded.length),
      drawn: perSecond(drawn.length),
      presented: perSecond(presentedRefreshes.length),
      animationFrames: perSecond(windowRefreshes.length),
      refreshes: perSecond(windowSlots.length),
    },
    repeated: {
      count: repeatedCount,
      share: windowSlots.length === 0 ? 0 : repeatedCount / windowSlots.length,
      forced,
      excess: Math.max(0, repeatedCount - forced),
      missed: missedRefreshes,
    },
    overwritten,
    skipped,
    dropped: {
      waiting: byCause('waiting'),
      queue: byCause('queue'),
      error: byCause('error'),
      reset: byCause('reset'),
      displaySwitch: byCause('displaySwitch'),
      streamReplaced: byCause('streamReplaced'),
      total: dropped.length,
      keyframeRequests: data.keyframeRequests.filter((t) => inWindow(t, from, to)).length,
      decoderResets: data.decoderResets.filter((t) => inWindow(t, from, to)).length,
      vanished,
    },
    onArrival,
    sourceGapMs: distribution(sourceGaps),
    addedDelayMs: delays.length === 0 ? null : {
      median: quantile(delays.map((d) => d.value), 0.5),
      p95: quantile(delays.map((d) => d.value), 0.95),
      max: Math.max(...delays.map((d) => d.value)),
      thirds: partMedians(delays, from, to, THIRDS),
      bySecond: partMedians(delays, from, to, Math.max(1, Math.round(seconds))),
    },
    presentationInterval: distribution(intervals),
    displaySwitches: (data.displaySwitches ?? []).filter((t) => inWindow(t, from, to)).map((formatMs) => {
      const index = slots.findIndex((slot) => slot.t >= formatMs);
      const picture = slots[index - 1]?.shown;
      let before = index - 1;
      while (before > 0 && slots[before - 1].shown === picture) before -= 1;
      const after = slots.findIndex((slot, i) => i >= index && slot.shown !== picture && slot.shown !== null);
      return {
        formatMs,
        pictureGapMs: before >= 0 && after >= 0 ? slots[after].t - slots[before].t : null,
        repeats: before >= 0 && after >= 0 ? after - before - 1 : null,
      };
    }),
    folds: summariseFolds(data, from, to),
    modelVideo: (() => {
      const drawn = (data.modelVideo ?? []).filter((v) => inWindow(v.t, from, to));
      return drawn.length === 0 ? null : {
        uploadMs: distribution(drawn.map((v) => v.uploadMs)),
        paintMs: distribution(drawn.map((v) => v.paintMs)),
      };
    })(),
    cadenceError: errorFigures(cadence),
    slotCadenceError: errorFigures(slotCadence),
    latencyMs: {
      toDraw: medianAndP95(toDraw),
      toPresent: medianAndP95(toPresent),
      toPresentThirds: partMedians(toPresentOverTime, from, to, THIRDS),
      overArrival: overArrival.length === 0 ? null : { ...medianAndP95(overArrival)!, mean: mean(overArrival) },
    },
    stageMs: { arrivalToDecoded: medianAndP95(arrivalToDecoded), decodedToDrawn: medianAndP95(decodedToDrawn) },
    mainThread: {
      longTasks: tasks.length,
      longTaskTotalMs: tasks.reduce((sum, task) => sum + task.duration, 0),
      longTaskMaxMs: tasks.reduce((max, task) => Math.max(max, task.duration), 0),
      animationFrameIntervalP95Ms: refreshGaps.length === 0 ? null : quantile(refreshGaps, 0.95),
      animationFrameIntervalMaxMs: refreshGaps.length === 0 ? null : Math.max(...refreshGaps),
    },
    bitrateMbps: (bytes * 8) / 1e6 / seconds,
    model: summariseModel(modelFrames, from, to, seconds, nominal),
  };
}

/** A picture counts as sharp once its detail reaches this share of the settled pictures'. */
const SHARP_SHARE = 0.85;
/** Pictures darker than this (out of 255) are too dark to judge their detail. */
const DARKEST_JUDGED = 8;

function summariseFolds(data: BenchSnapshot, from: number, to: number): FoldFigures[] {
  const requests = (data.foldRequests ?? []).filter((t) => inWindow(t, from, to)).sort((a, b) => a - b);
  const switches = (data.displaySwitches ?? []).slice().sort((a, b) => a - b);
  const states = (data.screenStates ?? []).slice().sort((a, b) => a.t - b.t);
  return requests.map((requestMs, index) => {
    const end = Math.min(requests[index + 1] ?? to, to);
    const switchAt = switches.find((t) => t >= requestMs && t < end);
    // Black time: integrate the screen state over the fold.
    let blackMs = 0;
    let black = [...states].reverse().find((s) => s.t <= requestMs)?.black ?? false;
    let since = requestMs;
    for (const state of states) {
      if (state.t <= requestMs) continue;
      if (state.t >= end) break;
      if (black) blackMs += state.t - since;
      black = state.black;
      since = state.t;
    }
    if (black) blackMs += end - since;
    if (switchAt === undefined) {
      return { requestMs, switchMs: null, firstPictureMs: null, blackMs, sharpMs: null, firstSharpness: null };
    }
    const after = data.frames
      .filter((f) => f.arrivedMs >= switchAt && f.arrivedMs < end && f.drawnMs !== undefined)
      .sort((a, b) => (a.drawnMs as number) - (b.drawnMs as number));
    const detail = (f: FrameRecord) => f.sharpness !== undefined && f.luma !== undefined && f.luma > DARKEST_JUDGED
      ? f.sharpness / f.luma : null;
    // The settled pictures: those of the last half second before the next fold.
    const settled = after.filter((f) => f.arrivedMs >= end - 500).flatMap((f) => detail(f) ?? []);
    const reference = settled.length > 0 ? quantile(settled, 0.5) : null;
    const settledSize = after.at(-1)?.size;
    const sharp = reference === null || reference <= 0 ? undefined
      : after.find((f) => f.size === settledSize && (detail(f) ?? 0) >= SHARP_SHARE * reference);
    const first = after[0];
    const firstDetail = first ? detail(first) : null;
    return {
      requestMs,
      switchMs: switchAt - requestMs,
      firstPictureMs: first ? (first.drawnMs as number) - requestMs : null,
      blackMs,
      sharpMs: sharp ? (sharp.drawnMs as number) - requestMs : null,
      firstSharpness: firstDetail !== null && reference ? firstDetail / reference : null,
    };
  });
}

/**
 * The refreshes that painted shells during motion: each motion runs from a moving shell painted
 * after rest to the next settled shell painted. `nominalMs` is the display's refresh interval.
 */
function summariseMotionPaints(frames: readonly ModelFrameRecord[], nominalMs: number): Pick<
  NonNullable<BenchReport['model']>, 'paintIntervalMsInMotion' | 'repeatedRefreshesInMotion' | 'paintsPerSecondInMotion'
> {
  const refresh = nominalMs > 0 ? nominalMs : 1000 / 60;
  const paints = frames
    .flatMap((f) => f.paintedMs === undefined ? [] : [{ t: f.refreshMs ?? f.paintedMs, settled: f.settled, streamId: f.streamId }])
    .sort((a, b) => a.t - b.t);
  const intervals: number[] = [];
  let repeated = 0;
  let motionMs = 0;
  let motionPaints = 0;
  let previous: (typeof paints)[number] | null = null;
  for (const paint of paints) {
    // A gap belongs to a motion when it leads from a moving shell of the same stream.
    if (previous && !previous.settled && previous.streamId === paint.streamId) {
      const gap = paint.t - previous.t;
      intervals.push(gap);
      repeated += Math.max(0, Math.round(gap / refresh) - 1);
      motionMs += gap;
      motionPaints += 1;
    }
    previous = paint;
  }
  return {
    paintIntervalMsInMotion: intervals.length === 0 ? null : {
      median: quantile(intervals, 0.5), p95: quantile(intervals, 0.95), max: Math.max(...intervals), count: intervals.length,
    },
    repeatedRefreshesInMotion: repeated,
    paintsPerSecondInMotion: motionMs > 0 ? motionPaints / (motionMs / 1000) : null,
  };
}

function summariseModel(
  all: readonly ModelFrameRecord[], from: number, to: number, seconds: number, nominalRefreshMs = 0,
): BenchReport['model'] {
  const frames = all.filter((f) => inWindow(f.arrivedMs, from, to)).sort((a, b) => a.arrivedMs - b.arrivedMs);
  if (frames.length === 0) return null;
  // Settled frames delimit motion. Include the entire interval even if the next frame was late.
  const moving = frames.filter((f) => !f.settled);
  let motionFrames = 0;
  let motionSeconds = 0;
  let motionBytes = 0;
  for (let i = 1; i < frames.length; i += 1) {
    const [previous, current] = [frames[i - 1], frames[i]];
    if (previous.settled || current.settled || previous.streamId !== current.streamId) continue;
    motionFrames += 1;
    motionSeconds += (current.arrivedMs - previous.arrivedMs) / 1000;
    motionBytes += current.wireBytes;
  }
  const decode = frames.filter((f) => f.decodeMs !== undefined).map((f) => f.decodeMs as number);
  const painted = frames.filter((f) => f.paintedMs !== undefined);
  return {
    frames: frames.length,
    fpsDuringMotion: motionSeconds > 0 ? motionFrames / motionSeconds : null,
    movingFrames: moving.length,
    movingDiscards: {
      streamReplaced: moving.filter((f) => f.discard === 'streamReplaced').length,
      queue: moving.filter((f) => f.discard === 'queue').length,
      decodeError: moving.filter((f) => f.discard === 'decodeError').length,
      late: moving.filter((f) => f.discard === 'late').length,
    },
    peakShellQueue: Math.max(0, ...moving.map((f) => f.queueSize ?? 0)),
    paintedDuringMotion: moving.filter((f) => f.paintedMs !== undefined).length,
    ...summariseMotionPaints(frames, nominalRefreshMs),
    wireBytesPerSecondDuringMotion: motionSeconds > 0 ? motionBytes / motionSeconds : null,
    arrivalToDecodeMs: medianAndP95(moving.flatMap((f) => f.decodedMs === undefined ? [] : [f.decodedMs - f.arrivedMs])),
    decodeToAckMs: medianAndP95(moving.flatMap((f) => f.decodedMs === undefined || f.ackMs === undefined ? [] : [f.ackMs - f.decodedMs])),
    ackToPaintMs: medianAndP95(moving.flatMap((f) => f.ackMs === undefined || f.paintedMs === undefined ? [] : [f.paintedMs - f.ackMs])),
    bytesPerSecond: frames.reduce((sum, f) => sum + f.bytes, 0) / seconds,
    pngBytesMedian: quantile(frames.map((f) => f.bytes), 0.5),
    pngDecodeMs: decode.length === 0 ? null : { median: quantile(decode, 0.5), p95: quantile(decode, 0.95), max: Math.max(...decode) },
    painted: painted.length,
    arrivalToPaintMs: medianAndP95(painted.map((f) => (f.paintedMs as number) - f.arrivedMs)),
  };
}

// MARK: Recorder

export interface BenchOptions {
  /** The page's clock in ms; `performance.now()` by default. */
  now?: () => number;
}

export class Bench {
  readonly #now: () => number;
  readonly #frames = new Ring<FrameRecord>(FRAME_CAPACITY);
  readonly #byCapture = new Map<number, FrameRecord>();
  readonly #refreshes = new Ring<Refresh>(REFRESH_CAPACITY);
  readonly #longTasks = new Ring<LongTask>(EVENT_CAPACITY);
  readonly #modelFrames = new Ring<ModelFrameRecord>(EVENT_CAPACITY);
  readonly #modelBySequence = new Map<string, ModelFrameRecord>();
  readonly #displaySwitches = new Ring<TimedEvent>(EVENT_CAPACITY);
  readonly #keyframeRequests = new Ring<TimedEvent>(EVENT_CAPACITY);
  readonly #decoderResets = new Ring<TimedEvent>(EVENT_CAPACITY);
  readonly #foldRequests = new Ring<TimedEvent>(EVENT_CAPACITY);
  readonly #screenStates = new Ring<ScreenState>(EVENT_CAPACITY);
  readonly #modelVideo = new Ring<ModelVideoRecord>(FRAME_CAPACITY);
  #screenBlack: boolean | null = null;
  #lastDrawn: number | null = null;
  #hostToClientUs: ((hostUs: number) => number | undefined) | null = null;
  #stop: (() => void) | null = null;

  constructor({ now = () => performance.now() }: BenchOptions = {}) {
    this.#now = now;
  }

  // The calls the page makes. Each takes the frame's `captureTimeUs`.

  /** The frame's bytes arrived from the socket. `arrivedMs` is when, if the caller noted it earlier. */
  frameReceived(captureUs: number, bytes: number, keyframe: boolean, arrivedMs: number = this.#now()): void {
    const record: FrameRecord = { captureUs, bytes, keyframe, arrivedMs };
    record.captureMs = this.hostTimeMs(captureUs);
    const evicted = this.#frames.push(record);
    if (evicted && this.#byCapture.get(evicted.captureUs) === evicted) this.#byCapture.delete(evicted.captureUs);
    this.#byCapture.set(captureUs, record);
  }

  /** The decoder returned the frame. */
  frameDecoded(captureUs: number): void {
    const record = this.#byCapture.get(captureUs);
    if (record) record.decodedMs = this.#now();
  }

  /**
   * The frame was drawn: from now on a refresh shows it, unless a newer frame is drawn first.
   * `refreshMs` is the timestamp of the animation frame it was drawn in, if it was: that refresh
   * shows it, even when the recorder's own animation frame for it ran first. `delayMs` is the
   * presenter's added delay at that moment, if the caller knows it.
   */
  frameDrawn(captureUs: number, refreshMs?: number, delayMs?: number): void {
    const record = this.#byCapture.get(captureUs);
    if (record) {
      record.drawnMs = this.#now();
      record.delayMs = delayMs;
    }
    this.#lastDrawn = captureUs;
    const latest = this.#refreshes.last();
    if (refreshMs !== undefined && latest && latest.t === refreshMs) latest.shown = captureUs;
  }

  /** The frame was decoded and passed over for a newer one at a refresh: not a drop. */
  frameSkipped(captureUs: number): void {
    const record = this.#byCapture.get(captureUs);
    if (record && record.skippedMs === undefined) record.skippedMs = this.#now();
  }

  /** The page threw the frame away without drawing it. */
  frameDropped(captureUs: number, cause: DropCause): void {
    const record = this.#byCapture.get(captureUs);
    if (record && record.droppedMs === undefined) {
      record.droppedMs = this.#now();
      record.dropCause = cause;
    }
  }

  /** Frames handed to the decoder were thrown away with it (a reset or an error). */
  framesDiscarded(captureUsList: Iterable<number>, cause: DropCause = 'reset'): void {
    for (const captureUs of captureUsList) {
      const record = this.#byCapture.get(captureUs);
      if (record && record.decodedMs === undefined) this.frameDropped(captureUs, cause);
    }
  }

  /** The page asked the host for a keyframe. */
  keyframeRequested(): void {
    this.#keyframeRequests.push({ t: this.#now() });
  }

  /** The page reset its decoder because frames were queueing. */
  decoderReset(): void {
    this.#decoderResets.push({ t: this.#now() });
  }

  displaySwitched(): void {
    this.#displaySwitches.push({ t: this.#now() });
  }

  /** A video frame was drawn on the 3D model, taking `uploadMs` to upload and `paintMs` to paint. */
  videoPresentedIn3D(uploadMs: number, paintMs: number): void {
    this.#modelVideo.push({ t: this.#now(), uploadMs, paintMs });
  }

  /** The page asked the host to fold or unfold the device. */
  foldRequested(): void {
    this.#foldRequests.push({ t: this.#now() });
  }

  /** The 3D model was painted with its active screen showing black (true) or a picture (false). */
  screenPainted(black: boolean): void {
    if (black === this.#screenBlack) return;
    this.#screenBlack = black;
    this.#screenStates.push({ t: this.#now(), black });
  }

  /**
   * How much fine detail a decoded frame holds: the mean difference between neighbouring luma
   * samples. A blurred picture of the same screen scores lower than a sharp one.
   */
  frameSharpness(captureUs: number, { sharpness, luma }: Sharpness, width?: number, height?: number): void {
    const record = this.#byCapture.get(captureUs);
    if (record) {
      record.sharpness = sharpness;
      record.luma = luma;
      if (width && height) record.size = `${width}x${height}`;
    }
  }

  /** A shell frame's socket bytes arrived, before unpacking the frame and decoding the PNG. */
  modelFrameReceived(
    sequence: number, pngBytes: number, streamId: number, settled: boolean, wireBytes: number,
    arrivedMs: number, display: ModelFrameRecord['display'], hingeAngle: number, presentationUs?: number,
  ): void {
    const record: ModelFrameRecord = {
      streamId, sequence, settled, display, hingeAngle, bytes: pngBytes, wireBytes, arrivedMs, presentationUs,
    };
    const evicted = this.#modelFrames.push(record);
    if (evicted) this.#modelBySequence.delete(`${evicted.streamId}:${evicted.sequence}`);
    this.#modelBySequence.set(`${streamId}:${sequence}`, record);
  }

  modelFrameDecoded(streamId: number, sequence: number, decodeMs: number): void {
    const record = this.#modelBySequence.get(`${streamId}:${sequence}`);
    if (!record) return;
    record.decodeMs = decodeMs;
    record.decodedMs = this.#now();
  }

  modelFrameAcknowledged(streamId: number, sequence: number): void {
    const record = this.#modelBySequence.get(`${streamId}:${sequence}`);
    if (record) record.ackMs = this.#now();
  }

  modelFramePainted(streamId: number, sequence: number, refreshMs?: number): void {
    const record = this.#modelBySequence.get(`${streamId}:${sequence}`);
    if (!record) return;
    record.paintedMs = this.#now();
    record.refreshMs = refreshMs;
  }

  modelShellQueued(streamId: number, sequence: number, queueSize: number): void {
    const record = this.#modelBySequence.get(`${streamId}:${sequence}`);
    if (record) record.queueSize = queueSize;
  }

  modelFrameDiscarded(streamId: number, sequence: number, cause: ModelDiscardCause): void {
    const record = this.#modelBySequence.get(`${streamId}:${sequence}`);
    if (record) record.discard = cause;
  }

  hostTimeMs(hostUs: number): number | undefined {
    const clientUs = this.#hostToClientUs?.(hostUs);
    return clientUs === undefined ? undefined : clientUs / 1000 - this.#timeOrigin();
  }

  /** How to turn a host timestamp into the page's clock in microseconds (see `Connection`). */
  setClock(hostToClientUs: (hostUs: number) => number | undefined): void {
    this.#hostToClientUs = hostToClientUs;
  }

  // The probes. In the page they are driven by `start`; tests call them directly.

  /** An animation frame ran at `timestampMs`: it shows the last frame drawn. */
  recordRefresh(timestampMs: number): void {
    this.#refreshes.push({ t: timestampMs, callbackMs: this.#now(), shown: this.#lastDrawn });
  }

  recordLongTask(startMs: number, durationMs: number): void {
    this.#longTasks.push({ start: startMs, duration: durationMs });
  }

  /** Starts the animation-frame loop and the long-task observer. Returns what stops them. */
  start(): () => void {
    if (this.#stop) return this.#stop;
    let running = true;
    let handle = 0;
    const tick = (timestamp: number) => {
      if (!running) return;
      this.recordRefresh(timestamp);
      handle = requestAnimationFrame(tick);
    };
    handle = requestAnimationFrame(tick);
    let observer: PerformanceObserver | null = null;
    try {
      observer = new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) this.recordLongTask(entry.startTime, entry.duration);
      });
      observer.observe({ type: 'longtask', buffered: true });
    } catch {
      observer = null;
    }
    this.#stop = () => {
      running = false;
      cancelAnimationFrame(handle);
      observer?.disconnect();
      this.#stop = null;
    };
    return this.#stop;
  }

  // Reading.

  snapshot(): BenchSnapshot {
    return {
      frames: this.#frames.toArray(),
      refreshes: this.#refreshes.toArray(),
      longTasks: this.#longTasks.toArray(),
      modelFrames: this.#modelFrames.toArray(),
      displaySwitches: this.#displaySwitches.toArray().map((e) => e.t),
      keyframeRequests: this.#keyframeRequests.toArray().map((e) => e.t),
      decoderResets: this.#decoderResets.toArray().map((e) => e.t),
      foldRequests: this.#foldRequests.toArray().map((e) => e.t),
      screenStates: this.#screenStates.toArray(),
      modelVideo: this.#modelVideo.toArray(),
    };
  }

  /** Summarises the window from `fromMs` to `toMs` on the page's clock (default: the last ten seconds). */
  report(fromMs?: number, toMs?: number): BenchReport {
    const to = toMs ?? this.#now();
    const from = fromMs ?? to - 10_000;
    return buildReport(this.snapshot(), from, to);
  }

  /** The page's clock now, for choosing a window. */
  now(): number {
    return this.#now();
  }

  /** Forgets everything recorded. */
  reset(): void {
    this.#frames.clear();
    this.#byCapture.clear();
    this.#refreshes.clear();
    this.#longTasks.clear();
    this.#modelFrames.clear();
    this.#displaySwitches.clear();
    this.#modelBySequence.clear();
    this.#keyframeRequests.clear();
    this.#decoderResets.clear();
    this.#foldRequests.clear();
    this.#screenStates.clear();
    this.#modelVideo.clear();
    this.#screenBlack = null;
    this.#lastDrawn = null;
  }

  #timeOrigin(): number {
    return typeof performance === 'object' ? performance.timeOrigin : 0;
  }
}

declare global {
  var tetherBench: Bench | undefined;
}

function wanted(): boolean {
  try {
    return typeof location === 'object' && new URLSearchParams(location.search).has('bench');
  } catch {
    return false;
  }
}

/** The page's recorder, or null when the address lacks `?bench`: call it as `bench?.frameDrawn(...)`. */
export const bench: Bench | null = wanted() ? new Bench() : null;

if (bench) {
  globalThis.tetherBench = bench;
  if (typeof requestAnimationFrame === 'function') bench.start();
}

/**
 * The detail in the middle of a decoded picture, for `Bench.frameSharpness`: the mean absolute
 * difference between horizontally and vertically neighbouring samples of a region of at most
 * 512 by 512 pixels, read from the luma plane (or the green channel of an RGB picture). Takes its
 * own copy of the frame, so the caller may close it at once. Null when the picture cannot be read.
 */
export interface Sharpness {
  sharpness: number;
  luma: number;
}

export async function measureSharpness(frame: VideoFrame): Promise<Sharpness | null> {
  const format = frame.format;
  if (!format) return null;
  const width = Math.min(512, frame.codedWidth) & ~1;
  const height = Math.min(512, frame.codedHeight) & ~1;
  const rect = {
    x: ((frame.codedWidth - width) >> 1) & ~1,
    y: ((frame.codedHeight - height) >> 1) & ~1,
    width,
    height,
  };
  const planar = format.startsWith('I4') || format.startsWith('NV12');
  const rgb = format === 'RGBA' || format === 'RGBX' || format === 'BGRA' || format === 'BGRX';
  if (!planar && !rgb) return null;
  const copy = frame.clone();
  try {
    const buffer = new Uint8Array(copy.allocationSize({ rect }));
    const layout = await copy.copyTo(buffer, { rect });
    const { offset, stride } = layout[0];
    const step = rgb ? 4 : 1;
    const channel = rgb ? 1 : 0;
    let sum = 0;
    let count = 0;
    let luma = 0;
    for (let y = 0; y + 1 < height; y += 2) {
      const row = offset + y * stride + channel;
      for (let x = 0; x + 1 < width; x += 1) {
        const here = buffer[row + x * step];
        luma += here;
        sum += Math.abs(here - buffer[row + (x + 1) * step]) + Math.abs(here - buffer[row + stride + x * step]);
        count += 2;
      }
    }
    return count > 0 ? { sharpness: sum / count, luma: (luma * 2) / count } : null;
  } catch {
    return null;
  } finally {
    copy.close();
  }
}
