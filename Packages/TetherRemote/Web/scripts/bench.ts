// Measures how smoothly the browser page shows a device's video stream, headless.
//
//   Scripts/bench-web.sh [options]        (or: make bench-web ARGS="...")
//   Scripts/bench-web.sh summarize report.json...   the median of several runs, as a table
//
// It builds the page and the demo host, starts `tether-remote-host --demo --animate` on free ports
// with a temporary state folder, starts a headless Google Chrome with a temporary profile, opens
// the page with `?bench`, and runs the scenarios (idle, drag, ui-churn, duo-fold, stall) for
// about ten seconds each, collecting `tetherBench.report()` and the host's statistics lines for
// the same window. The `jitter` scenario is `idle` against a host of its own whose frames are
// delivered unevenly (`--jitter`). Then it runs `idle` once more at 30 frames a second, and checks the
// instrument itself (the stall scenario must show up as long tasks and judder; the 30 a second
// stream must be reported as about 30 presented frames a second). The report goes to standard
// output as a table and as JSON and to a file. Nothing is shown on screen, the person's own
// Chrome profile and Tether app are not touched, and Chrome, the host and the temporary folders
// are removed whatever happens.
//
// With `--simulator <udid>` the source is a real simulator instead of the demo host: the host
// serves only that simulator (`--only`), a small HTTP server on this Mac serves
// `scripts/sim-content.html`, the simulator's browser opens it (`simctl openurl`), and the
// `sim-*` scenarios run against what the simulator really delivers. The simulator must be one of
// the `TetherTest-` devices, booted by `Scripts/with-simulator.sh`, which holds the machine-wide
// simulator slot for the run; the runner refuses to start without it.
//
// With `--standalone` the source is the standalone daemon `tether-daemon` in demo mode, the program
// `tether serve` starts, on a port, a socket and a state folder of its own, serving the page built
// from this checkout. Its demo devices redraw only when touched, so the one scenario,
// `standalone-drag`, drags on the page: video arrives only if the touches reach the device.
//
// Needs Node.js 22.18 or later (WebSocket and fetch are built in; the DevTools Protocol is
// spoken directly, so there is no dependency).

import { execFileSync, spawn } from 'node:child_process';
import { createServer as createHttpServer } from 'node:http';
import type { Server } from 'node:http';
import { createHash } from 'node:crypto';
import type { ChildProcess } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { quantile } from '../src/lib/bench.ts';
import { startLink } from './link.ts';
import type { LinkShape } from './link.ts';

const ROOT = resolve(import.meta.dirname, '../../../..');
const REMOTE_PACKAGE = join(ROOT, 'Packages/TetherRemote');
const DAEMON_PACKAGE = join(ROOT, 'Packages/TetherDaemon');
/** Where `Scripts/build-remote-core.sh` puts the built page. */
const WEB_ROOT = join(REMOTE_PACKAGE, 'Sources/TetherRemoteHost/Web');

/** The scenarios against the demo host. */
export const DEMO_SCENARIOS = ['idle', 'drag', 'ui-churn', 'duo-fold', 'stall', 'jitter', 'jitter-stamped', 'bursts'] as const;
/**
 * Poor links between the host and the page (scripts/link.ts), each on a host of its own: a thin
 * link, one that stops now and then, and one that drops the connection once. Long and about the
 * link rather than the picture, so they run only when named in `--scenarios`.
 */
export const LINK_SCENARIOS = ['thin-link', 'stalling-link', 'dropped-link'] as const;
/**
 * A source that withholds a few frames twice a second and then delivers them together, as a device
 * over Wi-Fi does. Only when named: `jitter-stamped` and `bursts` cover the page's side of it.
 */
export const SOURCE_SCENARIOS = ['source-bursts'] as const;
/** The demo scenarios that need a host of their own. */
const UNEVEN_SCENARIOS = ['jitter', 'jitter-stamped', 'bursts', ...LINK_SCENARIOS, ...SOURCE_SCENARIOS] as const;
/** The scenarios against a real simulator (`--simulator`). */
export const SIMULATOR_SCENARIOS = ['sim-animation', 'sim-scroll', 'sim-pause', 'sim-detail', 'sim-detail-text', 'sim-duo-fold'] as const;
/**
 * The scenarios that switch back and forth (devices, the Tools panel's tabs, hiding the page, a
 * second page) for a while and compare the Duo's folds before and after: against the demo host,
 * and against two simulators. Long, so they run only when named in `--scenarios`.
 */
export const SWITCHING_SCENARIOS = ['switching', 'sim-switching'] as const;
/** The thin link's rate and added delay, and the stalling link's stalls. */
const LINK_MBPS = 8;
const LINK_DELAY_MS = 20;
const LINK_STALL_MS = 600;
const LINK_STALL_EVERY_MS = 5_000;
/** The scenarios against the standalone daemon (`--standalone`). */
export const STANDALONE_SCENARIOS = ['standalone-drag'] as const;
const SCENARIOS = [...DEMO_SCENARIOS, ...LINK_SCENARIOS, ...SOURCE_SCENARIOS, ...SIMULATOR_SCENARIOS, ...STANDALONE_SCENARIOS, ...SWITCHING_SCENARIOS] as const;
type ScenarioName = (typeof SCENARIOS)[number];

/** Only simulators with this name prefix are ever driven (see Scripts/with-simulator.sh). */
export const TEST_SIMULATOR_PREFIX = 'TetherTest-';

const USAGE = `usage: Scripts/bench-web.sh [options]
       Scripts/bench-web.sh touch --simulator <udid> [--seconds <multiple of 10>] [--out <file>] [--trace <dir>]
       Scripts/bench-web.sh summarize <report.json>...

  --out <file>         write the JSON report here, and the table beside it as <file>.txt
                       (default: .reference/bench/bench-<date>.json, which Git ignores)
  --label <text>       a name to keep in the report (for example "baseline")
  --seconds <n>        seconds each scenario runs (default 10)
  --warmup <n>         seconds of warm-up before the first scenario (default 4)
  --animate <fps>      frames a second of the demo devices' pictures (default 60)
  --jitter <ms>        how late, at most, the jitter scenario's host delivers each frame
                       (default 8; the other scenarios' host delivers on time); jitter-stamped
                       does the same and stamps each frame with the time it was drawn
  --burst-ms <ms>      how long the bursts scenario's link holds back what the host sends, twice
                       a second, before delivering it at once (default 50, from 1 to 250); the
                       host stamps each frame with the time it was drawn
  --burst-frames <n>   how many frames the source-bursts scenario's host withholds twice a second,
                       before delivering them together, each stamped with the time it was drawn
                       (default 3, from 1 to 4)
  --web-root <dir>     have the host serve the page from this folder (another build of the page,
                       to compare it with this one against the same host)
  --drag-rate <n>      pointer moves a second in the scenarios that drag (default 90, between
                       the 60 and 120 a person's dragging produces on a 60 Hz and a 120 Hz display)
  --scenarios <list>   comma-separated subset of ${DEMO_SCENARIOS.join(', ')} against the demo
                       host (default: all; ${LINK_SCENARIOS.join(', ')} only when named:
                       ${LINK_MBPS} Mb/s with ${LINK_DELAY_MS} ms more delay, ${LINK_STALL_MS} ms stalls every
                       ${LINK_STALL_EVERY_MS / 1000} s, the connection cut halfway; and ${SOURCE_SCENARIOS.join(', ')},
                       also only when named), or of ${SIMULATOR_SCENARIOS.join(', ')} with
                       --simulator (default: all; sim-duo-fold needs an iPhone Duo)
  --switches <n>       rounds of switching in ${SWITCHING_SCENARIOS.join(' and ')} (default 12)
  --hidden-seconds <s> how long the page stays hidden and frozen behind a second page in those
                       scenarios, every third round (default 8)
  --other-simulator <udid>  the simulator sim-switching switches to and from (a plain iPhone, or
                       a second Duo); the Duo is --simulator's. Also named TetherTest-... and
                       booted in the same slot
  --simulator <udid>   measure this simulator instead of the demo host: the host serves only it,
                       and moving content is opened in its browser. It must be named TetherTest-...
                       and booted, so start the run as
                         Scripts/with-simulator.sh <udid> Scripts/heavy.sh --alone Scripts/bench-web.sh --simulator <udid>
                       after building with --build-only. Implies --no-build and --no-30fps-check
  --standalone         measure the standalone daemon (tether-daemon --demo) instead of the demo
                       host: the one scenario ${STANDALONE_SCENARIOS.join(', ')} drags on its demo iPhone.
                       Implies --no-30fps-check; --animate and --jitter do not apply
  --build-only         build the page and the host (with --standalone, the daemon), then stop
  --no-30fps-check     skip the extra idle run at 30 frames a second
  --no-build           use the host and page as already built
  --chrome <path>      Google Chrome's executable (default: $TETHER_BENCH_CHROME, else
                       /Applications/Google Chrome.app)
  --trace <dir>        also keep each scenario's recorded timeline (every frame's times, every
                       refresh) as <dir>/<label>-<scenario>.json, to look at what a figure hides
  --duo-screenshots <dir>  capture the Duo in both settled poses and in motion after measurement
  --viewport <WxH@D>   the page's size and device pixel ratio (default 1440x900@2)
  --help
`;

export interface Options {
  out: string;
  label: string;
  seconds: number;
  warmup: number;
  animate: number;
  jitter: number;
  /** How many frames the source-bursts scenario's host withholds at a time. */
  burstFrames: number;
  /** How long the bursts scenario's link holds back what the host sends, in ms. */
  burstMs: number;
  /** A folder the host serves the page from, in place of its own. */
  webRoot?: string;
  /** Pointer moves a second in the scenarios that drag. */
  dragRate: number;
  scenarios: ScenarioName[];
  check30: boolean;
  build: boolean;
  buildOnly: boolean;
  /** The simulator to measure, in place of the demo host. */
  simulator?: string;
  /** The second simulator `sim-switching` switches to and from. */
  otherSimulator?: string;
  /** Rounds of switching in the switching scenarios. */
  switches: number;
  /** How long the page stays hidden (and frozen) behind a second page each time. */
  hiddenSeconds: number;
  /** Measure the standalone daemon, in place of the demo host. */
  standalone?: boolean;
  chrome: string;
  duoScreenshots?: string;
  /** A folder to keep each scenario's recorded timeline in. */
  trace?: string;
  viewport: { width: number; height: number; ratio: number };
}

/** A bad command line: the message is printed alone and the run ends with status 1. */
export class UsageError extends Error {}

const UDID_PATTERN = /^[0-9A-F]{8}(?:-[0-9A-F]{4}){3}-[0-9A-F]{12}$/i;

export function parseOptions(argv: string[]): Options {
  const options: Options = {
    out: '',
    label: '',
    seconds: 10,
    warmup: 4,
    animate: 60,
    jitter: 8,
    burstMs: 50,
    burstFrames: 3,
    dragRate: 90,
    switches: 12,
    hiddenSeconds: 8,
    scenarios: [...DEMO_SCENARIOS],
    check30: true,
    build: true,
    buildOnly: false,
    chrome: process.env.TETHER_BENCH_CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    viewport: { width: 1440, height: 900, ratio: 2 },
  };
  const rest = [...argv];
  let scenariosGiven = false;
  const value = (flag: string): string => {
    const next = rest.shift();
    if (next === undefined) fail(`${flag} needs a value\n\n${USAGE}`);
    return next;
  };
  while (rest.length > 0) {
    const argument = rest.shift() as string;
    switch (argument) {
      case '--out': options.out = resolve(value(argument)); break;
      case '--label': options.label = value(argument); break;
      case '--seconds': options.seconds = Number(value(argument)); break;
      case '--warmup': options.warmup = Number(value(argument)); break;
      case '--animate': options.animate = Number(value(argument)); break;
      case '--jitter': options.jitter = Number(value(argument)); break;
      case '--burst-ms': options.burstMs = Number(value(argument)); break;
      case '--burst-frames': options.burstFrames = Number(value(argument)); break;
      case '--web-root': options.webRoot = resolve(value(argument)); break;
      case '--drag-rate': options.dragRate = Number(value(argument)); break;
      case '--scenarios': {
        const names = value(argument).split(',').map((name) => name.trim()).filter(Boolean);
        if (names.length === 0) fail('--scenarios needs at least one scenario');
        if (new Set(names).size !== names.length) fail('--scenarios lists each scenario at most once');
        for (const name of names) {
          if (!(SCENARIOS as readonly string[]).includes(name)) fail(`unknown scenario ${name}\n\n${USAGE}`);
        }
        options.scenarios = names as ScenarioName[];
        scenariosGiven = true;
        break;
      }
      case '--simulator': {
        const udid = value(argument);
        if (!UDID_PATTERN.test(udid)) fail(`--simulator takes a simulator's UDID, not "${udid}"`);
        options.simulator = udid.toUpperCase();
        break;
      }
      case '--other-simulator': {
        const udid = value(argument);
        if (!UDID_PATTERN.test(udid)) fail(`--other-simulator takes a simulator's UDID, not "${udid}"`);
        options.otherSimulator = udid.toUpperCase();
        break;
      }
      case '--switches': options.switches = Number(value(argument)); break;
      case '--hidden-seconds': options.hiddenSeconds = Number(value(argument)); break;
      case '--standalone': options.standalone = true; break;
      case '--build-only': options.buildOnly = true; break;
      case '--no-30fps-check': options.check30 = false; break;
      case '--no-build': options.build = false; break;
      case '--trace': options.trace = resolve(value(argument)); break;
      case '--duo-screenshots': options.duoScreenshots = resolve(value(argument)); break;
      case '--chrome': options.chrome = resolve(value(argument)); break;
      case '--viewport': {
        const match = /^(\d+)x(\d+)(?:@(\d+(?:\.\d+)?))?$/.exec(value(argument));
        if (!match) fail('--viewport takes WIDTHxHEIGHT@RATIO, for example 1440x900@2');
        options.viewport = { width: Number(match[1]), height: Number(match[2]), ratio: Number(match[3] ?? 1) };
        break;
      }
      case '-h': case '--help': console.log(USAGE); process.exit(0); break;
      default: fail(`unknown argument ${argument}\n\n${USAGE}`);
    }
  }
  const simulatorNames: readonly string[] = [...SIMULATOR_SCENARIOS, 'sim-switching'];
  const standaloneNames = STANDALONE_SCENARIOS as readonly string[];
  if (!options.standalone) {
    const standaloneOnly = options.scenarios.filter((name) => standaloneNames.includes(name));
    if (standaloneOnly.length > 0) fail(`${standaloneOnly.join(', ')} measures the standalone daemon: pass --standalone`);
  }
  if (options.standalone) {
    if (options.simulator) fail('--standalone and --simulator measure different hosts: pass one of them');
    if (options.duoScreenshots) fail('--duo-screenshots needs the development host: leave out --standalone');
    if (!scenariosGiven) options.scenarios = [...STANDALONE_SCENARIOS];
    const others = options.scenarios.filter((name) => !standaloneNames.includes(name));
    if (others.length > 0) fail(`${others.join(', ')} measure another host; with --standalone use ${STANDALONE_SCENARIOS.join(', ')}`);
    options.check30 = false;
  } else if (options.simulator) {
    // A real simulator is measured with the scenarios made for one, on a host that is already built.
    if (!scenariosGiven) options.scenarios = [...SIMULATOR_SCENARIOS];
    const demoOnly = options.scenarios.filter((name) => !simulatorNames.includes(name));
    if (demoOnly.length > 0) fail(`${demoOnly.join(', ')} measure the demo host; with --simulator use ${SIMULATOR_SCENARIOS.join(', ')}`);
    options.build = false;
    options.check30 = false;
  } else {
    const simulatorOnly = options.scenarios.filter((name) => simulatorNames.includes(name));
    if (simulatorOnly.length > 0) fail(`${simulatorOnly.join(', ')} need a simulator: pass --simulator <udid>`);
  }
  for (const [name, number] of [['--seconds', options.seconds], ['--warmup', options.warmup], ['--animate', options.animate]] as const) {
    if (!Number.isFinite(number) || number <= 0) fail(`${name} takes a positive number`);
  }
  if (!Number.isInteger(options.switches) || options.switches < 1) fail('--switches takes a whole number of rounds, at least 1');
  if (!(options.hiddenSeconds >= 8)) fail('--hidden-seconds takes a number of seconds, at least 8 (a fold on the second page takes that long)');
  if (options.scenarios.includes('sim-switching') && !options.otherSimulator) {
    fail('sim-switching switches between two simulators: pass --other-simulator <udid> too');
  }
  if (!Number.isFinite(options.jitter) || options.jitter < 0) fail('--jitter takes a number of milliseconds');
  if (!Number.isFinite(options.burstMs) || options.burstMs < 1 || options.burstMs > 250) fail('--burst-ms takes 1 to 250 milliseconds');
  if (!Number.isInteger(options.burstFrames) || options.burstFrames < 1 || options.burstFrames > 4) fail('--burst-frames takes a number of frames, from 1 to 4');
  if (!Number.isFinite(options.dragRate) || options.dragRate < 1 || options.dragRate > 1000) fail('--drag-rate takes a number of moves a second, from 1 to 1000');
  if (options.chrome.endsWith('.app')) options.chrome = join(options.chrome, 'Contents/MacOS/Google Chrome');
  if (!options.out) {
    const stamp = new Date().toISOString().replace(/[:T]/g, '-').replace(/\..*/, '');
    options.out = join(ROOT, '.reference/bench', `bench-${stamp}${options.label ? `-${options.label}` : ''}.json`);
  }
  return options;
}

function fail(message: string): never {
  throw new UsageError(message);
}

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

// MARK: Cleanup

/** Everything to undo when the run ends, however it ends. */
const cleanups: Array<() => Promise<void> | void> = [];
let cleaningUp = false;

async function cleanup(): Promise<void> {
  if (cleaningUp) return;
  cleaningUp = true;
  for (const undo of cleanups.splice(0).reverse()) {
    try {
      await undo();
    } catch (error) {
      console.error(`cleanup: ${error instanceof Error ? error.message : error}`);
    }
  }
}

for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP'] as const) {
  process.on(signal, () => {
    console.error(`\n${signal}: stopping`);
    void cleanup().finally(() => process.exit(130));
  });
}

async function stopProcess(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise<void>((done) => child.once('exit', () => done()));
  child.kill('SIGTERM');
  const timeout = sleep(3000).then(() => {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
  });
  await Promise.race([exited, timeout]);
  await exited;
}

function makeTemporaryFolder(name: string): string {
  const folder = mkdtempSync(join(tmpdir(), `tether-bench-${name}-`));
  // A Chrome helper may still be closing its profile after the parent exits.
  cleanups.push(() => rmSync(folder, { recursive: true, force: true, maxRetries: 3 }));
  return folder;
}

async function freePort(): Promise<number> {
  return await new Promise<number>((done, failed) => {
    const server = createServer();
    server.once('error', failed);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      const port = typeof address === 'object' && address ? address.port : 0;
      server.close(() => done(port));
    });
  });
}

// MARK: Build

function run(command: string, args: string[], cwd: string): void {
  console.log(`==> ${[command, ...args].map((part) => part.replace(ROOT, '.')).join(' ')}`);
  execFileSync(command, args, { cwd, stdio: 'inherit' });
}

function build(standalone = false): void {
  const heavy = join(ROOT, 'Scripts/heavy.sh');
  // The daemon also links the agent server, which needs the Rust core and its bindings.
  if (standalone) run(heavy, [join(ROOT, 'Scripts/build-core.sh')], ROOT);
  run(heavy, [join(ROOT, 'Scripts/build-remote-core.sh')], ROOT);
  const [product, folder] = standalone ? ['tether-daemon', DAEMON_PACKAGE] : ['tether-remote-host', REMOTE_PACKAGE];
  run(heavy, ['swift', 'build', '-j', '8', '--product', product], folder);
}

function builtBinary(folder: string, product: string, what: string): string {
  const binPath = execFileSync('swift', ['build', '--product', product, '--show-bin-path'], {
    cwd: folder,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'ignore'],
  }).trim();
  const binary = join(binPath, product);
  if (!existsSync(binary)) fail(`the ${what} is not built: ${binary} is missing (run without --no-build)`);
  return binary;
}

// MARK: Host

/** One line of the host's once-a-second stream statistics, with when it arrived here. */
export interface HostSecond {
  arrivedMs: number;
  /** Time between the display's pictures that second, in ms: shortest, median, longest. */
  gapMs?: { min: number; median: number; max: number } | null;
  /** The median and the worst time from the display delivering a picture to its encoded frame, in ms. */
  encodeMs?: { median: number; worst: number };
  /** The encoder's target bitrate at the end of that second, in megabits a second. */
  targetMbps?: number;
  /** The encoded picture's size, `width×height`. */
  size?: string;

  stream: number;
  source: number;
  encoded: number;
  paced: number;
  replaced: number;
  congested: number;
  encoderDropped: number;
  sent: number;
  mbps: number;
  keyframes: number;
}

/**
 * Reads "stream 3: source 60/s encoded 60/s (paced 12, replaced 0, congested 0) encoder dropped 0
 * failed 0 sent 60/s 1.20 Mb/s (largest 41 KB, 1 key) ...": see StreamStatistics.describe in the
 * host. A line without "failed", from an older host, parses too.
 */
export function parseStatisticsLine(line: string, arrivedMs: number): HostSecond | null {
  const match = /stream (\d+): source (\d+)\/s encoded (\d+)\/s \(paced (\d+), replaced (\d+), congested (\d+)\) encoder dropped (\d+)(?: failed \d+)? sent (\d+)\/s ([\d.]+) Mb\/s \(largest \d+ KB, (\d+) key\)/.exec(line);
  if (!match) return null;
  const [, stream, source, encoded, paced, replaced, congested, encoderDropped, sent, mbps, keyframes] = match;
  const rest = /arrival→encoded ([\d.]+)\/([\d.]+) ms gaps (-|[\d.]+)\/(-|[\d.]+)\/(-|[\d.]+) ms queued ≤\d+ KB; (\d+×\d+) at ([\d.]+) Mb\/s/.exec(line);
  return {
    arrivedMs,
    ...(rest ? {
      encodeMs: { median: Number(rest[1]), worst: Number(rest[2]) },
      gapMs: rest[3] === '-' ? null : { min: Number(rest[3]), median: Number(rest[4]), max: Number(rest[5]) },
      size: rest[6],
      targetMbps: Number(rest[7]),
    } : {}),
    stream: Number(stream),
    source: Number(source),
    encoded: Number(encoded),
    paced: Number(paced),
    replaced: Number(replaced),
    congested: Number(congested),
    encoderDropped: Number(encoderDropped),
    sent: Number(sent),
    mbps: Number(mbps),
    keyframes: Number(keyframes),
  };
}

interface Host {
  port: number;
  seconds: HostSecond[];
  model: string[];
  /** The foldable's timeline lines (`fold <stream> <host µs> start|switched|picture|done`). */
  folds: string[];
  /** The host's `live …` lines: how many of its streaming objects exist, each time that changed. */
  live: { arrivedMs: number; counts: Record<string, number> }[];
  output: string[];
  /** The pairing code the host opened. */
  code: string;
  child: ChildProcess;
}

/** The arguments that start the host: the demo devices, or only one simulator. Private to the runner, exported for tests. */
export function hostArguments(
  source: HostSource, port: number, codeFile: string, stateDir: string, webRoot?: string,
): string[] {
  const devices = 'simulator' in source
    ? [source.simulator, ...(source.others ?? [])].flatMap((udid) => ['--only', udid])
    : [
      '--demo', ...(source.animate ? ['--animate', String(source.animate)] : []),
      ...((source.jitter ?? 0) > 0 ? ['--jitter', String(source.jitter)] : []),
      ...((source.bursts ?? 0) > 0 ? ['--bursts', String(source.bursts)] : []),
      ...(source.animate && source.stamp ? ['--stamp'] : []),
      ...(source.animate && source.grain ? ['--grain'] : []),
    ];
  return [
    ...devices, '--browser', String(port), '--no-bonjour', '--pair',
    '--code-file', codeFile, '--state-dir', stateDir, '--verbose',
    ...(webRoot ? ['--web-root', webRoot] : []),
  ];
}

/** What the host serves: one simulator (and others to switch to), or the demo devices animating. */
type HostSource =
  | { simulator: string; others?: string[] }
  | { animate: number; jitter?: number; bursts?: number; stamp?: boolean; grain?: boolean };

/** The page folder every host of this run serves (`--web-root`), if not its own. */
let hostWebRoot: string | undefined;

async function startHost(
  binary: string, animate: number, label: string, jitter: number | Omit<Extract<HostSource, { animate: number }>, 'animate'> = 0,
  simulator?: string, others: string[] = [],
): Promise<Host> {
  const state = makeTemporaryFolder(`host-${label}`);
  const codeFile = join(state, 'pairing-code.txt');
  const stateDir = join(state, 'state');
  mkdirSync(stateDir);
  const port = await freePort();
  const uneven = typeof jitter === 'number' ? { jitter } : jitter;
  const args = hostArguments(simulator ? { simulator, others } : { animate, ...uneven }, port, codeFile, stateDir, hostWebRoot);
  const child = spawn(binary, args, { stdio: ['ignore', 'pipe', 'pipe'] });
  cleanups.push(() => stopProcess(child));
  const host: Host = { port, seconds: [], model: [], folds: [], live: [], output: [], code: '', child };
  let pending = '';
  const take = (chunk: Buffer) => {
    pending += chunk.toString('utf8');
    let newline: number;
    while ((newline = pending.indexOf('\n')) >= 0) {
      const line = pending.slice(0, newline);
      pending = pending.slice(newline + 1);
      host.output.push(line);
      if (host.output.length > 2000) host.output.shift();
      const second = parseStatisticsLine(line, Date.now());
      if (second) host.seconds.push(second);
      if (line.startsWith('model ')) host.model.push(line);
      if (line.startsWith('fold ')) host.folds.push(line);
      if (line.startsWith('live ')) host.live.push({ arrivedMs: Date.now(), counts: parseLiveCounts(line) });
    }
  };
  child.stdout.on('data', take);
  child.stderr.on('data', take);
  let exited: string | null = null;
  child.once('exit', (code, signal) => { exited = `exited with ${code ?? signal}`; });
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (exited) fail(`the host ${exited}:\n${host.output.slice(-20).join('\n')}`);
    if (existsSync(codeFile)) {
      host.code = readFileSync(codeFile, 'utf8').trim();
      if (host.code) break;
    }
    await sleep(100);
  }
  if (!host.code) fail(`the host did not open pairing in time:\n${host.output.slice(-20).join('\n')}`);
  return host;
}

// MARK: Standalone daemon

/** The longest Unix socket path the daemon accepts, in bytes. */
export const SOCKET_PATH_LIMIT = 103;

/** Why the daemon cannot listen on this socket path, or null when it can. */
export function socketPathRefusal(path: string): string | null {
  const bytes = Buffer.byteLength(path, 'utf8');
  if (bytes <= SOCKET_PATH_LIMIT) return null;
  return `the daemon's socket path is ${bytes} bytes long, and a Unix socket path holds at most ${SOCKET_PATH_LIMIT}: ${path}\nSet TMPDIR to a shorter folder and run again.`;
}

/**
 * The arguments that start the daemon with demo devices, on a port, a state folder and a socket of
 * the runner's own. Without them it would use the person's socket and state folder.
 */
export function daemonArguments(port: number, stateDir: string, socket: string, webRoot: string): string[] {
  return [
    '--demo', '--web', '--web-port', String(port), '--web-root', webRoot, '--pair',
    '--state-dir', stateDir, '--socket', socket, '--detached', '--json',
  ];
}

export interface Pairing {
  /** The page's address with the code in its fragment. */
  url: string;
  code: string;
  port: number;
}

/** The `pairing` event in one line of the daemon's `--json` output, or null for any other line. */
export function parsePairingEvent(line: string): Pairing | null {
  let record: unknown;
  try { record = JSON.parse(line); } catch { return null; }
  const { event, url, code, port } = (record ?? {}) as Record<string, unknown>;
  if (event !== 'pairing' || typeof url !== 'string' || typeof code !== 'string' || !url || !code) return null;
  const number = Number(port);
  if (!Number.isInteger(number) || number <= 0 || number > 65535) return null;
  return { url, code, port: number };
}

/** The pairing link with the page's frame recorder turned on. */
export function benchLink(pairingUrl: string): string {
  const url = new URL(pairingUrl);
  url.search = '?bench';
  return url.href;
}

/** Starts the daemon and waits for it to open pairing. It prints no stream statistics. */
async function startDaemon(binary: string): Promise<{ host: Host; link: string }> {
  const folder = makeTemporaryFolder('daemon');
  const stateDir = join(folder, 'state');
  mkdirSync(stateDir);
  const socket = join(folder, 'mcp.sock');
  const refusal = socketPathRefusal(socket);
  if (refusal) fail(refusal);
  const port = await freePort();
  const child = spawn(binary, daemonArguments(port, stateDir, socket, WEB_ROOT), { stdio: ['ignore', 'pipe', 'pipe'] });
  cleanups.push(() => stopProcess(child));
  const host: Host = { port, seconds: [], model: [], folds: [], live: [], output: [], code: '', child };
  let link = '';
  // Each stream is split into lines by itself, so that a message on one cannot break an event on the other.
  for (const stream of [child.stdout, child.stderr]) {
    let pending = '';
    stream.on('data', (chunk: Buffer) => {
      const lines = (pending + chunk.toString('utf8')).split('\n');
      pending = lines.pop() ?? '';
      for (const line of lines) {
        host.output.push(line);
        if (host.output.length > 2000) host.output.shift();
        const pairing = parsePairingEvent(line);
        if (pairing) {
          host.code = pairing.code;
          link = benchLink(pairing.url);
        }
      }
    });
  }
  let exited: string | null = null;
  child.once('exit', (code, signal) => { exited = `exited with ${code ?? signal}`; });
  const deadline = Date.now() + 30_000;
  while (!link && Date.now() < deadline) {
    if (exited) fail(`the daemon ${exited}:\n${host.output.slice(-20).join('\n')}`);
    await sleep(100);
  }
  if (!link) fail(`the daemon did not open pairing in time:\n${host.output.slice(-20).join('\n')}`);
  return { host, link };
}

// MARK: Simulator

export interface SimulatorInfo {
  udid: string;
  name: string;
  state: string;
  runtime: string;
  deviceType: string;
  isDuo: boolean;
}

/** Finds a simulator in the output of `xcrun simctl list devices -j`. */
export function findSimulator(listing: unknown, udid: string): SimulatorInfo | null {
  const groups = (listing as { devices?: Record<string, Array<Record<string, unknown>>> })?.devices ?? {};
  for (const [runtime, devices] of Object.entries(groups)) {
    for (const device of devices) {
      if (String(device.udid).toUpperCase() !== udid.toUpperCase()) continue;
      const deviceType = String(device.deviceTypeIdentifier ?? '');
      return {
        udid: String(device.udid),
        name: String(device.name),
        state: String(device.state),
        runtime: runtime.replace('com.apple.CoreSimulator.SimRuntime.', ''),
        deviceType: deviceType.replace('com.apple.CoreSimulator.SimDeviceType.', ''),
        isDuo: deviceType.endsWith('.iPhone-Duo'),
      };
    }
  }
  return null;
}

/**
 * Why the runner must not drive this simulator, or null when it may: it has to be a test device,
 * booted, and the run must hold the simulator slot (`Scripts/with-simulator.sh` lists the devices
 * it booted in `TETHER_SIM_UDIDS`).
 */
export function simulatorRefusal(info: SimulatorInfo | null, udid: string, environment: Record<string, string | undefined>): string | null {
  if (!info) return `no simulator has the identifier ${udid}`;
  if (!info.name.startsWith(TEST_SIMULATOR_PREFIX)) {
    return `"${info.name}" is not a test device: only simulators named ${TEST_SIMULATOR_PREFIX}... are driven. Create one and use that.`;
  }
  const held = (environment.TETHER_SIM_UDIDS ?? '').split(',').map((entry) => entry.trim().toUpperCase());
  if (!held.includes(udid.toUpperCase())) {
    return `the run does not hold the simulator slot: start it as Scripts/with-simulator.sh ${udid} Scripts/heavy.sh --alone Scripts/bench-web.sh --simulator ${udid} ...`;
  }
  if (info.state !== 'Booted') return `${info.name} is ${info.state}: Scripts/with-simulator.sh boots it before the command runs`;
  return null;
}

function simulatorInfo(udid: string): SimulatorInfo | null {
  const listing = JSON.parse(execFileSync('xcrun', ['simctl', 'list', 'devices', '-j'], { encoding: 'utf8', maxBuffer: 1 << 26 })) as unknown;
  return findSimulator(listing, udid);
}

/** What the content page said about its own animation frames, once a second. */
export interface ContentTick {
  arrivedMs: number;
  mode: string;
  fps: number;
  worstGapMs: number;
}

export interface ContentServer {
  port: number;
  ticks: ContentTick[];
  server: Server;
}

/** Serves `sim-content.html` on this Mac's loopback only, and keeps what the page reports. */
async function startContentServer(): Promise<ContentServer> {
  const html = join(import.meta.dirname, 'sim-content.html');
  const ticks: ContentTick[] = [];
  const server = createHttpServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://127.0.0.1');
    if (url.pathname === '/sim-content.html') {
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
      response.end(readFileSync(html));
    } else if (url.pathname === '/tick') {
      ticks.push({
        arrivedMs: Date.now(),
        mode: url.searchParams.get('mode') ?? '',
        fps: Number(url.searchParams.get('fps')),
        worstGapMs: Number(url.searchParams.get('worst')),
      });
      response.writeHead(204).end();
    } else {
      response.writeHead(404).end();
    }
  });
  await new Promise<void>((done, failed) => {
    server.once('error', failed);
    server.listen(0, '127.0.0.1', () => done());
  });
  cleanups.push(() => new Promise<void>((done) => { server.closeAllConnections(); server.close(() => done()); }));
  const address = server.address();
  return { port: typeof address === 'object' && address ? address.port : 0, ticks, server };
}

/** What the content page's ticks say about the host-clock window `fromMs` to `toMs`. */
export function summariseContent(ticks: readonly ContentTick[], mode: string, fromMs: number, toMs: number) {
  const inside = ticks.filter((tick) => tick.mode === mode && tick.arrivedMs > fromMs && tick.arrivedMs <= toMs + 150);
  if (inside.length === 0) return null;
  return {
    seconds: inside.length,
    fps: inside.reduce((sum, tick) => sum + tick.fps, 0) / inside.length,
    minFps: Math.min(...inside.map((tick) => tick.fps)),
    worstGapMs: Math.max(...inside.map((tick) => tick.worstGapMs)),
  };
}

/** Opens the content page in the simulator's browser, and waits until the page reports it runs. */
async function openContent(content: ContentServer, udid: string, mode: string): Promise<void> {
  const before = content.ticks.length;
  const url = `http://127.0.0.1:${content.port}/sim-content.html?mode=${mode}&run=${Date.now()}`;
  execFileSync('xcrun', ['simctl', 'openurl', udid, url], { stdio: 'ignore' });
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (content.ticks.slice(before).some((tick) => tick.mode === mode)) return;
    await sleep(200);
  }
  throw new Error(`the simulator's browser did not report running the ${mode} page within 30 s (a sheet over it, or the page blocked?)`);
}

// MARK: DevTools Protocol

interface CdpMessage {
  id?: number;
  method?: string;
  params?: Record<string, unknown>;
  result?: Record<string, unknown>;
  error?: { message: string };
  sessionId?: string;
}

class Cdp {
  #socket: WebSocket;
  #next = 1;
  #pending = new Map<number, { resolve: (value: Record<string, unknown>) => void; reject: (error: Error) => void }>();
  #listeners: Array<(message: CdpMessage) => void> = [];

  private constructor(socket: WebSocket) {
    this.#socket = socket;
    socket.addEventListener('message', (event) => {
      const message = JSON.parse(String(event.data)) as CdpMessage;
      if (message.id !== undefined) {
        const request = this.#pending.get(message.id);
        this.#pending.delete(message.id);
        if (!request) return;
        if (message.error) request.reject(new Error(`${message.error.message}`));
        else request.resolve(message.result ?? {});
      } else {
        for (const listener of this.#listeners) listener(message);
      }
    });
    socket.addEventListener('close', () => {
      for (const request of this.#pending.values()) request.reject(new Error('Chrome closed the DevTools connection'));
      this.#pending.clear();
    });
  }

  static async connect(url: string): Promise<Cdp> {
    const socket = new WebSocket(url);
    await new Promise<void>((done, failed) => {
      socket.addEventListener('open', () => done(), { once: true });
      socket.addEventListener('error', () => failed(new Error(`could not connect to ${url}`)), { once: true });
    });
    return new Cdp(socket);
  }

  send(method: string, params: Record<string, unknown> = {}, sessionId?: string): Promise<Record<string, unknown>> {
    const id = this.#next++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
  }

  on(listener: (message: CdpMessage) => void): void {
    this.#listeners.push(listener);
  }

  close(): void {
    this.#socket.close();
  }
}

interface Chrome {
  cdp: Cdp;
  child: ChildProcess;
}

/**
 * Starts headless Chrome. `backgrounding` lets it treat a page behind another as a real browser
 * treats a background tab (hidden, its timers throttled, no animation frames); without it every
 * page runs as if in front, which the measuring scenarios need.
 */
async function startChrome(executable: string, backgrounding = false): Promise<Chrome> {
  if (!existsSync(executable)) {
    fail(`Google Chrome was not found at ${executable}; set TETHER_BENCH_CHROME to its executable`);
  }
  const profile = makeTemporaryFolder('chrome');
  const args = [
    '--headless=new',
    '--remote-debugging-port=0',
    `--user-data-dir=${profile}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-extensions',
    '--disable-sync',
    '--disable-default-apps',
    '--disable-background-networking',
    ...(backgrounding ? [] : [
      '--disable-renderer-backgrounding',
      '--disable-background-timer-throttling',
      '--disable-backgrounding-occluded-windows',
    ]),
    '--mute-audio',
    'about:blank',
  ];
  const child = spawn(executable, args, { stdio: ['ignore', 'ignore', 'pipe'] });
  cleanups.push(() => stopProcess(child));
  let errors = '';
  child.stderr?.on('data', (chunk: Buffer) => { errors = (errors + chunk.toString('utf8')).slice(-4000); });
  let exited: string | null = null;
  child.once('exit', (code, signal) => { exited = `exited with ${code ?? signal}`; });
  const portFile = join(profile, 'DevToolsActivePort');
  const deadline = Date.now() + 30_000;
  while (!existsSync(portFile)) {
    if (exited) fail(`Chrome ${exited}:\n${errors}`);
    if (Date.now() > deadline) fail(`Chrome did not start in time:\n${errors}`);
    await sleep(100);
  }
  await sleep(100);
  const [port, path] = readFileSync(portFile, 'utf8').trim().split('\n');
  const cdp = await Cdp.connect(`ws://127.0.0.1:${port}${path}`);
  cleanups.push(() => cdp.close());
  return { cdp, child };
}

/** One page of the headless Chrome. */
export class Page {
  #cdp: Cdp;
  #session: string;
  #targetId: string;
  consoleErrors: string[] = [];

  private constructor(cdp: Cdp, session: string, targetId: string) {
    this.#cdp = cdp;
    this.#session = session;
    this.#targetId = targetId;
  }

  static async open(cdp: Cdp, viewport: Options['viewport']): Promise<Page> {
    const { targetId } = (await cdp.send('Target.createTarget', { url: 'about:blank' })) as { targetId: string };
    const { sessionId } = (await cdp.send('Target.attachToTarget', { targetId, flatten: true })) as { sessionId: string };
    const page = new Page(cdp, sessionId, targetId);
    cdp.on((message) => {
      if (message.sessionId !== sessionId) return;
      if (message.method === 'Runtime.exceptionThrown') {
        const details = message.params?.exceptionDetails as { text?: string; exception?: { description?: string } } | undefined;
        page.consoleErrors.push(details?.exception?.description ?? details?.text ?? 'exception');
      } else if (message.method === 'Runtime.consoleAPICalled' && message.params?.type === 'error') {
        const args = (message.params.args as Array<{ value?: unknown; description?: string }> | undefined) ?? [];
        page.consoleErrors.push(args.map((arg) => String(arg.value ?? arg.description ?? '')).join(' '));
      }
      if (page.consoleErrors.length > 50) page.consoleErrors.shift();
    });
    await page.send('Page.enable');
    await page.send('Runtime.enable');
    await page.send('Page.addScriptToEvaluateOnNewDocument', { source: PAGE_PROBE });
    await page.send('Emulation.setDeviceMetricsOverride', {
      width: viewport.width, height: viewport.height, deviceScaleFactor: viewport.ratio, mobile: false,
    });
    // The page must believe it is focused and visible, or it stops animating.
    await page.send('Emulation.setFocusEmulationEnabled', { enabled: true });
    cleanups.push(() => page.close());
    return page;
  }

  send(method: string, params: Record<string, unknown> = {}): Promise<Record<string, unknown>> {
    return this.#cdp.send(method, params, this.#session);
  }

  get targetId(): string {
    return this.#targetId;
  }

  async close(): Promise<void> {
    try { await this.#cdp.send('Target.closeTarget', { targetId: this.#targetId }); } catch { /* already gone */ }
  }

  async evaluate<T = unknown>(expression: string): Promise<T> {
    const result = (await this.send('Runtime.evaluate', {
      expression, returnByValue: true, awaitPromise: true,
    })) as { result: { value?: T }; exceptionDetails?: { text: string; exception?: { description?: string } } };
    if (result.exceptionDetails) {
      throw new Error(`in the page: ${result.exceptionDetails.exception?.description ?? result.exceptionDetails.text}`);
    }
    return result.result.value as T;
  }

  async waitFor(expression: string, what: string, timeoutMs = 30_000): Promise<void> {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (await this.evaluate<boolean>(`Boolean(${expression})`)) return;
      await sleep(100);
    }
    throw new Error(`timed out waiting for ${what}`);
  }

  async center(selector: string): Promise<{ x: number; y: number }> {
    const box = await this.evaluate<{ x: number; y: number } | null>(`(() => {
      const element = document.querySelector(${JSON.stringify(selector)});
      if (!element) return null;
      const rect = element.getBoundingClientRect();
      return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
    })()`);
    if (!box) throw new Error(`no element ${selector}`);
    return box;
  }

  /** A click with the pointer events the page sees from a real one, sent inside Chrome. */
  async click(selector: string): Promise<void> {
    const { x, y } = await this.center(selector);
    await this.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    await this.send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1 });
    await this.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1 });
  }

  async press(key: string, code = key): Promise<void> {
    await this.send('Input.dispatchKeyEvent', { type: 'rawKeyDown', key, code, windowsVirtualKeyCode: key === 'Escape' ? 27 : 0 });
    await this.send('Input.dispatchKeyEvent', { type: 'keyUp', key, code, windowsVirtualKeyCode: key === 'Escape' ? 27 : 0 });
  }

  /** The page's clock, which `tetherBench` windows are on. */
  now(): Promise<number> {
    return this.evaluate<number>('tetherBench.now()');
  }
}

// MARK: Scenarios

export interface ScenarioResult {
  name: string;
  skipped?: string;
  notes?: string[];
  page?: Record<string, any>;
  host?: HostWindow | null;
  hostCpuSeconds?: number;
  /** The host's and Chrome's (all its processes') CPU over the window, in percent of one core. */
  cpuPercent?: { host: number | null; chrome: number | null };
  modelTiming?: Awaited<ReturnType<typeof modelTiming>>;
  input?: { moves: number; movesPerSecond: number; handledPerSecond: number } | null;
  /** The animate rate of the host this ran against. */
  animate?: number;
  /** What the content page in the simulator said about its own animation frames (simulator runs). */
  content?: ReturnType<typeof summariseContent>;
  /** The simulator this ran against (simulator runs). */
  simulator?: SimulatorInfo;
  /** The counts sampled after each round of the switching scenarios. */
  switching?: SwitchingSample[];
  /** The switching scenarios: what happened each time the page was behind a second one. */
  hidden?: HiddenRecord[];
  /** How the page fared against the standalone daemon (`--standalone` runs). */
  standalone?: { live: boolean; consoleErrors: string[] };
}

export interface HostWindow {
  seconds: number;
  /** The display's own gaps between pictures: the median of each second's median, and the longest of all, in ms. */
  gapMedianMs?: number | null;
  gapMaxMs?: number | null;
  /** Time from the display delivering a picture to its encoded frame: median of the medians, worst of all, in ms. */
  encodeMedianMs?: number | null;
  encodeWorstMs?: number | null;
  /** The encoder's target bitrate at the first and the last second of the window, and the lowest, in Mb/s. */
  targetMbpsFirst?: number | null;
  /** The target at the end of each second, in Mb/s. */
  targetMbps?: number[];
  /** How often the target turned from rising to falling or back: a target that settles turns little. */
  targetTurns?: number;
  targetMbpsLast?: number | null;
  targetMbpsMin?: number | null;
  source: number;
  encoded: number;
  sent: number;
  encoderDropped: number;
  congested: number;
  paced: number;
  replaced: number;
  mbps: number;
  keyframes: number;
}

/** How often a series turns from rising to falling or back; steps that keep it level do not count. */
export function turns(series: number[]): number {
  let count = 0;
  let direction = 0;
  for (let i = 1; i < series.length; i += 1) {
    const step = Math.sign(series[i] - series[i - 1]);
    if (step === 0) continue;
    if (direction !== 0 && step !== direction) count += 1;
    direction = step;
  }
  return count;
}

/** What the host's statistics lines say about the seconds that lie wholly inside a window. */
export function summariseHost(lines: HostSecond[], fromMs: number, toMs: number): HostWindow | null {
  // A line arrives at the end of the second it describes.
  const inside = lines.filter((line) => line.arrivedMs - 1000 >= fromMs - 150 && line.arrivedMs <= toMs + 150);
  if (inside.length === 0) return null;
  // A resize starts another stream; the newest one is the one the page is showing.
  const newest = Math.max(...inside.map((line) => line.stream));
  const used = inside.filter((line) => line.stream === newest);
  const mean = (pick: (line: HostSecond) => number) => used.reduce((sum, line) => sum + pick(line), 0) / used.length;
  const total = (pick: (line: HostSecond) => number) => used.reduce((sum, line) => sum + pick(line), 0);
  const gaps = used.flatMap((line) => (line.gapMs ? [line.gapMs] : []));
  const encodes = used.flatMap((line) => (line.encodeMs ? [line.encodeMs] : []));
  const targets = used.flatMap((line) => (line.targetMbps === undefined ? [] : [line.targetMbps]));
  return {
    seconds: used.length,
    gapMedianMs: gaps.length ? median(gaps.map((gap) => gap.median)) : null,
    gapMaxMs: gaps.length ? Math.max(...gaps.map((gap) => gap.max)) : null,
    encodeMedianMs: encodes.length ? median(encodes.map((e) => e.median)) : null,
    encodeWorstMs: encodes.length ? Math.max(...encodes.map((e) => e.worst)) : null,
    targetMbpsFirst: targets.length ? targets[0] : null,
    targetMbpsLast: targets.length ? targets[targets.length - 1] : null,
    targetMbpsMin: targets.length ? Math.min(...targets) : null,
    targetMbps: targets,
    targetTurns: turns(targets),
    source: mean((l) => l.source),
    encoded: mean((l) => l.encoded),
    sent: mean((l) => l.sent),
    encoderDropped: total((l) => l.encoderDropped),
    congested: total((l) => l.congested),
    paced: total((l) => l.paced),
    replaced: total((l) => l.replaced),
    mbps: mean((l) => l.mbps),
    keyframes: total((l) => l.keyframes),
  };
}

/** The host's user and system CPU time, from macOS process accounting. */
function cpuSeconds(host: Host): number {
  const time = execFileSync('ps', ['-p', String(host.child.pid), '-o', 'time='], { encoding: 'utf8' }).trim();
  return time.split(':').reduce((total, component) => total * 60 + Number(component), 0);
}

/**
 * The user and system CPU time of a process and every process under it (Chrome's renderer, GPU
 * and other helpers), in seconds; null when it cannot be read. A helper that exits in between
 * takes its time with it, so this is for comparing runs, not an exact account.
 */
function treeCpuSeconds(pid: number | undefined): number | null {
  if (pid === undefined) return null;
  try {
    const rows = execFileSync('ps', ['-A', '-o', 'pid=,ppid=,time='], { encoding: 'utf8' }).trim().split('\n')
      .map((line) => line.trim().split(/\s+/))
      .map(([id, parent, time]) => ({
        id: Number(id), parent: Number(parent),
        seconds: time.split(/[:-]/).reduce((total, component) => total * 60 + Number(component), 0),
      }));
    const tree = new Set([pid]);
    for (let grew = true; grew;) {
      grew = false;
      for (const row of rows) if (!tree.has(row.id) && tree.has(row.parent)) { tree.add(row.id); grew = true; }
    }
    return rows.filter((row) => tree.has(row.id)).reduce((sum, row) => sum + row.seconds, 0);
  } catch {
    return null;
  }
}

function timingFigures(samples: number[]) {
  return samples.length ? {
    samples: samples.length, median: quantile(samples, 0.5), p95: quantile(samples, 0.95), max: Math.max(...samples),
  } : null;
}

async function modelTiming(host: Host, page: Page, from: number, to: number) {
  const records = host.model.map((line) => line.split(' '));
  const hostFrames = records.filter(([, kind]) => kind === 'frame').map(([, , ...fields]) => fields.map(Number));
  const ticks = records.filter(([, kind]) => kind === 'tick').map(([, , ...fields]) => fields.map(Number));
  const waits = records.filter(([, kind]) => kind === 'wait').map(([, , stream, kind, end, duration, attempts]) => ({
    stream: Number(stream), kind, end: Number(end), duration: Number(duration), attempts: Number(attempts),
  }));
  const acks = records.filter(([, kind]) => kind === 'ack').map(([, , ...fields]) => fields.map(Number));
  const videoIssues = records.filter(([, kind]) => kind === 'video').map(([, , stream, time, cause]) => ({
    stream: Number(stream), time: Number(time), cause,
  }));
  const clockSamples = [
    ...hostFrames.flatMap((f) => [f[2], f[10]]), ...ticks.map(([, time]) => time),
    ...waits.map((w) => w.end), ...videoIssues.map((v) => v.time),
  ];
  // Apply one clock estimate to the host samples.
  const { models, times } = await page.evaluate<{
    models: { streamId: number; sequence: number; settled: boolean; arrivedMs: number; refreshMs?: number }[];
    times: (number | null)[];
  }>(`({
    models: tetherBench.snapshot().modelFrames.filter((f) => !f.settled && f.arrivedMs >= ${from} && f.arrivedMs < ${to}),
    times: ${JSON.stringify(clockSamples)}.map((us) => tetherBench.hostTimeMs(us) ?? null),
  })`);
  const hostToPage = new Map(clockSamples.map((stamp, index) => [stamp, times[index]]));
  const inside = (time: number) => {
    const t = hostToPage.get(time);
    return t !== null && t !== undefined && t >= from && t < to;
  };
  const received = new Map(models.map((m) => [`${m.streamId}:${m.sequence}`, m]));
  const frames = hostFrames.filter(([stream, sequence]) => received.has(`${stream}:${sequence}`));
  const movingStreams = new Set(models.map((m) => m.streamId));
  const stages = {
    prepare: [] as number[], rendererSetup: [] as number[], gpu: [] as number[],
    toScan: [] as number[], alphaScan: [] as number[], pngEncode: [] as number[],
    toSend: [] as number[], send: [] as number[], poseToSend: [] as number[],
    sentToArrival: [] as number[], poseToRefresh: [] as number[],
  };
  let peakInFlight = 0;
  for (const [stream, sequence, pose, renderStart, gpuStart, gpuEnd, scanStart, scanEnd, encodeEnd, sendStart, sent, inFlight] of frames) {
    stages.prepare.push((renderStart - pose) / 1000);
    stages.rendererSetup.push((gpuStart - renderStart) / 1000);
    stages.gpu.push((gpuEnd - gpuStart) / 1000);
    stages.toScan.push((scanStart - gpuEnd) / 1000);
    stages.alphaScan.push((scanEnd - scanStart) / 1000);
    stages.pngEncode.push((encodeEnd - scanEnd) / 1000);
    stages.toSend.push((sendStart - encodeEnd) / 1000);
    stages.send.push((sent - sendStart) / 1000);
    stages.poseToSend.push((sent - pose) / 1000);
    peakInFlight = Math.max(peakInFlight, inFlight);
    const model = received.get(`${stream}:${sequence}`)!;
    const pageSent = hostToPage.get(sent);
    if (pageSent != null) stages.sentToArrival.push(model.arrivedMs - pageSent);
    const pagePose = hostToPage.get(pose);
    if (pagePose != null && model.refreshMs !== undefined) stages.poseToRefresh.push(model.refreshMs - pagePose);
  }
  const wait = (kind: string) => {
    const episodes = waits.filter((w) => w.kind === kind && inside(w.end) && movingStreams.has(w.stream));
    return {
      episodes: episodes.length,
      attempts: episodes.reduce((sum, w) => sum + w.attempts, 0),
      totalMs: episodes.reduce((sum, w) => sum + w.duration / 1000, 0),
      durationMs: timingFigures(episodes.map((w) => w.duration / 1000)),
    };
  };
  return {
    frames: frames.length,
    peakInFlight,
    videoIssues: videoIssues.filter((v) => inside(v.time)).map((v) => ({
      stream: v.stream, afterStartMs: hostToPage.get(v.time)! - from, cause: v.cause,
    })),
    stagesMs: Object.fromEntries(Object.entries(stages).map(([name, samples]) => [name, timingFigures(samples)])),
    tickMs: timingFigures(ticks.filter(([stream, t]) => movingStreams.has(stream) && inside(t)).map(([, , dt]) => dt / 1000)),
    renderWait: wait('render'),
    ackWait: wait('ack'),
    ackRoundTripMs: timingFigures(acks
      .filter(([stream, sequence]) => received.has(`${stream}:${sequence}`)).map(([, , us]) => us / 1000)),
  };
}

interface Context {
  page: Page;
  host: Host;
  options: Options;
  animate: number;
  /** The Chrome the page runs in, for scenarios that open a second page. */
  chrome?: Chrome;
  /** Present in simulator runs: the content server and the simulator it feeds. */
  content?: ContentServer;
  simulator?: SimulatorInfo;
}

async function selectDevice(page: Page, deviceId: string): Promise<void> {
  await page.waitFor(`document.querySelector('button.device[data-device-id="${deviceId}"]')`, `device ${deviceId} in the sidebar`);
  await page.click(`button.device[data-device-id="${deviceId}"]`);
  await page.waitFor(
    `document.querySelector('button.device[data-device-id="${deviceId}"]')?.getAttribute('aria-current') === 'true'`,
    `${deviceId} to be selected`,
  );
}

/** Waits for the page to show live video and for frames to be flowing into the recorder. */
async function waitForLive(page: Page): Promise<void> {
  await page.waitFor(`document.querySelector('#stage')?.dataset.live === 'true'`, 'the stream to go live', 45_000);
  await page.waitFor(`tetherBench.snapshot().frames.filter((f) => f.drawnMs !== undefined).length > 30`, 'frames to be drawn', 20_000);
}

/** Puts the page back to a plain state between scenarios. */
async function settle(page: Page): Promise<void> {
  await page.evaluate(`(() => {
    const tools = document.querySelector('#button-tools');
    if (tools && tools.getAttribute('aria-expanded') === 'true') tools.click();
    return true;
  })()`);
  await page.press('Escape');
  const fit = await page.evaluate<boolean>(`Boolean(document.querySelector('[aria-label="Zoom to Fit"]:not([disabled])'))`);
  if (fit) await page.click('[aria-label="Zoom to Fit"]');
  await sleep(1500);
}

type Body = () => Promise<Partial<ScenarioResult> | void>;

async function measure(context: Context, name: string, body: Body, contentMode = ''): Promise<ScenarioResult> {
  const { page, host } = context;
  console.log(`==> ${name}`);
  const isDuoFold = name === 'duo-fold' || name === 'sim-duo-fold' || /^(sim-)?switching-/.test(name);
  const cpuFrom = isDuoFold ? cpuSeconds(host) : undefined;
  const hostCpuFrom = treeCpuSeconds(host.child.pid);
  const chromeCpuFrom = treeCpuSeconds(context.chrome?.child.pid);
  const hostFrom = Date.now();
  const from = await page.now();
  const extra = (await body()) ?? {};
  const to = await page.now();
  const hostTo = Date.now();
  const hostCpuSeconds = cpuFrom === undefined ? undefined : cpuSeconds(host) - cpuFrom;
  const percent = (from: number | null, to: number | null) =>
    from === null || to === null ? null : ((to - from) / Math.max((hostTo - hostFrom) / 1000, 1e-3)) * 100;
  const cpuPercent = {
    host: percent(hostCpuFrom, treeCpuSeconds(host.child.pid)),
    chrome: percent(chromeCpuFrom, treeCpuSeconds(context.chrome?.child.pid)),
  };
  // The host prints a second's statistics once a second: let the last one arrive.
  await sleep(1300);
  const report = await page.evaluate<Record<string, any>>(`tetherBench.report(${from}, ${to})`);
  if (context.options.trace) {
    // The five seconds before the window too, so that the first refreshes of the window have their history.
    const timeline = await page.evaluate<Record<string, unknown>>(`(() => {
      const snapshot = tetherBench.snapshot();
      const keep = (t) => t !== undefined && t >= ${from - 5000} && t <= ${to};
      return {
        ...snapshot,
        frames: snapshot.frames.filter((f) => keep(f.arrivedMs)),
        refreshes: snapshot.refreshes.filter((r) => keep(r.t)),
        modelFrames: snapshot.modelFrames.filter((f) => keep(f.arrivedMs)),
        longTasks: snapshot.longTasks.filter((t) => keep(t.start)),
      };
    })()`);
    mkdirSync(context.options.trace, { recursive: true });
    writeFileSync(
      join(context.options.trace, `${context.options.label || 'run'}-${name}.json`),
      JSON.stringify({
        name, fromMs: from, toMs: to, hostFromMs: hostFrom, timeline,
        hostSeconds: host.seconds.filter((line) => line.arrivedMs >= hostFrom - 1000 && line.arrivedMs <= hostTo + 1500),
        hostFolds: host.folds,
      }),
    );
  }
  return {
    name,
    animate: context.animate,
    page: report,
    host: summariseHost(host.seconds, hostFrom, hostTo),
    hostCpuSeconds,
    cpuPercent,
    modelTiming: isDuoFold ? await modelTiming(host, page, from, to) : undefined,
    content: context.content && context.simulator ? summariseContent(context.content.ticks, contentMode, hostFrom, hostTo) : undefined,
    simulator: context.simulator,
    ...extra,
  };
}

async function idle(context: Context, name = 'idle', contentMode = ''): Promise<ScenarioResult> {
  return await measure(context, name, async () => { await sleep(context.options.seconds * 1000); }, contentMode);
}

async function drag(context: Context, name = 'drag', warmupSeconds = 0, contentMode = ''): Promise<ScenarioResult> {
  const { page } = context;
  // The warm-up leaves the counting of moves to the measured sweep: a second counter on the page
  // would count every move twice.
  const rate = context.options.dragRate;
  if (warmupSeconds > 0) await dragSweep(page, warmupSeconds, rate, false);
  return await measure(context, name, async () => ({ input: await dragSweep(page, context.options.seconds, rate) }), contentMode);
}

/**
 * Drags the pointer up and down the screen for `seconds`, `rate` moves a second; returns how many
 * moves were sent and handled.
 */
async function dragSweep(page: Page, seconds: number, rate: number, countMoves = true) {
  const box = await page.evaluate<{ x: number; y: number; width: number; height: number } | null>(`(() => {
    // The 2D picture, or the stage when the Duo's 3D shell is shown instead.
    const screen = document.querySelector('#screen');
    const element = screen && !screen.hidden ? screen : document.querySelector('#stage');
    if (!element || element.hidden) return null;
    const rect = element.getBoundingClientRect();
    if (${countMoves}) {
      globalThis.__benchMoves = 0;
      document.querySelector('#stage').addEventListener('pointermove', () => { globalThis.__benchMoves += 1; });
    }
    return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
  })()`);
  if (!box) throw new Error('the screen is not shown');
  const centerX = box.x + box.width / 2;
  const centerY = box.y + box.height / 2;
  const amplitude = box.height * 0.3;
  const interval = 1000 / rate;
  await page.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: centerX, y: centerY });
  await page.send('Input.dispatchMouseEvent', { type: 'mousePressed', x: centerX, y: centerY, button: 'left', buttons: 1, clickCount: 1 });
  const started = performance.now();
  let moves = 0;
  const inFlight = new Set<Promise<unknown>>();
  // Sweeps up and down once every two seconds, each move sent at its scheduled time without
  // waiting for Chrome to answer (it answers once the page has handled the event, a frame later).
  while (performance.now() - started < seconds * 1000) {
    const elapsed = performance.now() - started;
    const y = centerY + amplitude * Math.sin((2 * Math.PI * elapsed) / 2000);
    const sent = page.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: centerX, y, button: 'left', buttons: 1 });
    inFlight.add(sent);
    void sent.finally(() => inFlight.delete(sent));
    moves += 1;
    while (inFlight.size > 8) await Promise.race(inFlight);
    const wait = started + moves * interval - performance.now();
    if (wait > 0) await sleep(wait);
  }
  const elapsedSeconds = (performance.now() - started) / 1000;
  await Promise.all(inFlight);
  const handled = await page.evaluate<number>('globalThis.__benchMoves');
  await page.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: centerX, y: centerY, button: 'left', buttons: 0, clickCount: 1 });
  return { moves, movesPerSecond: moves / elapsedSeconds, handledPerSecond: handled / elapsedSeconds };
}

async function uiChurn(context: Context): Promise<ScenarioResult> {
  const { page, options } = context;
  return await measure(context, 'ui-churn', async () => {
    const steps: Array<() => Promise<void>> = [
      async () => { await page.click('#button-tools'); },
      async () => { await page.click('[aria-label="Zoom In"]'); },
      async () => { await page.click('[aria-label="Zoom Out"]'); },
      async () => { await page.click('#button-more-actions'); },
      async () => { await page.press('Escape'); },
      async () => { await page.click('#button-tools'); },
      async () => { await page.click('[aria-label="Zoom to Fit"]'); },
    ];
    const started = performance.now();
    let step = 0;
    while (performance.now() - started < options.seconds * 1000) {
      try {
        await steps[step % steps.length]();
      } catch {
        // A control that is disabled or gone for a moment: the next one will do.
      }
      step += 1;
      const wait = started + step * 500 - performance.now();
      if (wait > 0) await sleep(wait);
    }
    await page.press('Escape');
    return { notes: [`${step} actions, one every half second`] };
  });
}

async function duoFold(context: Context, name = 'duo-fold', deviceId = 'FAKE-DUO', contentMode = ''): Promise<ScenarioResult> {
  const { page, options } = context;
  // A simulator run has selected its one device already.
  if (!context.simulator) await selectDevice(page, deviceId);
  await waitForLive(page);
  // Xcode's foldable model draws the 3D shell. When the host has none, it says so and the page
  // keeps the 2D body: no model frames then.
  try {
    await page.waitFor(`document.querySelector('#stage')?.dataset.model3d === 'true'`, 'the 3D model', 20_000);
  } catch {
    return {
      name,
      skipped: 'the host answered that the 3D model is unavailable (no foldableModelFrame arrived in 20 s); Xcode\'s foldable model (V68.usdz) is needed',
    };
  }
  await sleep(1500);
  return await measure(context, name, async () => {
    const started = performance.now();
    const switches = Math.ceil(options.seconds / 2);
    let target = 'open';
    for (let i = 0; i < switches; i += 1) {
      try {
        await page.click(`[data-posture="${target}"]`);
      } catch {
        // The control may be disabled while the fold runs.
      }
      target = target === 'open' ? 'closed' : 'open';
      const wait = started + Math.min((i + 1) * 2000, options.seconds * 1000) - performance.now();
      if (wait > 0) await sleep(wait);
    }
    return { notes: [`${switches} switches, one every two seconds`] };
  }, contentMode);
}

// MARK: Switching

/**
 * Counts what the page keeps alive: video decoders, WebGL contexts and WebSockets made and still
 * open, timers and animation frames pending. Installed before the page's own script runs; it wraps
 * the constructors and timer functions, which costs the page nothing measurable.
 */
export const PAGE_PROBE = `(() => {
  if (globalThis.__tetherProbe) return;
  const probe = {
    decoders: [], glContexts: [], sockets: [], intervals: new Set(), timeouts: new Set(), frames: new Set(),
    decodersMade: 0, contextsMade: 0, contextsLost: 0, socketsMade: 0,
  };
  Object.defineProperty(globalThis, '__tetherProbe', { value: probe });
  if (typeof globalThis.VideoDecoder === 'function') {
    const Base = globalThis.VideoDecoder;
    globalThis.VideoDecoder = class VideoDecoder extends Base {
      constructor(init) { super(init); probe.decodersMade += 1; probe.decoders.push(new WeakRef(this)); }
    };
  }
  if (typeof HTMLCanvasElement === 'function') {
    const getContext = HTMLCanvasElement.prototype.getContext;
    const seen = new WeakSet();
    HTMLCanvasElement.prototype.getContext = function (type, ...rest) {
      const context = getContext.call(this, type, ...rest);
      if (context && /^webgl/.test(String(type)) && !seen.has(context)) {
        seen.add(context);
        probe.contextsMade += 1;
        probe.glContexts.push(new WeakRef(context));
        this.addEventListener('webglcontextlost', () => { probe.contextsLost += 1; });
      }
      return context;
    };
  }
  if (typeof globalThis.WebSocket === 'function') {
    const Base = globalThis.WebSocket;
    globalThis.WebSocket = class WebSocket extends Base {
      constructor(...args) { super(...args); probe.socketsMade += 1; probe.sockets.push(new WeakRef(this)); }
    };
  }
  const setInterval = globalThis.setInterval, clearInterval = globalThis.clearInterval;
  const setTimeout = globalThis.setTimeout, clearTimeout = globalThis.clearTimeout;
  globalThis.setInterval = function (handler, ...rest) {
    const id = setInterval.call(this, handler, ...rest);
    probe.intervals.add(id);
    return id;
  };
  globalThis.setTimeout = function (handler, ...rest) {
    let id;
    const run = typeof handler === 'function' ? function (...args) { probe.timeouts.delete(id); return handler.apply(this, args); } : handler;
    id = setTimeout.call(this, run, ...rest);
    probe.timeouts.add(id);
    return id;
  };
  globalThis.clearInterval = globalThis.clearTimeout = function (id) {
    probe.intervals.delete(id);
    probe.timeouts.delete(id);
    return clearTimeout.call(this, id);
  };
  if (typeof globalThis.requestAnimationFrame === 'function') {
    const request = globalThis.requestAnimationFrame, cancel = globalThis.cancelAnimationFrame;
    globalThis.requestAnimationFrame = function (callback) {
      let id;
      id = request.call(this, (time) => { probe.frames.delete(id); callback(time); });
      probe.frames.add(id);
      return id;
    };
    globalThis.cancelAnimationFrame = function (id) { probe.frames.delete(id); return cancel.call(this, id); };
  }
})();`;

/** Reads the probe after a garbage collection, so that what is counted is what is still reachable. */
const PROBE_READING = `(() => {
  const probe = globalThis.__tetherProbe;
  if (!probe) return null;
  const alive = (list) => list.map((ref) => ref.deref()).filter(Boolean);
  const decoders = alive(probe.decoders);
  const contexts = alive(probe.glContexts);
  const sockets = alive(probe.sockets);
  return {
    decodersMade: probe.decodersMade,
    decodersOpen: decoders.filter((d) => d.state !== 'closed').length,
    decodeQueue: decoders.reduce((sum, d) => sum + (d.state === 'configured' ? d.decodeQueueSize : 0), 0),
    contextsMade: probe.contextsMade,
    contextsLive: contexts.filter((c) => !c.isContextLost()).length,
    contextsLost: probe.contextsLost,
    socketsMade: probe.socketsMade,
    socketsOpen: sockets.filter((s) => s.readyState === 0 || s.readyState === 1).length,
    intervals: probe.intervals.size,
    timeouts: probe.timeouts.size,
    animationFrames: probe.frames.size,
    pill: document.querySelector('#mirror-state')?.textContent?.trim() ?? '',
    visibility: document.visibilityState,
  };
})()`;

/** One `live sessions 1 pipelines 2 …` line of the host, as numbers by name. */
export function parseLiveCounts(line: string): Record<string, number> {
  const words = line.trim().split(/\s+/).slice(1);
  const counts: Record<string, number> = {};
  for (let index = 0; index + 1 < words.length; index += 2) {
    const value = Number(words[index + 1]);
    if (Number.isFinite(value)) counts[words[index]] = value;
  }
  return counts;
}

export interface SwitchingSample {
  round: number;
  /** When, in ms since the scenario started. */
  atMs: number;
  page: Record<string, unknown> | null;
  heapMB: number;
  domNodes: number;
  listeners: number;
  /** The host's latest live counts. */
  host: Record<string, number>;
  /** Streams that printed statistics in the last 1.5 s: those still encoding. */
  hostStreams: number[];
  /** The encoded picture's size (`width×height`) of each of those streams. */
  hostSizes: string[];
  /** The host's CPU while at rest before the sample, in percent of one core. */
  hostCpuPercent: number | null;
  /** The host's resident memory, in MB. */
  hostMemoryMB: number;
}

/**
 * Counts on both sides, after `settleMs` at rest: the host's once-a-second line catches up, and its
 * CPU over that rest is what it spends on a still device.
 */
async function sampleSwitching(context: Context, round: number, started: number, settleMs = 2500): Promise<SwitchingSample> {
  const { page, host } = context;
  const cpuFrom = cpuSeconds(host);
  const restFrom = Date.now();
  await sleep(settleMs);
  const cpuTo = cpuSeconds(host);
  const now = Date.now();
  await page.send('HeapProfiler.collectGarbage');
  const heap = (await page.send('Runtime.getHeapUsage')) as { usedSize: number };
  const dom = (await page.send('Memory.getDOMCounters')) as { nodes: number; jsEventListeners: number };
  const reading = await page.evaluate<Record<string, unknown> | null>(PROBE_READING);
  return {
    round,
    atMs: now - started,
    page: reading,
    heapMB: heap.usedSize / 1e6,
    domNodes: dom.nodes,
    listeners: dom.jsEventListeners,
    host: host.live.at(-1)?.counts ?? {},
    hostStreams: [...new Set(host.seconds.filter((line) => line.arrivedMs >= now - 1500).map((line) => line.stream))],
    hostSizes: [...new Set(host.seconds.filter((line) => line.arrivedMs >= now - 1500).map((line) => line.size ?? '?'))],
    hostCpuPercent: ((cpuTo - cpuFrom) / ((now - restFrom) / 1000)) * 100,
    hostMemoryMB: Number(execFileSync('ps', ['-p', String(host.child.pid), '-o', 'rss='], { encoding: 'utf8' }).trim()) / 1024,
  };
}

/** Waits until the page shows `deviceId` live (and, for the Duo, its 3D shell). */
async function waitForDevice(page: Page, deviceId: string, model3D: boolean): Promise<void> {
  await selectDevice(page, deviceId);
  await sleep(300);
  await page.waitFor(`document.querySelector('#stage')?.dataset.live === 'true'`, `${deviceId} to go live`, 45_000);
  if (model3D) await page.waitFor(`document.querySelector('#stage')?.dataset.model3d === 'true'`, 'the 3D model', 20_000);
}

/** Opens the Tools panel, shows each of its tabs for a moment, and closes it again. */
async function cycleToolsTabs(page: Page): Promise<number> {
  const open = await page.evaluate<boolean>(`document.querySelector('#button-tools')?.getAttribute('aria-expanded') === 'true'`);
  if (!open) await page.click('#button-tools');
  await sleep(300);
  const tabs = await page.evaluate<string[]>(`[...document.querySelectorAll('#tools [role="tab"][data-tab]')].map((tab) => tab.dataset.tab)`);
  for (const tab of tabs) {
    try {
      await page.click(`#tools [role="tab"][data-tab="${tab}"]`);
    } catch {
      // A tab that is hidden at this width: the next one will do.
    }
    await sleep(400);
  }
  await page.click('#button-tools');
  return tabs.length;
}

/** What the host and the pages did while the first page was behind a second one. */
export interface HiddenRecord {
  /** The first page's `document.visibilityState` while the second was in front. */
  visibility: string;
  /** The host's live counts after the second page had streamed for a while. */
  host: Record<string, number>;
  /** Streams that printed statistics in the last 1.5 s of the hold: those still encoding. */
  hostStreams: number;
  /** The second page's stream status at the end of the hold. */
  pill: string;
  /** The first page's stream status 1.5 s after it is in front again, and 3 s after that. */
  pillBack: string;
  pillLater: string;
  /** The stream status every half second for six seconds after the page is in front again. */
  recovery: string[];
  /** The host's target bitrates, a second apart, in those six seconds (every stream). */
  targetMbpsAfter: number[];
}

/**
 * Hides the page behind a second page on the same host (as switching browser tabs does), lets that
 * page stream `deviceId` too and fold it, then closes it and shows the first page again.
 */
async function hideBehindSecondPage(context: Context, deviceId: string, model3D: boolean): Promise<HiddenRecord> {
  const { page, host, chrome, options } = context;
  if (!chrome) throw new Error('no Chrome to open a second page in');
  const second = await Page.open(chrome.cdp, options.viewport);
  const record: HiddenRecord = {
    visibility: 'unknown', host: {}, hostStreams: 0, pill: '', pillBack: '', pillLater: '', recovery: [], targetMbpsAfter: [],
  };
  try {
    await second.send('Page.navigate', { url: `http://localhost:${host.port}/` });
    // Focus emulation keeps a page visible behind another; a background tab has none.
    await page.send('Emulation.setFocusEmulationEnabled', { enabled: false });
    await chrome.cdp.send('Target.activateTarget', { targetId: second.targetId });
    await second.waitFor(`document.querySelector('button.device[data-device-id="${deviceId}"]')`, 'the second page to list the device', 30_000);
    await waitForDevice(second, deviceId, model3D);
    record.visibility = await page.evaluate<string>('document.visibilityState');
    // A browser freezes a background tab after a while (Safari soon, Chrome after minutes): its
    // scripts stop, and what the host sends waits in the socket until the tab is back.
    await page.send('Page.setWebLifecycleState', { state: 'frozen' });
    const holdFrom = Date.now();
    if (model3D) await foldOnce(second);
    await sleep(Math.max(1500, options.hiddenSeconds * 1000 - (Date.now() - holdFrom)));
    const now = Date.now();
    record.host = host.live.at(-1)?.counts ?? {};
    record.hostStreams = new Set(host.seconds.filter((line) => line.arrivedMs >= now - 1500).map((line) => line.stream)).size;
    record.pill = await second.evaluate<string>(`document.querySelector('#mirror-state')?.textContent ?? ''`);
  } finally {
    await page.send('Page.setWebLifecycleState', { state: 'active' });
    await second.close();
    await chrome.cdp.send('Target.activateTarget', { targetId: page.targetId });
    await page.send('Emulation.setFocusEmulationEnabled', { enabled: true });
  }
  // The stream status each half second for six seconds: how long the page takes to catch up.
  const back = Date.now();
  for (let i = 0; i < 12; i += 1) {
    await sleep(back + (i + 1) * 500 - Date.now());
    record.recovery.push(await page.evaluate<string>(`document.querySelector('#mirror-state')?.textContent ?? ''`));
  }
  record.pillBack = record.recovery[2];
  record.pillLater = record.recovery.at(-1)!;
  record.targetMbpsAfter = host.seconds.filter((line) => line.arrivedMs >= back && line.targetMbps !== undefined).map((line) => line.targetMbps!);
  return record;
}

/** Folds the Duo open and closed again, waiting for each. */
async function foldOnce(page: Page): Promise<void> {
  for (const target of ['open', 'closed']) {
    try {
      await page.click(`[data-posture="${target}"]`);
    } catch {
      // Disabled while a fold runs.
    }
    await sleep(2500);
  }
}

/**
 * Measures the Duo's folds in a fresh session, then switches back and forth `--switches` times
 * (to the other device and back, through the Tools panel's tabs, hiding the page behind a second
 * page that streams the Duo too, folding in between), then measures the folds again. Counts on
 * both sides are sampled after each round; once the switching is over they must be back where
 * they were in the fresh session, and the folds must be as smooth.
 */
async function switching(context: Context, name: string, duoId: string, otherId: string, otherIsDuo = false): Promise<ScenarioResult[]> {
  const { page, options } = context;
  const started = Date.now();
  await waitForDevice(page, duoId, true);
  await sleep(1500);
  const foldWindow = (label: string) => measure(context, label, async () => {
    const begun = performance.now();
    const switches = Math.ceil(options.seconds / 2);
    let target = 'open';
    for (let i = 0; i < switches; i += 1) {
      try { await page.click(`[data-posture="${target}"]`); } catch { /* disabled while folding */ }
      target = target === 'open' ? 'closed' : 'open';
      const wait = begun + Math.min((i + 1) * 2000, options.seconds * 1000) - performance.now();
      if (wait > 0) await sleep(wait);
    }
    return { notes: [`${switches} folds, one every two seconds`] };
  });
  // Folded, as each round leaves it.
  try { await page.click('[data-posture="closed"]'); } catch { /* already */ }
  await sleep(2500);
  const samples: SwitchingSample[] = [await sampleSwitching(context, 0, started)];
  const fresh = await foldWindow(`${name}-fresh`);
  try { await page.click('[data-posture="closed"]'); } catch { /* already */ }
  samples.push(await sampleSwitching(context, 0, started));
  const hidden: HiddenRecord[] = [];
  let tabs = 0;
  for (let round = 1; round <= options.switches; round += 1) {
    console.log(`    round ${round} of ${options.switches}`);
    await waitForDevice(page, otherId, otherIsDuo);
    await sleep(1000);
    tabs = await cycleToolsTabs(page);
    await waitForDevice(page, duoId, true);
    await foldOnce(page);
    if (round % 3 === 0) hidden.push(await hideBehindSecondPage(context, duoId, true));
    // A tab of the Tools panel on the Duo, then back to the other device and again to the Duo.
    await cycleToolsTabs(page);
    samples.push(await sampleSwitching(context, round, started));
  }
  await waitForDevice(page, duoId, true);
  try { await page.click('[data-posture="closed"]'); } catch { /* already */ }
  samples.push(await sampleSwitching(context, options.switches + 1, started));
  const after = await foldWindow(`${name}-after`);
  try { await page.click('[data-posture="closed"]'); } catch { /* already */ }
  samples.push(await sampleSwitching(context, options.switches + 1, started));
  const notes = [
    `${options.switches} rounds: to ${otherId} and back, ${tabs} Tools tabs twice, a fold open and closed; every third round a second page streamed and folded the Duo while this one was ${[...new Set(hidden.map((h) => h.visibility))].join('/') || 'not hidden'}`,
    ...describeSwitching(samples),
    ...hidden.map((h, i) => `behind a second page (${i + 1}): ${h.hostStreams} streams encoding, host ${Object.entries(h.host).map(([k, v]) => `${k} ${v}`).join(' ')}; second page "${h.pill}"; this page back in front: ${h.recovery.join(' | ')}; target bitrates ${h.targetMbpsAfter.join(', ')} Mb/s`),
  ];
  return [
    { ...fresh, name: `${name}-fresh` },
    { ...after, name: `${name}-after`, notes: [...(after.notes ?? []), ...notes], switching: samples, hidden },
  ];
}

/** Lines comparing the counts at the start (a fresh session on the Duo) with the end. */
export function describeSwitching(samples: SwitchingSample[]): string[] {
  if (samples.length < 2) return [];
  const first = samples[1] ?? samples[0];
  const last = samples.at(-1)!;
  const page = (sample: SwitchingSample, key: string) => Number((sample.page as Record<string, unknown> | null)?.[key] ?? NaN);
  const keys = ['decodersOpen', 'contextsLive', 'socketsOpen', 'intervals', 'timeouts', 'animationFrames'];
  const hostKeys = [...new Set([...Object.keys(first.host), ...Object.keys(last.host)])];
  return [
    `page, fresh → after: ${keys.map((key) => `${key} ${page(first, key)} → ${page(last, key)}`).join(', ')}; `
      + `heap ${first.heapMB.toFixed(1)} → ${last.heapMB.toFixed(1)} MB; DOM nodes ${first.domNodes} → ${last.domNodes}; `
      + `listeners ${first.listeners} → ${last.listeners}; decoders made ${page(last, 'decodersMade')}, `
      + `WebGL contexts made ${page(last, 'contextsMade')} (lost ${page(last, 'contextsLost')})`,
    `host, fresh → after: ${hostKeys.map((key) => `${key} ${first.host[key] ?? '–'} → ${last.host[key] ?? '–'}`).join(', ')}; `
      + `streams encoding ${first.hostStreams.length} → ${last.hostStreams.length} (${first.hostSizes.join(', ')} → ${last.hostSizes.join(', ')}); `
      + `CPU at rest ${first.hostCpuPercent?.toFixed(0) ?? '–'} → ${last.hostCpuPercent?.toFixed(0) ?? '–'} %; `
      + `memory ${first.hostMemoryMB.toFixed(0)} → ${last.hostMemoryMB.toFixed(0)} MB`,
    `stream status: ${String(first.page?.pill ?? '')} → ${String(last.page?.pill ?? '')}`,
  ];
}

// MARK: Simulator scenarios

/**
 * The scenarios against a real simulator. Each opens the content it needs in the simulator's
 * browser, gives the stream and the presenter a warm-up, and measures `--seconds`.
 */
async function simulatorScenario(context: Context, name: (typeof SIMULATOR_SCENARIOS)[number]): Promise<ScenarioResult> {
  const { content, simulator, options, page } = context;
  if (!content || !simulator) throw new Error('not a simulator run');
  if (name === 'sim-duo-fold' && !simulator.isDuo) {
    return { name, skipped: `${simulator.name} is not an iPhone Duo` };
  }
  const mode = { 'sim-animation': 'animation', 'sim-scroll': 'scroll', 'sim-pause': 'pause', 'sim-detail': 'detail', 'sim-detail-text': 'text', 'sim-duo-fold': 'animation' }[name];
  await openContent(content, simulator.udid, mode);
  await settle(page);
  await waitForLive(page);
  // A still picture sends nothing, so the sweep that scrolls is also its warm-up.
  if (name !== 'sim-scroll') await sleep(options.warmup * 1000);
  switch (name) {
    case 'sim-scroll': return await drag(context, name, options.warmup, mode);
    case 'sim-duo-fold': return await duoFold(context, name, simulator.udid, mode);
    default: return await idle(context, name, mode);
  }
}

async function screenshotDuo(binary: string, chrome: Chrome, options: Options, directory: string): Promise<void> {
  // A still demo video makes settled screenshots comparable pixel by pixel across runs.
  const host = await startHost(binary, 0, 'duo-screenshots');
  const page = await Page.open(chrome.cdp, options.viewport);
  try {
    await page.send('Page.navigate', { url: `http://localhost:${host.port}/?bench#pair=${encodeURIComponent(host.code)}` });
    await selectDevice(page, 'FAKE-DUO');
    await page.waitFor(`document.querySelector('#stage')?.dataset.model3d === 'true'`, 'the 3D model');
    mkdirSync(directory, { recursive: true });
    const settled = async (display: string) => {
      await page.waitFor(`tetherBench.snapshot().modelFrames.some((f) => f.display === '${display}' && f.settled && f.paintedMs !== undefined)`, `the settled ${display} shell`);
      await sleep(1000);
    };
    // Compare the mirror independently of the rest of the page.
    const clip = await page.evaluate<{x: number; y: number; width: number; height: number}>(`(() => {
      const { x, y, width, height } = document.querySelector('#stage').getBoundingClientRect();
      return { x, y, width, height };
    })()`);
    async function capture(name: string) {
      const shot = await page.send('Page.captureScreenshot', { format: 'png', clip: { ...clip, scale: 1 } }) as { data: string };
      writeFileSync(join(directory, `${name}.png`), Buffer.from(shot.data, 'base64'));
    }
    await settled('cover');
    await capture('folded');
    await page.click('[data-posture="open"]');
    await page.waitFor(`tetherBench.snapshot().modelFrames.some((f) => f.hingeAngle > 35 && f.hingeAngle < 140 && f.paintedMs !== undefined)`, 'a painted shell during folding');
    await capture('mid-fold');
    await settled('inner');
    await capture('unfolded');
  } finally {
    await page.close();
    await stopProcess(host.child);
  }
}

async function stall(context: Context): Promise<ScenarioResult> {
  const { page, options } = context;
  return await measure(context, 'stall', async () => {
    // A timer inside the page that occupies its main thread for 100 ms once a second, as a task
    // of its own (a script run by the DevTools Protocol is not seen as a long task).
    await page.evaluate(`(() => {
      globalThis.__benchStalls = 0;
      globalThis.__benchStall = setInterval(() => {
        const end = performance.now() + 100;
        while (performance.now() < end) { /* busy */ }
        globalThis.__benchStalls += 1;
      }, 1000);
      return true;
    })()`);
    await sleep(options.seconds * 1000);
    const blocks = await page.evaluate<number>('(() => { clearInterval(globalThis.__benchStall); return globalThis.__benchStalls; })()');
    return { notes: [`${blocks} blocks of 100 ms, one a second`] };
  });
}

// MARK: Report

interface Check {
  name: string;
  ok: boolean;
  detail: string;
}

function get(object: any, path: string): number | null {
  let value = object;
  for (const key of path.split('.')) value = value?.[key];
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

/**
 * The fewest frames a second the page must receive and present while it drags on the daemon's demo
 * device. The picture is still until a touch redraws it, so frames arrive only while touches get
 * through. A third of the stream's 60 a second leaves room for a busy Mac, and is far more than
 * the odd frame a click or a resize would bring.
 */
export const STANDALONE_FRAME_FLOOR = 20;

/** The instrument's own checks: if one fails, the numbers are not to be trusted. */
export function instrumentChecks(results: ScenarioResult[]): Check[] {
  const checks: Check[] = [];
  const byName = (name: string) => results.find((result) => result.name === name && result.page);
  const quiet = byName('idle');
  const stalled = byName('stall');
  const slow = byName('idle-30fps');
  if (quiet) {
    const frames = get(quiet.page, 'rates.animationFrames') ?? 0;
    checks.push({
      name: 'animation frames run',
      ok: frames >= 20,
      detail: `${frames.toFixed(1)} animation frames a second in idle`,
    });
  }
  if (stalled && quiet) {
    const tasks = get(stalled.page, 'mainThread.longTasks') ?? 0;
    const longest = get(stalled.page, 'mainThread.longTaskMaxMs') ?? 0;
    const blocks = Math.floor((get(stalled.page, 'window.seconds') ?? 0));
    checks.push({
      name: 'stall shows as long tasks',
      ok: tasks >= Math.max(3, blocks - 2) && longest >= 90,
      detail: `${tasks} long tasks (longest ${longest.toFixed(0)} ms) for about ${blocks} blocks of 100 ms`,
    });
    const stalledRepeats = get(stalled.page, 'repeated.count') ?? 0;
    const quietRepeats = get(quiet.page, 'repeated.count') ?? 0;
    checks.push({
      name: 'stall raises repeated refreshes',
      // A 100 ms block misses about five refreshes at 60 a second.
      ok: (get(stalled.page, 'repeated.missed') ?? 0) >= 3 * Math.max(3, blocks - 2),
      detail: `${stalledRepeats} repeated refreshes with stalls (${get(stalled.page, 'repeated.missed') ?? 0} of them missed outright; about 5 per block expected), ${quietRepeats} in idle`,
    });
    const stalledGap = get(stalled.page, 'presentationInterval.max') ?? 0;
    const quietGap = get(quiet.page, 'presentationInterval.max') ?? 0;
    checks.push({
      name: 'stall stretches the presentation interval',
      // A 100 ms block spans five or six refreshes, so the frame shown after it follows the one
      // before by 83 or 100 ms, depending on where the block falls between refreshes.
      ok: stalledGap >= 80 && stalledGap > quietGap,
      detail: `longest presentation interval ${stalledGap.toFixed(1)} ms with stalls, ${quietGap.toFixed(1)} ms in idle`,
    });
    const stalledJudder = get(stalled.page, 'slotCadenceError.max') ?? 0;
    const quietJudder = get(quiet.page, 'slotCadenceError.max') ?? 0;
    const stalledMean = get(stalled.page, 'slotCadenceError.mean') ?? 0;
    const quietMean = get(quiet.page, 'slotCadenceError.mean') ?? 0;
    checks.push({
      name: 'stall raises cadence error per refresh',
      ok: stalledJudder >= 60 && stalledJudder > quietJudder,
      detail: `per-refresh cadence error mean ${stalledMean.toFixed(1)} ms, max ${stalledJudder.toFixed(1)} ms with stalls; mean ${quietMean.toFixed(1)} ms, max ${quietJudder.toFixed(1)} ms in idle`,
    });
  }
  if (slow) {
    const presented = get(slow.page, 'rates.presented') ?? 0;
    const source = slow.host?.source ?? null;
    checks.push({
      name: 'a 30 a second stream is reported as about 30 presented a second',
      ok: presented >= 27 && presented <= 33,
      detail: `${presented.toFixed(1)} presented a second (the host's source: ${source === null ? 'unknown' : source.toFixed(1)} a second)`,
    });
  }
  const daemon = results.find((result) => result.standalone);
  if (daemon?.standalone) {
    const { live, consoleErrors } = daemon.standalone;
    checks.push({
      name: 'the page went live against the daemon',
      ok: live,
      detail: live ? 'the stage showed the demo iPhone\'s video' : daemon.skipped ?? 'the stream never went live',
    });
    const received = get(daemon.page, 'rates.received') ?? 0;
    const presented = get(daemon.page, 'rates.presented') ?? 0;
    checks.push({
      name: 'frames were received and presented during the drag',
      ok: received >= STANDALONE_FRAME_FLOOR && presented >= STANDALONE_FRAME_FLOOR,
      detail: `${received.toFixed(1)} received and ${presented.toFixed(1)} presented a second (at least ${STANDALONE_FRAME_FLOOR} of each; the picture changes only when a touch reaches the device)${daemon.skipped ? `; ${daemon.skipped}` : ''}`,
    });
    checks.push({
      name: 'the page logged no console errors',
      ok: consoleErrors.length === 0,
      detail: consoleErrors.length === 0 ? 'none' : consoleErrors.slice(0, 5).join(' | '),
    });
  }
  return checks;
}

type Row = { label: string; unit?: string; digits?: number; path: (result: ScenarioResult) => number | null };

const page = (path: string) => (result: ScenarioResult) => get(result.page, path);
const host = (key: keyof HostWindow) => (result: ScenarioResult) => (result.host ? (result.host[key] as number) : null);

export const ROWS: Array<Row | string> = [
  'host (per second)',
  { label: 'source', unit: '/s', digits: 1, path: host('source') },
  { label: 'encoded', unit: '/s', digits: 1, path: host('encoded') },
  { label: 'sent', unit: '/s', digits: 1, path: host('sent') },
  { label: 'encoder dropped', digits: 0, path: host('encoderDropped') },
  { label: 'congested', digits: 0, path: host('congested') },
  { label: 'paced', digits: 0, path: host('paced') },
  { label: 'replaced', digits: 0, path: host('replaced') },
  { label: 'bitrate', unit: ' Mb/s', digits: 2, path: host('mbps') },
  { label: 'target bitrate, first second', unit: ' Mb/s', digits: 2, path: host('targetMbpsFirst') },
  { label: 'target bitrate, last second', unit: ' Mb/s', digits: 2, path: host('targetMbpsLast') },
  { label: 'target bitrate, lowest', unit: ' Mb/s', digits: 2, path: host('targetMbpsMin') },
  { label: 'target bitrate, turns', digits: 0, path: host('targetTurns') },
  { label: 'display gap, median', unit: ' ms', digits: 2, path: host('gapMedianMs') },
  { label: 'display gap, longest', unit: ' ms', digits: 1, path: host('gapMaxMs') },
  { label: 'display to encoded, median', unit: ' ms', digits: 1, path: host('encodeMedianMs') },
  { label: 'display to encoded, worst', unit: ' ms', digits: 1, path: host('encodeWorstMs') },
  'the content in the simulator (its own animation frames)',
  { label: 'frames', unit: '/s', digits: 1, path: (r) => r.content?.fps ?? null },
  { label: 'slowest second', unit: '/s', digits: 1, path: (r) => r.content?.minFps ?? null },
  { label: 'longest gap', unit: ' ms', digits: 1, path: (r) => r.content?.worstGapMs ?? null },
  'page frames (per second)',
  { label: 'received', unit: '/s', digits: 1, path: page('rates.received') },
  { label: 'decoded', unit: '/s', digits: 1, path: page('rates.decoded') },
  { label: 'drawn', unit: '/s', digits: 1, path: page('rates.drawn') },
  { label: 'presented', unit: '/s', digits: 1, path: page('rates.presented') },
  { label: 'animation frames', unit: '/s', digits: 1, path: page('rates.animationFrames') },
  { label: 'refresh slots', unit: '/s', digits: 1, path: page('rates.refreshes') },
  'repeats and losses',
  { label: 'repeated refreshes', digits: 0, path: page('repeated.count') },
  { label: 'of them missed outright', digits: 0, path: page('repeated.missed') },
  { label: 'repeated share', unit: ' %', digits: 1, path: (r) => { const v = get(r.page, 'repeated.share'); return v === null ? null : v * 100; } },
  { label: 'repeated beyond forced', digits: 0, path: page('repeated.excess') },
  { label: 'overwritten', digits: 0, path: page('overwritten') },
  { label: 'skipped at presentation', digits: 0, path: page('skipped') },
  'against drawing on arrival (the slots where the stream was delivering)',
  { label: 'delivering refreshes', digits: 0, path: page('onArrival.deliveringSlots') },
  { label: 'forced repeats', digits: 0, path: page('onArrival.forced') },
  { label: 'repeated: presenter', digits: 0, path: page('onArrival.pageRepeated') },
  { label: 'repeated: on arrival', digits: 0, path: page('onArrival.repeated') },
  { label: 'unseen: presenter (skipped + overwritten)', digits: 0, path: (r) => (r.page ? (get(r.page, 'skipped') ?? 0) + (get(r.page, 'overwritten') ?? 0) : null) },
  { label: 'unseen: on arrival (overwritten)', digits: 0, path: page('onArrival.overwritten') },
  { label: 'dropped: waiting', digits: 0, path: page('dropped.waiting') },
  { label: 'dropped: queue', digits: 0, path: page('dropped.queue') },
  { label: 'dropped: error', digits: 0, path: page('dropped.error') },
  { label: 'dropped: reset', digits: 0, path: page('dropped.reset') },
  { label: 'dropped: display switch', digits: 0, path: page('dropped.displaySwitch') },
  { label: 'dropped: replaced stream', digits: 0, path: page('dropped.streamReplaced') },
  { label: 'vanished', digits: 0, path: page('dropped.vanished') },
  { label: 'keyframe requests', digits: 0, path: page('dropped.keyframeRequests') },
  { label: 'decoder resets', digits: 0, path: page('dropped.decoderResets') },
  'gaps between received frames, by capture time (ms)',
  { label: 'median', unit: ' ms', digits: 2, path: page('sourceGapMs.median') },
  { label: 'p95', unit: ' ms', digits: 2, path: page('sourceGapMs.p95') },
  { label: 'max', unit: ' ms', digits: 1, path: page('sourceGapMs.max') },
  'presentation interval (ms)',
  { label: 'median', unit: ' ms', digits: 2, path: page('presentationInterval.median') },
  { label: 'p95', unit: ' ms', digits: 2, path: page('presentationInterval.p95') },
  { label: 'p99', unit: ' ms', digits: 2, path: page('presentationInterval.p99') },
  { label: 'max', unit: ' ms', digits: 1, path: page('presentationInterval.max') },
  { label: 'std dev', unit: ' ms', digits: 2, path: page('presentationInterval.stddev') },
  'cadence error between presented frames (ms)',
  { label: 'mean', unit: ' ms', digits: 2, path: page('cadenceError.mean') },
  { label: 'p95', unit: ' ms', digits: 2, path: page('cadenceError.p95') },
  { label: 'max', unit: ' ms', digits: 1, path: page('cadenceError.max') },
  'cadence error per refresh, repeats included (ms)',
  { label: 'mean', unit: ' ms', digits: 2, path: page('slotCadenceError.mean') },
  { label: 'p95', unit: ' ms', digits: 2, path: page('slotCadenceError.p95') },
  { label: 'max', unit: ' ms', digits: 1, path: page('slotCadenceError.max') },
  'latency and stages (ms)',
  { label: 'capture to draw, median', unit: ' ms', digits: 1, path: page('latencyMs.toDraw.median') },
  { label: 'capture to draw, p95', unit: ' ms', digits: 1, path: page('latencyMs.toDraw.p95') },
  { label: 'capture to refresh, median', unit: ' ms', digits: 1, path: page('latencyMs.toPresent.median') },
  { label: 'capture to refresh, p95', unit: ' ms', digits: 1, path: page('latencyMs.toPresent.p95') },
  { label: 'capture to refresh, median, first third', unit: ' ms', digits: 1, path: page('latencyMs.toPresentThirds.0') },
  { label: 'capture to refresh, median, last third', unit: ' ms', digits: 1, path: page('latencyMs.toPresentThirds.2') },
  { label: 'presenter delay, median', unit: ' ms', digits: 2, path: page('addedDelayMs.median') },
  { label: 'presenter delay, p95', unit: ' ms', digits: 2, path: page('addedDelayMs.p95') },
  { label: 'presenter delay, max', unit: ' ms', digits: 2, path: page('addedDelayMs.max') },
  { label: 'presenter delay, first third', unit: ' ms', digits: 2, path: page('addedDelayMs.thirds.0') },
  { label: 'presenter delay, last third', unit: ' ms', digits: 2, path: page('addedDelayMs.thirds.2') },
  { label: 'arrival to decoded, median', unit: ' ms', digits: 2, path: page('stageMs.arrivalToDecoded.median') },
  { label: 'arrival to decoded, p95', unit: ' ms', digits: 2, path: page('stageMs.arrivalToDecoded.p95') },
  { label: 'decoded to drawn, median', unit: ' ms', digits: 2, path: page('stageMs.decodedToDrawn.median') },
  { label: 'decoded to drawn, p95', unit: ' ms', digits: 2, path: page('stageMs.decodedToDrawn.p95') },
  'main thread',
  { label: 'long tasks', digits: 0, path: page('mainThread.longTasks') },
  { label: 'long task total', unit: ' ms', digits: 0, path: page('mainThread.longTaskTotalMs') },
  { label: 'long task longest', unit: ' ms', digits: 0, path: page('mainThread.longTaskMaxMs') },
  { label: 'animation frame gap p95', unit: ' ms', digits: 1, path: page('mainThread.animationFrameIntervalP95Ms') },
  { label: 'animation frame gap max', unit: ' ms', digits: 1, path: page('mainThread.animationFrameIntervalMaxMs') },
  'stream and 3D model',
  { label: 'bitrate received', unit: ' Mb/s', digits: 2, path: page('bitrateMbps') },
  { label: 'model frames', unit: '/s', digits: 1, path: (r) => { const n = get(r.page, 'model.frames'); const s = get(r.page, 'window.seconds'); return n === null || !s ? null : n / s; } },
  { label: 'model frames in motion', unit: '/s', digits: 1, path: page('model.fpsDuringMotion') },
  { label: 'model shells painted in motion', unit: '/s', digits: 1, path: page('model.paintsPerSecondInMotion') },
  { label: 'model paint gap in motion, median', unit: ' ms', digits: 1, path: page('model.paintIntervalMsInMotion.median') },
  { label: 'model paint gap in motion, p95', unit: ' ms', digits: 1, path: page('model.paintIntervalMsInMotion.p95') },
  { label: 'model paint gap in motion, max', unit: ' ms', digits: 1, path: page('model.paintIntervalMsInMotion.max') },
  { label: 'model refreshes in motion repeating a shell', digits: 0, path: page('model.repeatedRefreshesInMotion') },
  { label: 'model shells dropped as late', digits: 0, path: page('model.movingDiscards.late') },
  { label: 'model bytes', unit: ' KB/s', digits: 1, path: (r) => { const v = get(r.page, 'model.bytesPerSecond'); return v === null ? null : v / 1024; } },
  { label: 'model PNG decode, median', unit: ' ms', digits: 2, path: page('model.pngDecodeMs.median') },
  { label: 'model PNG decode, p95', unit: ' ms', digits: 2, path: page('model.pngDecodeMs.p95') },
  { label: 'model painted', digits: 0, path: page('model.painted') },
  { label: 'model wire bytes in motion', unit: ' KB/s', path: (r) => {
    const bytes = get(r.page, 'model.wireBytesPerSecondDuringMotion');
    return bytes === null ? null : bytes / 1000;
  } },
  { label: 'host CPU time', unit: ' s', digits: 2, path: (r) => r.hostCpuSeconds ?? null },
  'folds (from the click, median and worst of the window\'s folds)',
  ...([
    ['switchMs', 'to the switch of screens'],
    ['firstPictureMs', 'to the first picture of the new screen'],
    ['blackMs', 'screen shown black'],
    ['sharpMs', 'to the first sharp picture'],
  ] as const).flatMap(([key, label]) => (['median', 'worst'] as const).map((which) => ({
    label: `${label}, ${which}`, unit: ' ms', digits: 0,
    path: (r: ScenarioResult) => foldFigure(r, key, which),
  }))),
  { label: 'first picture\'s detail, median', unit: ' %', digits: 0, path: (r) => {
    const value = foldFigure(r, 'firstSharpness', 'median');
    return value === null ? null : value * 100;
  } },
  { label: '3D video upload, median', unit: ' ms', digits: 2, path: page('modelVideo.uploadMs.median') },
  { label: '3D video upload, p95', unit: ' ms', digits: 2, path: page('modelVideo.uploadMs.p95') },
  { label: '3D model paint, median', unit: ' ms', digits: 2, path: page('modelVideo.paintMs.median') },
  { label: '3D model paint, p95', unit: ' ms', digits: 2, path: page('modelVideo.paintMs.p95') },
  { label: 'folds measured', digits: 0, path: (r) => (r.page as { folds?: unknown[] } | undefined)?.folds?.length ?? null },
  'moving model timing (ms)',
  ...Object.entries({
    prepare: 'prepare pose and meshes', rendererSetup: 'prepare renderer', gpu: 'render submit to GPU completion',
    toScan: 'GPU completion to alpha scan', alphaScan: 'alpha scan', pngEncode: 'PNG encode',
    toSend: 'encode completion to send', send: 'encrypt and queue send', poseToSend: 'pose to send',
    sentToArrival: 'send to socket arrival', poseToRefresh: 'pose to refresh',
  }).flatMap(([key, label]) => ['median', 'p95'].map((percentile) => ({
    label: `${label}, ${percentile}`, unit: ' ms', digits: 2,
    path: (r: ScenarioResult) => get(r.modelTiming, `stagesMs.${key}.${percentile}`),
  }))),
  { label: 'tick interval, median', unit: ' ms', digits: 2, path: (r) => get(r.modelTiming, 'tickMs.median') },
  { label: 'ack round trip, median', unit: ' ms', digits: 2, path: (r) => get(r.modelTiming, 'ackRoundTripMs.median') },
  { label: 'attempts waiting for render', digits: 0, path: (r) => get(r.modelTiming, 'renderWait.attempts') },
  { label: 'attempts waiting for ack', digits: 0, path: (r) => get(r.modelTiming, 'ackWait.attempts') },
  { label: 'time waiting for render', unit: ' ms', path: (r) => get(r.modelTiming, 'renderWait.totalMs') },
  { label: 'time waiting for ack', unit: ' ms', path: (r) => get(r.modelTiming, 'ackWait.totalMs') },
  'input',
  { label: 'pointer moves sent', unit: '/s', digits: 1, path: (r) => r.input?.movesPerSecond ?? null },
  { label: 'pointer moves the page got', unit: '/s', digits: 1, path: (r) => r.input?.handledPerSecond ?? null },
];

/** The median or the worst of one figure over a scenario's folds; the first fold, which finds no earlier picture of the screen it opens, counts too. */
function foldFigure(r: ScenarioResult, key: string, which: 'median' | 'worst'): number | null {
  const folds = (r.page as { folds?: Record<string, number | null>[] } | undefined)?.folds;
  if (!folds) return null;
  const values = folds.map((fold) => fold[key]).filter((v): v is number => typeof v === 'number');
  if (values.length === 0) return null;
  if (which === 'worst') return key === 'firstSharpness' ? Math.min(...values) : Math.max(...values);
  return median(values);
}

function format(value: number | null, row: Row): string {
  if (value === null) return '–';
  return `${value.toFixed(row.digits ?? 1)}${row.unit ?? ''}`;
}

function median(values: number[]): number | null {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

/** A table with one column per scenario; `cells` gives each row's value for one scenario. */
function table(columns: string[], cell: (row: Row, column: number) => number | null): string {
  const labelWidth = Math.max(...ROWS.map((row) => (typeof row === 'string' ? 0 : row.label.length))) + 2;
  const widths = columns.map((name, index) => Math.max(name.length, ...ROWS.map((row) => (typeof row === 'string' ? 0 : format(cell(row, index), row).length))) + 2);
  const lines = [''.padEnd(labelWidth) + columns.map((name, index) => name.padStart(widths[index])).join('')];
  for (const row of ROWS) {
    if (typeof row === 'string') {
      lines.push('', row);
      continue;
    }
    const values = columns.map((_, index) => cell(row, index));
    if (values.every((value) => value === null)) continue;
    lines.push(`  ${row.label}`.padEnd(labelWidth) + values.map((value, index) => format(value, row).padStart(widths[index])).join(''));
  }
  return lines.join('\n');
}

interface Report {
  label: string;
  valid: boolean;
  startedAt: string;
  environment: Record<string, any>;
  options: Record<string, any>;
  scenarios: ScenarioResult[];
  checks: Check[];
  limits: string[];
}

export function renderReport(report: Report): string {
  const ran = report.scenarios.filter((scenario) => scenario.page);
  const lines: string[] = [];
  lines.push(`Tether browser stream benchmark${report.label ? `: ${report.label}` : ''}  (${report.startedAt})`);
  lines.push(`Host commit ${report.environment.commit}${report.environment.dirty ? ` (working tree had ${report.environment.dirtyFiles} files with uncommitted changes, diff ${report.environment.diffHash})` : ''}; Chrome ${report.environment.chrome}; ${report.environment.os}`);
  lines.push('');
  lines.push(table(ran.map((scenario) => (scenario.animate && scenario.animate !== report.options.animate ? `${scenario.name}` : scenario.name)), (row, index) => row.path(ran[index])));
  lines.push('');
  for (const scenario of report.scenarios) {
    if (scenario.skipped) lines.push(`Skipped ${scenario.name}: ${scenario.skipped}`);
    for (const note of scenario.notes ?? []) lines.push(`${scenario.name}: ${note}`);
  }
  lines.push('', 'Checks of the instrument:');
  for (const check of report.checks) lines.push(`  ${check.ok ? 'ok  ' : 'FAIL'} ${check.name}: ${check.detail}`);
  if (!report.valid) lines.push('', 'AT LEAST ONE CHECK OF THE INSTRUMENT FAILED: these numbers must not be trusted.');
  lines.push('', 'What this method cannot see:');
  for (const limit of report.limits) lines.push(`  - ${limit}`);
  return lines.join('\n');
}

function summarise(files: string[]): void {
  const reports = files.map((file) => JSON.parse(readFileSync(file, 'utf8')) as Report);
  const names = [...new Set(reports.flatMap((report) => report.scenarios.filter((s) => s.page).map((s) => s.name)))];
  const columns = names.map((name) => name);
  const text = table(columns, (row, index) => {
    const values = reports
      .map((report) => report.scenarios.find((scenario) => scenario.name === names[index] && scenario.page))
      .filter((scenario): scenario is ScenarioResult => Boolean(scenario))
      .map((scenario) => row.path(scenario))
      .filter((value): value is number => value !== null);
    return median(values);
  });
  console.log(`Median of ${reports.length} runs: ${files.join(', ')}\n\n${text}`);
}

// MARK: Main

async function describeEnvironment(chrome: Chrome, page: Page, options: Options): Promise<Record<string, any>> {
  const git = (...args: string[]) => {
    try { return execFileSync('git', args, { cwd: ROOT, encoding: 'utf8' }).trim(); } catch { return ''; }
  };
  const version = (await chrome.cdp.send('Browser.getVersion')) as { product?: string };
  let gpu: unknown = null;
  try { gpu = await chrome.cdp.send('SystemInfo.getInfo'); } catch { /* not offered */ }
  const decoding = await page.evaluate<Record<string, unknown>>(`(async () => {
    const out = {};
    if (typeof VideoDecoder !== 'function') return { available: false };
    // High profile, level 5.2: what the host's encoder asks for at these sizes.
    for (const preference of ['no-preference', 'prefer-hardware', 'prefer-software']) {
      try {
        const result = await VideoDecoder.isConfigSupported({ codec: 'avc1.640034', codedWidth: 1206, codedHeight: 2622, hardwareAcceleration: preference, optimizeForLatency: true });
        out[preference] = result.supported;
      } catch (error) { out[preference] = String(error); }
    }
    return { available: true, ...out, devicePixelRatio: devicePixelRatio, userAgent: navigator.userAgent };
  })()`);
  const sysctl = (name: string) => { try { return execFileSync('sysctl', ['-n', name], { encoding: 'utf8' }).trim(); } catch { return ''; } };
  return {
    commit: git('rev-parse', '--short', 'HEAD'),
    branch: git('rev-parse', '--abbrev-ref', 'HEAD'),
    dirty: git('status', '--porcelain', '--untracked-files=no').length > 0,
    // Identifies the uncommitted changes the measurement included, if any.
    dirtyFiles: git('status', '--porcelain', '--untracked-files=no').split('\n').filter(Boolean).length,
    diffHash: (() => { try { return createHash('sha256').update(execFileSync('git', ['diff', 'HEAD'], { cwd: ROOT, maxBuffer: 1 << 28 })).digest('hex').slice(0, 12); } catch { return ''; } })(),
    node: process.version,
    chrome: version.product ?? 'unknown',
    os: `${sysctl('kern.ostype')} ${sysctl('kern.osrelease')}, ${sysctl('hw.model')}, ${sysctl('hw.ncpu')} cores`,
    viewport: options.viewport,
    videoDecoding: decoding,
    gpu,
  };
}

function limitsOf(environment: Record<string, any>, results: ScenarioResult[]): string[] {
  if (environment.simulator) return simulatorLimits(environment);
  if (results.some((result) => result.standalone)) return standaloneLimits(environment);
  const idleResult = results.find((result) => result.name === 'idle' && result.page);
  const rate = idleResult ? get(idleResult.page, 'rates.animationFrames') : null;
  const decoding = environment.videoDecoding ?? {};
  const hardware = decoding['prefer-hardware'];
  const software = decoding['prefer-software'];
  return [
    `Whether Chrome decoded in hardware or in software is not observable from the page: it reports that hardware decoding ${hardware === true ? 'is' : 'is not'} supported for this configuration and software decoding ${software === true ? 'is' : 'is not'}; the GPU information of the report (gpu.videoDecoding, gpu.featureStatus) says what Chrome offers.`,
    `The animation-frame rate headless Chrome ran at in the idle scenario was ${rate === null ? 'unknown' : `${rate.toFixed(1)} a second`}; a headless page's animation frames come from a timer, not from a real display's refresh, so they show when the page could have drawn, not what a screen showed. A stream above that rate cannot be presented in full.`,
    'Presentation time is the animation frame\'s timestamp, not the moment pixels left the GPU; compositing and display latency are not measured.',
    'Capture times are the host\'s clock converted with the clock estimate the protocol already makes from pings; its error (a millisecond or so) shifts latency figures but not intervals or cadence error.',
    'The picture is a synthetic bar and scrolling rows on a fake device: encode cost and bitrate differ from a real simulator\'s, and the host\'s pacing sees a perfectly regular source.',
    'The host and Chrome share this Mac with whatever else runs on it; the figures include that noise. Run more than once and compare medians.',
  ];
}

function standaloneLimits(environment: Record<string, any>): string[] {
  const decoding = environment.videoDecoding ?? {};
  return [
    `Whether Chrome decoded in hardware or in software is not observable from the page: it reports that hardware decoding ${decoding['prefer-hardware'] === true ? 'is' : 'is not'} supported for this configuration.`,
    'A headless page\'s animation frames come from a timer, not from a real display\'s refresh, so they show when the page could have drawn, not what a screen showed; presentation time is the animation frame\'s timestamp, not the moment pixels left the GPU.',
    'The daemon prints no stream statistics, so there are no host figures: only what the page saw.',
    'The picture is a demo device\'s still screen with a dot where it is touched, redrawn on each touch: the frame rate follows the drag, and encode cost and bitrate say nothing about a real device.',
    'Capture times are the host\'s clock converted with the estimate the protocol makes from pings; its error shifts latency figures but not intervals or cadence error.',
    'The daemon and Chrome share this Mac with whatever else runs on it; the figures include that noise. Run more than once and compare medians.',
  ];
}

function simulatorLimits(environment: Record<string, any>): string[] {
  const decoding = environment.videoDecoding ?? {};
  return [
    `Whether Chrome decoded in hardware or in software is not observable from the page: it reports that hardware decoding ${decoding['prefer-hardware'] === true ? 'is' : 'is not'} supported for this configuration.`,
    'A headless page\'s animation frames come from a timer, not from a real display\'s refresh, so they show when the page could have drawn, not what a screen showed; presentation time is the animation frame\'s timestamp, not the moment pixels left the GPU.',
    'Capture times are the host\'s clock converted with the estimate the protocol makes from pings; its error shifts latency figures but not intervals or cadence error. The time the simulator took from changing its picture to the host receiving it is not measured: capture time is when the picture reached the host.',
    'The gaps between a simulator\'s frames by capture time are those of the frames the host sent; a picture the host replaced or the encoder dropped widens one. The host\'s own once-a-second figures (display gap, longest) cover every picture the display delivered.',
    'The content is a web page in the simulator\'s browser: its own animation frames (the content rows) say whether the page ran at the rate it asked for. Scrolling is the browser\'s own, driven by Tether\'s touch input through the page.',
    'The host and Chrome share this Mac with the simulator and whatever else runs on it; the figures include that noise. The run is made with the heavy lock held, but other sessions\' simulators and tools can still use CPU and GPU.',
  ];
}

async function main(): Promise<void> {
  const argv = process.argv.slice(2);
  if (argv[0] === 'touch') {
    const options = parseOptions(argv.slice(1));
    if (options.seconds % 10 !== 0) fail('touch needs --seconds in whole 10-second cycles.');
    if (!options.simulator) fail(`${argv[0]} needs --simulator <udid> running the benchmark fixture`);
    hostWebRoot = options.webRoot;
    const simulator = simulatorInfo(options.simulator);
    const refusal = simulatorRefusal(simulator, options.simulator, process.env);
    if (refusal) fail(refusal);
    try {
      const binary = builtBinary(REMOTE_PACKAGE, 'tether-remote-host', 'host');
      const tool = builtBinary(join(ROOT, 'Packages/TetherViewProbe'), 'tether-viewprobe', 'view probe');
      const apps = execFileSync(tool, ['apps', '--udid', options.simulator], { encoding: 'utf8' });
      const pid = Number(/^dev\.tether\.ViewProbeFixture\s+pid (\d+)\s+active/m.exec(apps)?.[1]);
      if (!pid) fail('Open the benchmark fixture on the test simulator first.');
      const host = await startHost(binary, 0, argv[0], 0, options.simulator);
      const chrome = await startChrome(options.chrome);
      const page = await Page.open(chrome.cdp, options.viewport);
      const { measureTouches } = await import('./touch-bench.ts');
      await page.send('Page.navigate', { url: `http://localhost:${host.port}/?bench&codec=h264#pair=${encodeURIComponent(host.code)}` });
      await selectDevice(page, options.simulator);
      await waitForLive(page);
      await page.waitFor('Number.isFinite(tetherBench.hostTimeMs(0))', 'clock synchronisation');
      await measureTouches(page, options, host.child.pid!, pid, simulator!.runtime, simulator!.deviceType, host.seconds);
    } finally {
      await cleanup();
    }
    return;
  }
  if (argv[0] === 'summarize') {
    if (argv.length < 2) fail(USAGE);
    summarise(argv.slice(1).map((file) => resolve(file)));
    return;
  }
  const options = parseOptions(argv);
  hostWebRoot = options.webRoot;
  const startedAt = new Date().toISOString();
  try {
    if (options.build || options.buildOnly) build(options.standalone);
    if (options.buildOnly) return;
    const binary = options.standalone
      ? builtBinary(DAEMON_PACKAGE, 'tether-daemon', 'daemon')
      : builtBinary(REMOTE_PACKAGE, 'tether-remote-host', 'host');
    let simulator: SimulatorInfo | undefined;
    if (options.simulator) {
      const info = simulatorInfo(options.simulator);
      const refusal = simulatorRefusal(info, options.simulator, process.env);
      if (refusal) fail(refusal);
      simulator = info as SimulatorInfo;
    }
    // The switching scenarios hide a page behind another, as switching browser tabs does: Chrome
    // must then treat it as a background tab. The other scenarios have one page, always in front.
    const chrome = await startChrome(options.chrome, options.scenarios.some((s) => (SWITCHING_SCENARIOS as readonly string[]).includes(s)));
    const results: ScenarioResult[] = [];
    let environment: Record<string, any> = {};

    // A real simulator: the host serves only it, and its browser shows moving content.
    if (simulator) {
      const content = await startContentServer();
      const others = options.otherSimulator ? [options.otherSimulator] : [];
      let otherIsDuo = false;
      if (options.otherSimulator) {
        const other = simulatorInfo(options.otherSimulator);
        const refusal = simulatorRefusal(other, options.otherSimulator, process.env);
        if (refusal) fail(refusal);
        // A second Duo: switching between two foldables, each with its 3D shell.
        otherIsDuo = Boolean(other?.isDuo);
      }
      const host = await startHost(binary, 0, 'simulator', 0, simulator.udid, others);
      const page = await Page.open(chrome.cdp, options.viewport);
      await page.send('Page.navigate', { url: `http://localhost:${host.port}/?bench#pair=${encodeURIComponent(host.code)}` });
      await page.waitFor(`typeof tetherBench === 'object'`, 'the page to load', 30_000);
      await selectDevice(page, simulator.udid);
      // The simulator shows its home screen, which does not change: the first picture is enough here.
      await page.waitFor(`document.querySelector('#stage')?.dataset.live === 'true'`, 'the stream to go live', 45_000);
      environment = { ...(await describeEnvironment(chrome, page, options)), simulator };
      const context: Context = { page, host, options, animate: 0, content, simulator, chrome };
      for (const name of options.scenarios as Array<(typeof SIMULATOR_SCENARIOS)[number] | 'sim-switching'>) {
        if (name === 'sim-switching') {
          try {
            if (!simulator.isDuo) throw new Error(`${simulator.name} is not an iPhone Duo`);
            await openContent(content, simulator.udid, 'animation');
            results.push(...await switching(context, name, simulator.udid, options.otherSimulator!, otherIsDuo));
          } catch (error) {
            results.push({ name, skipped: `failed: ${error instanceof Error ? error.message : error}` });
          }
          continue;
        }
        try {
          results.push(await simulatorScenario(context, name));
        } catch (error) {
          results.push({ name, skipped: `failed: ${error instanceof Error ? error.message : error}` });
        }
      }
      if (page.consoleErrors.length > 0) {
        results.push({ name: 'page-errors', skipped: `the page logged errors: ${page.consoleErrors.slice(0, 5).join(' | ')}` });
      }
      await page.close();
      await stopProcess(host.child);
    }

    // The standalone daemon, as `tether serve --demo` runs it.
    if (options.standalone) {
      const { host, link } = await startDaemon(binary);
      const page = await Page.open(chrome.cdp, options.viewport);
      await page.send('Page.navigate', { url: link });
      await page.waitFor(`typeof tetherBench === 'object'`, 'the page to load', 30_000);
      environment = await describeEnvironment(chrome, page, options);
      const name = 'standalone-drag';
      let live = false;
      let result: ScenarioResult;
      try {
        await selectDevice(page, 'FAKE-IPHONE');
        // The picture is still until it is touched: the first one is enough to be live.
        await page.waitFor(`document.querySelector('#stage')?.dataset.live === 'true'`, 'the stream to go live', 45_000);
        live = true;
        await settle(page);
        // The warm-up has to drag, or nothing is sent. It leaves the counting of moves to the
        // measured sweep: a second counter on the page would count every move twice.
        await dragSweep(page, options.warmup, options.dragRate, false);
        result = await drag({ page, host, options, animate: 0 }, name);
      } catch (error) {
        result = { name, skipped: `failed: ${error instanceof Error ? error.message : error}` };
      }
      results.push({ ...result, standalone: { live, consoleErrors: [...page.consoleErrors] } });
      await page.close();
      await stopProcess(host.child);
    }

    // The main run: the demo devices animate at the chosen rate.
    if (!simulator && !options.standalone) {
      const host = await startHost(binary, options.animate, `${options.animate}`);
      const page = await Page.open(chrome.cdp, options.viewport);
      await page.send('Page.navigate', { url: `http://localhost:${host.port}/?bench#pair=${encodeURIComponent(host.code)}` });
      await page.waitFor(`typeof tetherBench === 'object'`, 'the page to load', 30_000);
      await selectDevice(page, 'FAKE-IPHONE');
      await waitForLive(page);
      environment = await describeEnvironment(chrome, page, options);
      console.log(`==> warming up for ${options.warmup} s`);
      await sleep(options.warmup * 1000);
      const context: Context = { page, host, options, animate: options.animate, chrome };
      const phoneScenarios: Record<string, () => Promise<ScenarioResult>> = {
        idle: () => idle(context),
        drag: () => drag(context),
        'ui-churn': () => uiChurn(context),
        stall: () => stall(context),
      };
      for (const name of options.scenarios) {
        if (name === 'duo-fold' || name === 'switching' || (UNEVEN_SCENARIOS as readonly string[]).includes(name)) continue;
        await settle(page);
        try {
          results.push(await phoneScenarios[name]());
        } catch (error) {
          results.push({ name, skipped: `failed: ${error instanceof Error ? error.message : error}` });
        }
      }
      if (options.scenarios.includes('duo-fold')) {
        await settle(page);
        try {
          results.push(await duoFold(context));
        } catch (error) {
          results.push({ name: 'duo-fold', skipped: `failed: ${error instanceof Error ? error.message : error}` });
        }
      }
      if (options.scenarios.includes('switching')) {
        await settle(page);
        try {
          results.push(...await switching(context, 'switching', 'FAKE-DUO', 'FAKE-IPHONE'));
        } catch (error) {
          results.push({ name: 'switching', skipped: `failed: ${error instanceof Error ? error.message : error}` });
        }
      }
      if (page.consoleErrors.length > 0) {
        results.push({ name: 'page-errors', skipped: `the page logged errors: ${page.consoleErrors.slice(0, 5).join(' | ')}` });
      }
      await page.close();
      await stopProcess(host.child);
    }

    // Uneven delivery, each on a host of its own.
    // `bursts` keeps the source even and holds the link instead (scripts/link.ts): frames a link
    // holds back reach the page together, which frames withheld at the source (`source-bursts`) do
    // not: the host sends only the newest picture it has.
    const uneven: Record<(typeof UNEVEN_SCENARIOS)[number], { source: { jitter?: number; bursts?: number; stamp?: boolean; grain?: boolean }; link?: LinkShape; drop?: boolean; note: string }> = {
      jitter: { source: { jitter: options.jitter }, note: `each frame delivered up to ${options.jitter} ms late` },
      'jitter-stamped': {
        source: { jitter: options.jitter, stamp: true },
        note: `each frame delivered up to ${options.jitter} ms late, stamped with the time it was drawn`,
      },
      bursts: {
        source: { stamp: true },
        link: { holdMs: options.burstMs, everyMs: 500, seed: 7 },
        note: `the link holds everything back for ${options.burstMs} ms twice a second, then delivers it at once; frames stamped with the time they were drawn`,
      },
      'thin-link': {
        source: { stamp: true, grain: true },
        link: { megabitsPerSecond: LINK_MBPS, delayMs: LINK_DELAY_MS },
        note: `the link carries ${LINK_MBPS} Mb/s and adds ${LINK_DELAY_MS} ms`,
      },
      'stalling-link': {
        source: { stamp: true, grain: true },
        link: { stallMs: LINK_STALL_MS, stallEveryMs: LINK_STALL_EVERY_MS, seed: 7 },
        note: `the link stops for ${LINK_STALL_MS} ms once every ${LINK_STALL_EVERY_MS / 1000} s, then delivers what it held`,
      },
      'dropped-link': {
        source: { stamp: true, grain: true },
        link: {},
        drop: true,
        note: 'the connection is cut halfway through; the page connects again',
      },
      'source-bursts': {
        source: { bursts: options.burstFrames, stamp: true },
        note: `the source withholds ${options.burstFrames} frames in a row twice a second, then delivers them together, each stamped with the time it was drawn`,
      },
    };
    for (const name of UNEVEN_SCENARIOS) {
      if (!options.scenarios.includes(name)) continue;
      const host = await startHost(binary, options.animate, name, uneven[name].source);
      const shape = uneven[name].link;
      const link = shape ? await startLink(host.port, shape) : undefined;
      const page = await Page.open(chrome.cdp, options.viewport);
      await page.send('Page.navigate', { url: `http://localhost:${link?.port ?? host.port}/?bench#pair=${encodeURIComponent(host.code)}` });
      await page.waitFor(`typeof tetherBench === 'object'`, 'the page to load', 30_000);
      await selectDevice(page, 'FAKE-IPHONE');
      await waitForLive(page);
      await sleep(options.warmup * 1000);
      const context: Context = { page, host, options, animate: options.animate, chrome };
      const result = uneven[name].drop && link
        ? await measure(context, name, async () => {
          await sleep(options.seconds * 500);
          link.drop();
          await sleep(options.seconds * 500);
        })
        : await idle(context, name);
      result.notes = [...(result.notes ?? []), uneven[name].note];
      if (link?.drops) result.notes.push(`the link cut the connection ${link.drops} time${link.drops === 1 ? '' : 's'}`);
      if (link) result.notes.push(`the link held back ${link.holds} times, ${Math.round(link.heldMs)} ms in all`);
      results.push(result);
      await page.close();
      await link?.close();
      await stopProcess(host.child);
    }

    // The instrument check at another rate, on a host of its own.
    if (options.check30) {
      const host = await startHost(binary, 30, '30');
      const page = await Page.open(chrome.cdp, options.viewport);
      await page.send('Page.navigate', { url: `http://localhost:${host.port}/?bench#pair=${encodeURIComponent(host.code)}` });
      await page.waitFor(`typeof tetherBench === 'object'`, 'the page to load', 30_000);
      await selectDevice(page, 'FAKE-IPHONE');
      await waitForLive(page);
      await sleep(options.warmup * 1000);
      const result = await idle({ page, host, options, animate: 30 }, 'idle-30fps');
      results.push(result);
    }

    if (options.duoScreenshots) await screenshotDuo(binary, chrome, options, options.duoScreenshots);
    const checks = instrumentChecks(results);
    const report: Report = {
      label: options.label,
      valid: checks.every((check) => check.ok) && results.some((result) => result.page),
      startedAt,
      environment,
      options: { ...options, chrome: undefined },
      scenarios: results,
      checks,
      limits: limitsOf(environment, results),
    };
    const text = renderReport(report);
    mkdirSync(resolve(options.out, '..'), { recursive: true });
    writeFileSync(options.out, `${JSON.stringify(report, null, 2)}\n`);
    writeFileSync(options.out.replace(/\.json$/, '') + '.txt', `${text}\n`);
    console.log(`\n${text}\n\n--- JSON (${options.out.replace(ROOT, '.')}) ---`);
    console.log(JSON.stringify(report, null, 2));
    process.exitCode = report.valid ? 0 : 2;
  } finally {
    await cleanup();
  }
}

if (import.meta.main) {
  // Exit once done: a socket or child pipe left open must not keep the run waiting.
  main().then(() => process.exit(process.exitCode ?? 0), (error) => {
    console.error(error instanceof UsageError ? error.message : error instanceof Error ? error.stack ?? error.message : error);
    void cleanup().finally(() => process.exit(1));
  });
}
