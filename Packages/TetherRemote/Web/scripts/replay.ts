// Replays a trace the benchmark recorded (`Scripts/bench-web.sh --trace <dir>`) through the
// page's presenter (src/lib/presenter.ts), and prints what the presenter shows and how that
// compares with what the page showed in the run. The presenter has no DOM, so this runs under
// Node on a made-up clock: each frame is handed to it when its decoder returned it, each refresh
// is run when the page ran its animation frame, and the replayed timeline goes through the same
// report (`buildReport`) as the page's own.
//
//   node Packages/TetherRemote/Web/scripts/replay.ts <trace.json>...
//   node Packages/TetherRemote/Web/scripts/replay.ts --set marginRefreshes=0.25 <trace.json>...
//
// `--set name=value` changes a presenter option (see `PresenterOptions`), to try a different rule
// on the same recorded delivery. `--json` prints the figures instead of a table.
//
// What the replay cannot reproduce: frames the page threw away before they reached the presenter
// (a full decoder queue, a reset) stay thrown away as they were; frames the presenter closed as
// skipped in the run are replayed from their decode times, so a different rule shows different
// skips. The page's animation loop runs only while the presenter wants refreshes; the replay
// does the same over the recorder's refresh timestamps. Recorded display switches clear the queue
// and timing history, as the page does. A stream replacement that did not change the display is
// not recorded separately. For older recordings without callback times, estimate them from
// the median lag between a frame's refresh and the moment the page drew it.

import { readFileSync } from 'node:fs';
import { buildReport, quantile } from '../src/lib/bench.ts';
import type { BenchReport, BenchSnapshot } from '../src/lib/bench.ts';
import { Presenter } from '../src/lib/presenter.ts';
import type { PresenterOptions } from '../src/lib/presenter.ts';

/** What `--trace` writes for one scenario. Times are on the page's clock in ms unless `Us`. */
export interface Trace {
  name: string;
  fromMs: number;
  toMs: number;
  timeline: BenchSnapshot;
}

type FrameRecord = BenchSnapshot['frames'][number];

/** One refresh the presenter was run for: what it showed and passed over, and the delay it held. */
export interface RefreshEntry {
  /** The animation frame's timestamp, and the page's clock when its callback ran. */
  t: number;
  nowMs: number;
  /** The frame shown: its capture time, when it was decoded, and its place on the smoothed timeline (all in ms). */
  shown: { captureUs: number; readyMs: number; timelineMs: number } | null;
  skipped: Array<{ captureUs: number; readyMs: number; timelineMs: number }>;
  delayMs: number;
  /** Frames still waiting after this refresh. */
  waiting: number;
}

export interface Replayed {
  /** The timeline as the presenter would have drawn it: pass it to `buildReport`. */
  timeline: BenchSnapshot;
  /** The report of the replayed timeline over the trace's window. */
  report: BenchReport;
  /** Frames the presenter was given, shown, and passed over. */
  given: number;
  shown: number;
  skipped: number;
  /** Every refresh the presenter was run for, in order. */
  log: RefreshEntry[];
  /** Median callback lag, also used where the recorder did not save the callback time. */
  lagMs: number;
}

/** Early paints can precede a refresh by most of a frame. Prefer the callback clock itself. */
export function callbackLag(timeline: BenchSnapshot): number {
  const observed = timeline.refreshes.flatMap(({ t, callbackMs }) => callbackMs === undefined ? [] : [callbackMs - t]);
  if (observed.length) return quantile(observed, 0.5);
  const firstShown = new Map<number, number>();
  for (const refresh of [...timeline.refreshes].sort((a, b) => a.t - b.t)) {
    if (refresh.shown !== null && !firstShown.has(refresh.shown)) firstShown.set(refresh.shown, refresh.t);
  }
  const lags: number[] = [];
  for (const frame of timeline.frames) {
    const t = firstShown.get(frame.captureUs);
    if (frame.drawnMs !== undefined && t !== undefined && frame.drawnMs >= t && frame.drawnMs - t < 20) lags.push(frame.drawnMs - t);
  }
  return lags.length === 0 ? 0 : quantile(lags, 0.5);
}

/** Runs the trace's decoded frames and refreshes through a new presenter. */
export function replay(trace: Trace, options: PresenterOptions = {}): Replayed {
  const { timeline } = trace;
  const lagMs = callbackLag(timeline);
  const presenter = new Presenter<FrameRecord>(options);
  const frames: FrameRecord[] = timeline.frames.map((frame) => {
    const { drawnMs, skippedMs, delayMs, ...kept } = frame;
    void drawnMs; void skippedMs; void delayMs;
    return { ...kept };
  });
  type Event = { t: number } & ({ kind: 'decode'; frame: FrameRecord } | { kind: 'switch' } | { kind: 'refresh'; timestamp: number });
  const events: Event[] = [];
  for (const frame of frames) {
    if (frame.decodedMs !== undefined) events.push({ t: frame.decodedMs, kind: 'decode', frame });
  }
  for (const t of timeline.displaySwitches ?? []) events.push({ t, kind: 'switch' });
  const refreshes = [...timeline.refreshes].sort((a, b) => a.t - b.t);
  for (const refresh of refreshes) {
    events.push({ t: refresh.callbackMs ?? refresh.t + lagMs, kind: 'refresh', timestamp: refresh.t });
  }
  // Stable sort gives decodes, switches, then refreshes the same order when the clock ties.
  events.sort((a, b) => a.t - b.t);

  let running = false;
  let lastDrawn: number | null = null;
  let given = 0;
  let shown = 0;
  let skipped = 0;
  const replayedRefreshes: BenchSnapshot['refreshes'] = [];
  const log: RefreshEntry[] = [];
  const brief = ({ captureUs, readyMs, timelineMs }: { captureUs: number; readyMs: number; timelineMs: number }) => ({ captureUs, readyMs, timelineMs });
  const skip = (list: Array<{ value: FrameRecord }>, at: number) => {
    for (const { value } of list) {
      if (value.skippedMs === undefined) value.skippedMs = at;
      skipped += 1;
    }
  };
  for (const event of events) {
    if (event.kind === 'decode') {
      const frame = event.frame;
      skip(presenter.add(frame.captureUs, frame, event.t), event.t);
      given += 1;
      running = true;
      continue;
    }
    if (event.kind === 'switch') {
      skip(presenter.clear(), event.t);
      continue;
    }
    const { timestamp } = event;
    if (running) {
      const decision = presenter.refresh(timestamp, event.t);
      skip(decision.skipped, event.t);
      if (decision.show) {
        const frame = decision.show.value;
        frame.drawnMs = event.t;
        frame.delayMs = presenter.addedDelayMs(event.t);
        lastDrawn = frame.captureUs;
        shown += 1;
      }
      log.push({
        t: timestamp, nowMs: event.t, shown: decision.show ? brief(decision.show) : null, skipped: decision.skipped.map(brief),
        delayMs: presenter.addedDelayMs(event.t), waiting: presenter.length,
      });
      running = presenter.wantsRefresh(event.t);
    }
    replayedRefreshes.push({ t: timestamp, callbackMs: event.t, shown: lastDrawn });
  }
  const replayed: BenchSnapshot = { ...timeline, frames, refreshes: replayedRefreshes };
  return { timeline: replayed, report: buildReport(replayed, trace.fromMs, trace.toMs), given, shown, skipped, log, lagMs };
}

/** The figures a replay is compared on, from a report. */
export function figures(report: BenchReport): Record<string, number | null> {
  return {
    'presented a second': report.rates.presented,
    'repeated beyond forced': report.repeated.excess,
    'skipped': report.skipped,
    'overwritten': report.overwritten,
    'repeated (same slots as on arrival)': report.onArrival.pageRepeated,
    'cadence error, mean (ms)': report.cadenceError?.mean ?? null,
    'capture to refresh, median (ms)': report.latencyMs.toPresent?.median ?? null,
    'capture to refresh, p95 (ms)': report.latencyMs.toPresent?.p95 ?? null,
    'added delay, median (ms)': report.addedDelayMs?.median ?? null,
  };
}

export interface Comparison {
  name: string;
  recorded: Record<string, number | null>;
  replayed: Record<string, number | null>;
}

export function compare(trace: Trace, options: PresenterOptions = {}): Comparison {
  const recorded = buildReport(trace.timeline, trace.fromMs, trace.toMs);
  return { name: trace.name, recorded: figures(recorded), replayed: figures(replay(trace, options).report) };
}

function format(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '-';
  return Number.isInteger(value) ? String(value) : value.toFixed(2);
}

export function table(comparison: Comparison): string {
  const labels = Object.keys(comparison.recorded);
  const width = Math.max(...labels.map((label) => label.length));
  const lines = [`${comparison.name}`, `  ${'figure'.padEnd(width)}  ${'page'.padStart(9)}  ${'replay'.padStart(9)}`];
  for (const label of labels) {
    lines.push(`  ${label.padEnd(width)}  ${format(comparison.recorded[label]).padStart(9)}  ${format(comparison.replayed[label]).padStart(9)}`);
  }
  return lines.join('\n');
}

/** Parses `--set name=value` into presenter options; throws on a name the presenter does not have. */
export function parseSettings(settings: readonly string[]): PresenterOptions {
  const known = ['maxQueue', 'maxAddedDelayRefreshes', 'marginRefreshes', 'requirementWindowMs', 'lateFramesPerSecond', 'interactiveRequirementWindowMs', 'baseWindowMs', 'idleStopMs'];
  const options: Record<string, number> = {};
  for (const setting of settings) {
    const [name, text, extra] = setting.split('=');
    const value = Number(text);
    if (!known.includes(name) || !text?.trim() || extra !== undefined || !Number.isFinite(value)) {
      throw new Error(`--set takes name=number with a name from ${known.join(', ')}, not "${setting}"`);
    }
    options[name] = value;
  }
  return options as PresenterOptions;
}

function main(argv: string[]): void {
  const settings: string[] = [];
  const files: string[] = [];
  let json = false;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--set') settings.push(argv[++i] ?? '');
    else if (argv[i] === '--json') json = true;
    else if (argv[i] === '--help' || argv[i].startsWith('-')) {
      console.error('usage: node replay.ts [--set name=value]... [--json] <trace.json>...');
      process.exit(argv[i] === '--help' ? 0 : 1);
    } else files.push(argv[i]);
  }
  if (files.length === 0) {
    console.error('usage: node replay.ts [--set name=value]... [--json] <trace.json>...');
    process.exit(1);
  }
  const options = parseSettings(settings);
  const comparisons = files.map((file) => compare(JSON.parse(readFileSync(file, 'utf8')) as Trace, options));
  console.log(json ? JSON.stringify(comparisons, null, 2) : comparisons.map(table).join('\n\n'));
}

if (import.meta.main) main(process.argv.slice(2));
