// Touch the paired browser mirror in headless Chrome. Only a matching change in the
// simulator fixture's H.264 pixels counts as a response. No direct simulator input.
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { summariseHost, type HostSecond, type Options, type Page } from './bench.ts';
import { buildReport, quantile, type BenchSnapshot } from '../src/lib/bench.ts';
import { marketFrame } from './market-frame.ts';

interface Gesture {
  down: number;
  move?: number;
  up?: number;
  expected: number;
  action?: number;
  native?: number;
  visible?: number;
  captureUs?: number;
  offsets: { at: number; value: number }[];
}

// Installed once per page. Measure from the browser event's own timestamp. Check the canvas
// immediately after the actual draw, avoiding a second animation-frame loop's scheduling lag.
function observe(readMarket: typeof marketFrame) {
  const bench = globalThis.tetherBench!;
  const stage = document.querySelector<HTMLElement>('#stage')!;
  const canvas = document.querySelector<HTMLCanvasElement>('#screen')!;
  const ctx = canvas.getContext('2d')!;
  const { width, height } = canvas;
  const pointHeight = Number(stage.dataset.pointHeight);
  const read = () => readMarket(ctx, ctx.getImageData(0, Math.floor(height * 0.18), width, 1).data, pointHeight);
  const nowOnPage = (stamp: number) => {
    const time = bench.hostTimeMs(0)! + stamp;
    const period = 2 ** 24;
    return time + Math.round((performance.now() - time) / period) * period;
  };
  const first = read();
  if (stage.dataset.transport !== 'h264' || !pointHeight || !first.aligned || first.tops.includes(-1)
    || Math.abs(performance.now() - nowOnPage(first.quote)) > 500) throw new Error('Expected the live crypto fixture over H.264.');
  const box = canvas.getBoundingClientRect();
  const gestures: Gesture[] = [];
  let current: Gesture | undefined, previousEvent = first.event, offset = first.offset;
  let failure = '';
  new MutationObserver(() => {
    if (stage.dataset.live !== 'true') failure = 'Lost stream';
    if (stage.dataset.transport !== 'h264') failure = 'Transport changed';
  }).observe(stage, { attributes: true, attributeFilter: ['data-live', 'data-transport'] });
  stage.addEventListener('pointerdown', e => {
    const x = (e.clientX - box.x) / box.width, y = (e.clientY - box.y) / box.height;
    const expected = y < 0.45 ? 21 + Math.floor((x - 0.05) / 0.225)
      : 1 + Math.floor((y - 0.48 + offset / pointHeight) / 0.082);
    current = { down: e.timeStamp, expected, offsets: [] };
    gestures.push(current);
  }, true);
  const movement = (e: PointerEvent) => {
    if (current && e.buttons && current.up === undefined) {
      current.move ??= e.timeStamp;
      current.expected = 31;
    }
  };
  stage.addEventListener('pointerrawupdate', movement as EventListener, true);
  stage.addEventListener('pointermove', movement, true);
  stage.addEventListener('pointerup', e => { if (current) current.up = e.timeStamp; }, true);
  const draw = bench.frameDrawn.bind(bench);
  bench.frameDrawn = (captureUs, refresh, delay) => {
    draw(captureUs, refresh, delay);
    if (canvas.hidden || canvas.width !== width || canvas.height !== height || stage.dataset.transport !== 'h264') {
      failure = 'Transport or resolution changed';
    }
    if (!current || failure || (current.visible !== undefined && current.expected !== 31)) return;
    const value = read();
    const moved = value.offset !== offset;
    offset = value.offset;
    if (current.visible === undefined && previousEvent !== value.event && current.expected === value.action &&
        (value.action === 31 ? moved && value.aligned : current.up !== undefined && value.selected)) {
      current.visible = performance.now();
      current.captureUs = captureUs;
      current.native = nowOnPage(value.event);
      current.action = value.action;
      previousEvent = value.event;
    }
    if (current.action === 31 && moved && value.aligned) {
      current.offsets.push({ at: refresh ?? performance.now(), value: offset });
    }
  };
  (globalThis as any).takeGestures = () => {
    if (failure || stage.dataset.live !== 'true') throw new Error(failure || 'Lost stream');
    return gestures.splice(0);
  };
  return { width, height, x: box.x, y: box.y, w: box.width, h: box.height };
}

type Box = ReturnType<typeof observe>;

// All events stay inside the isolated Chrome target, through the same page input controller
// and paired connection used by a person. Pause before lifting to keep the drag reproducible.
async function cycle(page: Page, box: Box, start: number, rate: number) {
  const until = (at: number) => sleep(Math.max(0, start + at - performance.now()));
  const send = (type: string, x: number, y: number) => page.send('Input.dispatchMouseEvent', {
    type, x: box.x + x * box.w, y: box.y + y * box.h, button: 'left',
    buttons: type === 'mouseReleased' ? 0 : 1, clickCount: type === 'mouseMoved' ? 0 : 1,
  });
  async function tap(at: number, x: number, y: number) {
    await until(at);
    await send('mousePressed', x, y);
    await sleep(45);
    await send('mouseReleased', x, y);
  }
  async function drag(at: number, from: number, to: number) {
    await until(at);
    await send('mousePressed', 0.48, from);
    const count = Math.round(rate * 1.2);
    const pending = new Set<Promise<unknown>>();
    for (let i = 1; i <= count; ++i) {
      await until(at + 1200 * i / count);
      // Ease out over the last fifth so the next tap selects a row instead of stopping a fling.
      const t = i / count;
      const distance = (t <= 0.8 ? t : 0.9 - 2.5 * (1 - t) ** 2) / 0.9;
      const move = send('mouseMoved', 0.48, from + (to - from) * distance);
      pending.add(move);
      void move.then(() => pending.delete(move), () => {});
      if (pending.size >= 8) await Promise.race(pending);
    }
    await Promise.all(pending);
    await until(at + 1330);
    await send('mouseReleased', 0.48, to);
  }
  await tap(297, 0.39, 0.39);
  await tap(921, 0.45, 0.603);
  await tap(1512, 0.61, 0.39);
  await drag(2150, 0.9, 0.58);
  await tap(3991, 0.84, 0.39);
  await tap(4553, 0.45, 0.685);
  await tap(5159, 0.45, 0.603);
  await tap(5811, 0.39, 0.39);
  await drag(6400, 0.52, 0.91);
  await tap(8311, 0.45, 0.767);
  await tap(8854, 0.16, 0.39);
  await tap(9513, 0.45, 0.521);
}

function distribution(values: number[]) {
  if (!values.length) return null;
  return { count: values.length, median: quantile(values, 0.5), p95: quantile(values, 0.95), max: Math.max(...values) };
}

export function analyseTouches(gestures: Gesture[], frames: BenchSnapshot['frames']) {
  const lookup = new Map(frames.map(frame => [frame.captureUs, frame]));
  const taps: number[] = [], holds: number[] = [], down: number[] = [], drags: number[] = [], gaps: number[] = [];
  const toApp: number[] = [], toCapture: number[] = [], toDecoder: number[] = [], toCanvas: number[] = [];
  let missed = 0;
  for (const g of gestures) {
    const frame = g.captureUs === undefined ? undefined : lookup.get(g.captureUs);
    if (g.visible === undefined || g.native === undefined || g.up === undefined || g.expected !== g.action ||
        g.visible < (g.move ?? g.up) || !frame || frame.captureMs === undefined ||
        frame.decodedMs === undefined || frame.drawnMs === undefined) {
      missed++;
      continue;
    }
    if (g.move !== undefined) {
      const positions = g.offsets;
      if (positions.length < 2 || Math.abs(positions.at(-1)!.value - positions[0].value) < 100) {
        missed++;
        continue;
      }
      drags.push(g.visible - g.move);
      for (let i = 1; i < positions.length; i++) gaps.push(positions[i].at - positions[i - 1].at);
    } else {
      taps.push(g.visible - g.up);
      holds.push(g.up - g.down);
      down.push(g.visible - g.down);
      toApp.push(g.native - g.up);
      toCapture.push(frame.captureMs - g.native);
      toDecoder.push(frame.decodedMs - frame.captureMs);
      toCanvas.push(g.visible - frame.decodedMs);
    }
  }
  return {
    events: gestures.length, missed, tapMs: distribution(taps), pressMs: distribution(down), heldMs: distribution(holds),
    firstMoveMs: distribution(drags), scrollFps: gaps.length ? gaps.length * 1000 / gaps.reduce((a, b) => a + b) : null,
    scrollGapMs: distribution(gaps), releaseToAppMs: distribution(toApp), appToCaptureMs: distribution(toCapture),
    captureToDecodeMs: distribution(toDecoder), decodeToCanvasMs: distribution(toCanvas),
  };
}

export async function measureTouches(page: Page, options: Options, hostPid: number, appPid: number,
  runtime: string, deviceType: string, hostSeconds: HostSecond[]) {
  const rss = (pid: number) => Number(execFileSync('ps', ['-p', String(pid), '-o', 'rss='], { encoding: 'utf8' })) / 1024;
  const memory = async () => ({
    hostMiB: rss(hostPid), appMiB: rss(appPid),
    jsHeapMiB: Number((await page.send('Runtime.getHeapUsage')).usedSize) / 2 ** 20,
  });
  await sleep(options.warmup * 1000);
  const box = await page.evaluate<Box>(`(${observe})(${marketFrame})`);
  const browser = await page.evaluate<string>('navigator.userAgent');
  const initial = await memory();
  const start = await page.now(), origin = performance.now(), hostFrom = Date.now();
  const gestures: Gesture[] = [], windows = [];
  const trace: BenchSnapshot = { frames: [], refreshes: [], longTasks: [], decoderResets: [], keyframeRequests: [], modelFrames: [] };
  let from = start;
  mkdirSync(dirname(options.out), { recursive: true });
  for (let elapsed = 0; elapsed < options.seconds; elapsed += 10) {
    await cycle(page, box, origin + elapsed * 1000, options.dragRate);
    if ((elapsed + 10) % 60 && elapsed + 10 < options.seconds) continue;
    const to = start + (elapsed + 10) * 1000;
    await sleep(Math.max(0, to + 100 - await page.now()));
    // Drain before the page's bounded recorder wraps, even for a long soak.
    const batch = await page.evaluate<{ events: Gesture[]; data: BenchSnapshot }>(`(() => {
      const s = tetherBench.snapshot(), after = ${from === start ? start - 250 : from}, end = ${to};
      const keep = t => t >= after && t < end;
      return { events: takeGestures(), data: {
        frames: s.frames.filter(f => keep(f.arrivedMs)), refreshes: s.refreshes.filter(r => keep(r.t)),
        longTasks: s.longTasks.filter(e => keep(e.start)), decoderResets: s.decoderResets.filter(keep),
        keyframeRequests: s.keyframeRequests.filter(keep), modelFrames: [],
      }};
    })()`);
    const { events, data } = batch;
    for (const key of ['frames', 'refreshes', 'longTasks', 'decoderResets', 'keyframeRequests'] as const) {
      (trace[key] as unknown[]).push(...data[key]);
    }
    gestures.push(...events);
    const stats = analyseTouches(events, data.frames);
    // Include the preceding frames so a held picture at the boundary counts as a repeat.
    const report = buildReport({
      ...data, frames: trace.frames.slice(-data.frames.length - 30), refreshes: trace.refreshes.slice(-data.refreshes.length - 30),
    }, from, to);
    const window = { seconds: elapsed + 10, stats, memory: await memory(), report };
    windows.push(window);
    console.log(JSON.stringify({ seconds: elapsed + 10, fps: report.rates.presented, repeatPct: report.repeated.share * 100,
      gapP95: report.presentationInterval?.p95, missed: stats.missed, tap: stats.tapMs, pan: stats.firstMoveMs,
      scrollFps: stats.scrollFps, memory: window.memory, resets: report.dropped.decoderResets,
      drops: report.dropped.total, maxGap: report.presentationInterval?.max }));
    from = to;
  }
  const end = start + options.seconds * 1000;
  const stats = analyseTouches(gestures, trace.frames);
  const report = buildReport(trace, start, end);
  const streams = new Set(hostSeconds.filter(s => s.arrivedMs >= hostFrom).map(s => s.stream)).size;
  const valid = streams <= 1 && stats.missed === 0 && stats.tapMs?.count === options.seconds &&
    stats.firstMoveMs?.count === options.seconds / 5 && !page.consoleErrors.length;
  if (options.trace) {
    mkdirSync(options.trace, { recursive: true });
    writeFileSync(join(options.trace, 'touch.json'), JSON.stringify({ name: 'touch', fromMs: start, toMs: end, timeline: trace, gestures }));
  }
  writeFileSync(options.out, JSON.stringify({
    valid, label: options.label, runtime, deviceType, browser, viewport: options.viewport,
    width: box.width, height: box.height, warmup: options.warmup, dragRate: options.dragRate,
    initial, windows, stats, report, streams, consoleErrors: page.consoleErrors.length,
    host: summariseHost(hostSeconds, hostFrom, hostFrom + options.seconds * 1000),
  }, null, 2) + '\n');
  console.log(JSON.stringify(stats));
  if (!valid) throw new Error(`Incomplete touch run: ${streams} streams, ${stats.events} inputs, ${stats.missed} unmatched. ${page.consoleErrors.join('\n')}`);
}
