// Records the 3D iPhone Duo shells a real Tether host renders, for the demo build to play back
// (see "The demo build" in README.md). Run it with a simulator of your own:
//
//   UDID=$(xcrun simctl create TetherTest-DuoShells com.apple.CoreSimulator.SimDeviceType.iPhone-Duo \
//       com.apple.CoreSimulator.SimRuntime.iOS-27-1)
//   (cd Packages/TetherRemote && ../../Scripts/heavy.sh swift build --product tether-remote-host)
//   Scripts/with-simulator.sh "$UDID" node Packages/TetherRemote/Web/scripts/record-duo-shells.ts <library>
//   xcrun simctl delete "$UDID"
//
// It starts its own `tether-remote-host` for that one simulator (a free port, a temporary state
// folder, stopped at the end), pairs with it as a browser would, through the page's WebAssembly
// client, starts a stream of the Duo and asks for the 3D model at the demo's stage size. Then it
// folds the Duo through the motions the demo plays (`MOTIONS`) and keeps every shell the host sends
// for each, with its mesh, buttons and presentation time, in `<library>/shells/<appearance>/`:
// `<motion>.json` and one `<motion>-<n>.png` per shell. Nothing of the simulator (its identifier,
// its name, its screen) is written: a shell is the device's body alone, with the screens cut out.
// `scripts/pack-duo-shells.ts` turns the recordings into the demo's files.
//
// The simulator cannot be opened by angle from its cover display past about 40° (it never lights
// the inner display), so the turn from the cover display to the inner one is recorded only from
// the postures' buttons, which a real host shows the same way.
//
// Options: `--appearances light,dark` (default both), `--view 888x790` (the stage size, in points;
// the demo's stage in a window of 1440 × 900), `--scale 2` (pixels per point asked for),
// `--host <path>` (a built tether-remote-host).

import { execFileSync, spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const web = resolve(here, '..');

const args = process.argv.slice(2);
function option(name: string, fallback: string): string {
  const index = args.indexOf(`--${name}`);
  return index >= 0 ? args[index + 1] : fallback;
}
const library = args.find((arg, index) => !arg.startsWith('--') && !args[index - 1]?.startsWith('--'));
const udid = (process.env.TETHER_SIM_UDIDS ?? '').split(',')[0];
if (!library || !udid) {
  console.error('usage: Scripts/with-simulator.sh <udid> node scripts/record-duo-shells.ts <library> [--appearances light,dark] [--view 600x520] [--scale 2] [--host <path>]');
  process.exit(2);
}
const appearances = option('appearances', 'light,dark').split(',') as Array<'light' | 'dark'>;
const [viewWidth, viewHeight] = option('view', '888x790').split('x').map(Number);
const pixelsPerPoint = Number(option('scale', '2'));

/**
 * The motions recorded, in order: each starts where the one before left the Duo. A motion folds to
 * a posture or to one hinge angle and keeps every shell on the way, or steps through a series of
 * angles and keeps only each one's settled shell (the hinge slider's angles at rest).
 */
interface Motion {
  name: string;
  /** A posture to fold to, recording every shell on the way. */
  posture?: 'closed' | 'halfOpen' | 'open';
  /** One hinge angle to fold to, recording every shell on the way. */
  hinge?: number;
  /** Angles to stop at one after the other, keeping only each one's settled shell. */
  angles?: number[];
  /** A fold the simulator may refuse: the motion is then left out. */
  mayFail?: boolean;
}

const range = (from: number, to: number, step: number) => {
  const list: number[] = [];
  for (let angle = from; step > 0 ? angle <= to + 1e-9 : angle >= to - 1e-9; angle += step) list.push(Math.round(angle * 100) / 100);
  return list;
};

export const MOTIONS: Motion[] = [
  { name: 'settle-closed', posture: 'closed' },
  // The cover display stays in use up to 40°: the slider's angles on it.
  { name: 'cover', angles: range(0, 38, 2) },
  { name: 'settle-closed-again', posture: 'closed' },
  // The posture buttons, from one posture to another.
  { name: 'closed-open', posture: 'open' },
  // The inner display stays in use down to 20°: the slider's angles on it.
  { name: 'inner', angles: range(180, 22, -2) },
  // The slider taken under 20°: the body turns back to the cover display. (Taken over 40° from
  // the cover display, the simulator does not light its inner display, and the host refuses.)
  { name: 'inner-cover', hinge: 10, mayFail: true },
  { name: 'settle-closed-once-more', posture: 'closed' },
  { name: 'closed-halfOpen', posture: 'halfOpen' },
  { name: 'halfOpen-open', posture: 'open' },
  { name: 'open-closed', posture: 'closed' },
  { name: 'settle-open', posture: 'open' },
  { name: 'open-halfOpen', posture: 'halfOpen' },
  { name: 'halfOpen-closed', posture: 'closed' },
];

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));
const cleanups: Array<() => unknown> = [];
async function cleanup(): Promise<void> {
  for (const undo of cleanups.splice(0).reverse()) {
    try { await undo(); } catch { /* going anyway */ }
  }
}
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP'] as const) {
  process.on(signal, () => { void cleanup().finally(() => process.exit(130)); });
}

async function freePort(): Promise<number> {
  return await new Promise((done, failed) => {
    const server = createServer();
    server.once('error', failed);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      const port = typeof address === 'object' && address ? address.port : 0;
      server.close(() => done(port));
    });
  });
}

// MARK: The host

function hostBinary(): string {
  const given = option('host', '');
  if (given) return given;
  const bin = execFileSync('swift', ['build', '--product', 'tether-remote-host', '--show-bin-path'], {
    cwd: resolve(web, '..'), encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'],
  }).trim();
  return join(bin, 'tether-remote-host');
}

async function startHost(): Promise<{ port: number; code: string }> {
  const binary = hostBinary();
  if (!existsSync(binary)) throw new Error(`no tether-remote-host at ${binary}: build it first`);
  const state = mkdtempSync(join(tmpdir(), 'tether-duo-shells-'));
  const codeFile = join(state, 'pairing-code.txt');
  const stateDir = join(state, 'state');
  mkdirSync(stateDir);
  const port = await freePort();
  const child: ChildProcess = spawn(binary, [
    '--only', udid, '--browser', String(port), '--no-bonjour', '--pair', '--code-file', codeFile, '--state-dir', stateDir,
  ], { stdio: ['ignore', 'ignore', 'pipe'] });
  let log = '';
  child.stderr?.on('data', (chunk: Buffer) => { log = (log + chunk.toString('utf8')).slice(-4000); });
  cleanups.push(async () => {
    if (child.exitCode === null && child.signalCode === null) {
      const exited = new Promise<void>((done) => child.once('exit', () => done()));
      child.kill('SIGTERM');
      const timer = setTimeout(() => child.kill('SIGKILL'), 3000);
      await exited;
      clearTimeout(timer);
    }
    rmSync(state, { recursive: true, force: true });
  });
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`the host stopped:\n${log}`);
    if (existsSync(codeFile)) {
      const code = readFileSync(codeFile, 'utf8').trim();
      if (code) return { port, code };
    }
    await sleep(100);
  }
  throw new Error('the host did not open pairing');
}

// MARK: The client

/* eslint-disable @typescript-eslint/no-explicit-any */
const glue: any = await import(join(web, 'src/pkg/tether_remote_wasm.js'));
glue.initSync({ module: readFileSync(join(web, 'src/pkg/tether_remote_wasm_bg.wasm')) });
const nowUs = () => Math.round((performance.timeOrigin + performance.now()) * 1000);

type Listener = (event: any) => void;

class Client {
  #client: any;
  #socket: WebSocket;
  #listeners = new Set<Listener>();
  #nextRequest = 1;
  #replies = new Map<number, (result: any) => void>();
  established: Promise<void>;

  constructor(port: number, code: string) {
    const identity = glue.generateIdentity();
    this.#client = glue.Client.pair(identity.clientId, 'Duo shell recorder', identity.privateKey, identity.publicKey, glue.normalizeCode(code));
    const origin = `http://localhost:${port}`;
    // Node's WebSocket takes the headers a browser would send, which the host checks.
    this.#socket = new (WebSocket as any)(`ws://localhost:${port}/ws`, { headers: { Origin: origin } });
    this.#socket.binaryType = 'arraybuffer';
    let established: () => void = () => {};
    this.established = new Promise((done) => { established = done; });
    this.#socket.onopen = () => this.#flush();
    this.#socket.onmessage = (message) => {
      const events: any[] = this.#client.receive(new Uint8Array(message.data as ArrayBuffer), nowUs());
      this.#flush();
      for (const event of events) {
        if (event.type === 'established') established();
        if (event.type === 'reply') {
          const reply = this.#replies.get(event.requestId);
          this.#replies.delete(event.requestId);
          reply?.(event.result);
        }
        for (const listener of this.#listeners) listener(event);
      }
    };
    this.#socket.onclose = () => { for (const listener of this.#listeners) listener({ type: 'closed' }); };
    cleanups.push(() => {
      try {
        this.#client.send({ type: 'goodbye', reason: 'clientLeaving' });
        this.#flush();
      } catch { /* closing anyway */ }
      this.#socket.close();
    });
  }

  on(listener: Listener): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  send(message: object): void {
    this.#client.send(message);
    this.#flush();
  }

  request(build: (requestId: number) => object): Promise<any> {
    const requestId = this.#nextRequest++;
    return new Promise((done) => {
      this.#replies.set(requestId, done);
      this.send(build(requestId));
    });
  }

  displayed(streamId: number, captureTimeUs: number, bytes: number): void {
    this.#client.frameDisplayed(streamId, captureTimeUs, bytes, nowUs());
    this.#flush();
  }

  #flush(): void {
    if (this.#socket.readyState !== WebSocket.OPEN) return;
    const bytes: Uint8Array = this.#client.takeOutgoing();
    for (let offset = 0; offset < bytes.length; offset += 1024 * 1024) {
      this.#socket.send(bytes.subarray(offset, offset + 1024 * 1024));
    }
  }
}

function waitFor<T>(client: Client, test: (event: any) => T | undefined, what: string, timeoutMs = 30_000): Promise<T> {
  return new Promise((done, failed) => {
    const timer = setTimeout(() => { stop(); failed(new Error(`timed out waiting for ${what}`)); }, timeoutMs);
    const stop = client.on((event) => {
      const value = test(event);
      if (value !== undefined) {
        clearTimeout(timer);
        stop();
        done(value);
      }
    });
  });
}

// MARK: Recording

interface Shell {
  sequence: number;
  activeDisplay: 'cover' | 'inner';
  previewingOpening: boolean;
  hingeAngle: number;
  settled: boolean;
  viewWidth: number;
  viewHeight: number;
  shellX: number;
  shellY: number;
  shellWidth: number;
  shellHeight: number;
  screen: unknown;
  outgoing: unknown;
  buttons: unknown;
  /** Microseconds after the motion's first shell was to be shown; absent for the first. */
  atUs: number;
  /** The file holding its picture, beside the motion's JSON. */
  file: string;
  png?: Uint8Array;
}

/** Keeps every shell of one stream; `take` hands over those since the last call. */
class ShellLog {
  #shells: Array<Shell & { presentationUs?: number }> = [];
  #last: Shell | undefined;
  #received = 0;

  constructor(client: Client, streamId: number) {
    client.on((event) => {
      if (event.type !== 'foldableModelFrame' || event.streamId !== streamId) return;
      client.send({ type: 'foldableModelAck', streamId, sequence: event.sequence });
      const shell = {
        sequence: event.sequence, activeDisplay: event.activeDisplay, previewingOpening: event.previewingOpening,
        hingeAngle: event.hingeAngle, settled: event.settled, viewWidth: event.viewWidth, viewHeight: event.viewHeight,
        shellX: event.shellX, shellY: event.shellY, shellWidth: event.shellWidth, shellHeight: event.shellHeight,
        screen: event.screen ?? null, outgoing: event.outgoing ?? null, buttons: event.buttons,
        presentationUs: event.presentationUs, atUs: 0, file: '', png: new Uint8Array(event.shellPng),
      };
      this.#shells.push(shell);
      this.#last = shell;
      this.#received += 1;
    });
  }

  take(): Shell[] {
    return this.#shells.splice(0);
  }

  /** The last shell that came, even one already taken. */
  get last(): Shell | undefined {
    return this.#last;
  }

  /**
   * Waits until the host has sent a settled shell and then nothing for `quietMs`. A fold to where
   * the Duo already is sends nothing: the last shell, settled, stands for it.
   */
  async settled(quietMs = 600, timeoutMs = 20_000): Promise<void> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const count = this.#received;
      await sleep(quietMs);
      if (this.#received === count && this.#last?.settled) return;
      if (Date.now() > deadline) throw new Error('no settled shell came');
    }
  }
}

function save(directory: string, motion: string, shells: Shell[], extra: object): void {
  const first = (shells[0] as Shell & { presentationUs?: number })?.presentationUs ?? 0;
  const list = shells.map((shell, index) => {
    const { png, ...rest } = shell as Shell & { presentationUs?: number };
    const file = `${motion}-${String(index).padStart(3, '0')}.png`;
    writeFileSync(join(directory, file), png!);
    const { presentationUs, ...kept } = rest;
    return { ...kept, atUs: presentationUs && first ? presentationUs - first : 0, file };
  });
  writeFileSync(join(directory, `${motion}.json`), `${JSON.stringify({ motion, ...extra, shells: list }, null, 1)}\n`);
}

async function main(): Promise<void> {
  const { port, code } = await startHost();
  const client = new Client(port, code);
  await client.established;
  const devices = waitFor(client, (event) => event.type === 'devices' && event.devices.length ? event.devices : undefined, 'the device list');
  client.send({ type: 'subscribeDevices' });
  const [device] = await devices;
  console.log(`recording ${device.modelName ?? device.name}`);

  for (const appearance of appearances) {
    const directory = join(resolve(library!), 'shells', appearance);
    mkdirSync(directory, { recursive: true });
    let posture: any = null;
    let streamId = 0;
    const stop = client.on((event) => {
      if (event.type === 'postureChanged' && event.streamId === streamId) posture = event;
      if (event.type === 'videoFrame' && event.streamId === streamId) client.displayed(streamId, event.captureTimeUs, event.data.byteLength);
    });
    const started = await client.request((requestId) => ({
      type: 'startStream', requestId, deviceId: device.id, maxFps: 60, maxLongSide: 1200, codecs: ['mjpeg'],
    }));
    if (started.type !== 'streamStarted') throw new Error(`no stream: ${JSON.stringify(started)}`);
    streamId = started.info.streamId;
    const shells = new ShellLog(client, streamId);
    const deadline = Date.now() + 20_000;
    while (!posture && Date.now() < deadline) await sleep(100);
    if (!posture) throw new Error('the stream says nothing of a posture: is this an iPhone Duo?');
    client.send({
      type: 'configureFoldableModel', streamId, enabled: true, viewWidth, viewHeight, pixelsPerPoint, appearance,
    });
    await shells.settled();
    shells.take();

    const fold = async (target: object, mayFail = false): Promise<boolean> => {
      const result = await client.request((requestId) => ({ type: 'setPosture', requestId, deviceId: device.id, target }));
      if (result.type === 'done') return true;
      if (!mayFail) throw new Error(`the Duo did not fold: ${JSON.stringify(result)}`);
      return false;
    };
    for (const motion of MOTIONS) {
      if (motion.posture || motion.hinge !== undefined) {
        const folded = await fold(motion.posture ? { type: 'posture', posture: motion.posture } : { type: 'hingeAngle', degrees: motion.hinge }, motion.mayFail);
        await shells.settled(1500);
        if (!folded) {
          shells.take();
          console.log(`${appearance} ${motion.name}: the simulator refused the fold, left out`);
          continue;
        }
        let kept = shells.take();
        if (!kept.length && shells.last) kept = [shells.last];
        save(directory, motion.name, kept, motion.posture ? { posture: motion.posture } : { hinge: motion.hinge });
        console.log(`${appearance} ${motion.name}: ${kept.length} shells, ${kept.filter((s) => s.settled).length} settled`);
      } else {
        const kept: Shell[] = [];
        for (const degrees of motion.angles ?? []) {
          await fold({ type: 'hingeAngle', degrees });
          await shells.settled(800);
          const last = shells.take().filter((shell) => shell.settled).at(-1) ?? shells.last;
          if (!last) throw new Error(`no settled shell at ${degrees}°`);
          kept.push(last);
        }
        save(directory, motion.name, kept, { angles: motion.angles });
        console.log(`${appearance} ${motion.name}: ${kept.length} angles, displays ${[...new Set(kept.map((s) => s.activeDisplay))].join(', ')}`);
      }
    }
    client.send({ type: 'stopStream', streamId });
    stop();
    await sleep(500);
  }
}

try {
  await main();
} finally {
  await cleanup();
}
process.exit(0);
