// Packs the iPhone Duo shells `record-duo-shells.ts` recorded into the file the demo build plays
// them from, `src/demo/shells/duo.bin` (see "The demo build" in README.md):
//
//   node Packages/TetherRemote/Web/scripts/pack-duo-shells.ts <library>
//
// A shell at rest depends only on the hinge's angle and the display in use, so most of the demo's
// motion is drawn from shells at rest a few degrees apart (the tables). Only while the body turns
// from one display to the other does a shell depend on more than the angle, and for those moments
// the pack keeps the recorded shells of each turn (the turns), as long as they differ from the
// tables: every one while the body turns fast, every other one after. The tables' pictures are
// made as sharp as the host's moving shells, except at the postures' angles, where the Duo is
// most often seen at rest. The pictures are lossless WebP, a fraction of the PNG the host sends;
// the demo turns them back into PNG as it loads them. The meshes are whole numbers in fixed
// steps, each the difference from the one before, which compress to little.
//
// The host draws the same shells in the light and the dark appearance, so one pack serves both:
// it is made from the light recording, and a dark one, if there is one, is checked against it.
//
// The file: "TDS1", the length of what follows compressed (32 bits, little-endian), then compressed
// with zlib's deflate: the length of the header (32 bits, little-endian), the header (JSON,
// described by `ShellPackHeader` in `src/demo/shellPack.ts`), padding to an even offset and the
// numbers (16-bit, little-endian); after that the pictures one after the other. Compressed in the
// file, it weighs the same from any server, which may not compress a file of this kind.
//
// Options: `--out <folder>` (default `src/demo/shells`), `--cover-step 2` and `--inner-step 4`
// (degrees between the tables' shells), `--turn-full-ms 300` and `--turn-every 2` (a turn keeps
// every shell for that long, then every nth), `--tolerance 3` (how close, in points, a turn's shell
// must come to the tables for the turn to end; shells drawn at different sharpness differ by
// about 2 points), `--appearance light` (the recording to pack).

import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { brotliCompressSync, constants, deflateSync } from 'node:zlib';

const here = dirname(fileURLToPath(import.meta.url));
const web = resolve(here, '..');
const args = process.argv.slice(2);
function option(name: string, fallback: string): string {
  const index = args.indexOf(`--${name}`);
  return index >= 0 ? args[index + 1] : fallback;
}
const library = args.find((arg, index) => !arg.startsWith('--') && !args[index - 1]?.startsWith('--'));
if (!library) {
  console.error('usage: node scripts/pack-duo-shells.ts <library> [--out src/demo/shells] [--cover-step 2] [--inner-step 4] [--turn-full-ms 300] [--turn-every 2] [--tolerance 3] [--appearance light]');
  process.exit(2);
}
const out = resolve(option('out', join(web, 'src/demo/shells')));
const coverStep = Number(option('cover-step', '2'));
const innerStep = Number(option('inner-step', '4'));
const turnFullMs = Number(option('turn-full-ms', '300'));
const turnEvery = Number(option('turn-every', '2'));
const tolerance = Number(option('tolerance', '3'));
const packed = option('appearance', 'light');
/** The postures' angles: their shells at rest keep the sharpness the host gives them. */
const POSTURE_ANGLES = new Set([0, 130, 180]);
const cwebp = ['/opt/homebrew/bin/cwebp', '/usr/local/bin/cwebp'].find(existsSync) ?? 'cwebp';

type Display = 'cover' | 'inner';

interface Mesh {
  xs: number[]; ys: number[];
  screenColStart: number; screenColEnd: number; screenRowStart: number; screenRowEnd: number;
  screenX: number; screenY: number; screenWidth: number; screenHeight: number;
  points: number[]; depths: number[]; outline: number[];
  displayWidth: number; displayHeight: number;
}
interface Button { button: string; outline: number[]; centreX: number; centreY: number; depth: number }
interface Shell {
  activeDisplay: Display; previewingOpening: boolean; hingeAngle: number; settled: boolean;
  viewWidth: number; viewHeight: number;
  shellX: number; shellY: number; shellWidth: number; shellHeight: number;
  screen: Mesh | null; outgoing: Mesh | null; buttons: Button[];
  atUs: number; file: string;
}
interface Recording { motion: string; angles?: number[]; shells: Shell[] }

/** The turns the pack keeps: each starts a fold and ends on the other display. */
const TURNS: Array<{ name: string; from: Display; to: Display }> = [
  { name: 'closed-open', from: 'cover', to: 'inner' },
  { name: 'closed-halfOpen', from: 'cover', to: 'inner' },
  { name: 'open-closed', from: 'inner', to: 'cover' },
  { name: 'halfOpen-closed', from: 'inner', to: 'cover' },
  { name: 'inner-cover', from: 'inner', to: 'cover' },
];

// MARK: Numbers

/** Every mesh number, quantized, as the difference from the one before of the same component. */
class Numbers {
  values: number[] = [];

  /** Adds `list` in steps of 1/`quantum`; `stride` components are interleaved (2 for x, y). */
  add(list: readonly number[], quantum: number, stride = 1): [number, number, number, number] {
    const offset = this.values.length;
    const previous = new Array<number>(stride).fill(0);
    list.forEach((value, index) => {
      const component = index % stride;
      const whole = Math.round(value * quantum);
      const difference = whole - previous[component];
      if (difference < -32768 || difference > 32767) throw new Error(`a mesh number is out of range: ${value}`);
      this.values.push(difference);
      previous[component] = whole;
    });
    return [offset, list.length, quantum, stride];
  }

  bytes(): Uint8Array {
    const array = new Int16Array(this.values);
    return new Uint8Array(array.buffer);
  }
}

const round = (value: number, places = 3) => Math.round(value * 10 ** places) / 10 ** places;

function packMesh(numbers: Numbers, mesh: Mesh | null): object | null {
  if (!mesh) return null;
  return {
    xs: numbers.add(mesh.xs, 16),
    ys: numbers.add(mesh.ys, 16),
    points: numbers.add(mesh.points, 16, 2),
    depths: numbers.add(mesh.depths, 4096),
    outline: numbers.add(mesh.outline, 8192, 2),
    cells: [mesh.screenColStart, mesh.screenColEnd, mesh.screenRowStart, mesh.screenRowEnd],
    screen: [round(mesh.screenX), round(mesh.screenY), round(mesh.screenWidth), round(mesh.screenHeight)],
    display: [mesh.displayWidth, mesh.displayHeight],
  };
}

// MARK: Comparing shells

/** The shell's rectangle and screen points, for comparing one shell with another. */
function shape(shell: Shell): number[] {
  return [shell.shellX, shell.shellY, shell.shellWidth, shell.shellHeight, ...(shell.screen?.points ?? [])];
}

/** The tables' shell at an angle, between the two nearest shells at rest. */
function tableShape(table: Map<number, Shell>, angle: number): number[] | null {
  const angles = [...table.keys()].sort((a, b) => a - b);
  let below = angles[0];
  let above = angles.at(-1)!;
  for (const each of angles) {
    if (each <= angle) below = each;
    if (each >= angle) { above = each; break; }
  }
  const a = shape(table.get(below)!);
  const b = shape(table.get(above)!);
  if (a.length !== b.length) return null;
  const t = above === below ? 0 : (angle - below) / (above - below);
  return a.map((value, index) => value + (b[index] - value) * t);
}

/**
 * How far, in points, a turn's shell is from the tables' shell at its angle. A moving shell's mesh
 * is coarser than one at rest; then only the shells' rectangles are compared.
 */
function distance(shell: Shell, table: Map<number, Shell>): number {
  const expected = tableShape(table, shell.hingeAngle);
  let actual = shape(shell);
  if (!expected) return Number.POSITIVE_INFINITY;
  if (expected.length !== actual.length) actual = actual.slice(0, 4);
  return Math.max(...actual.map((value, index) => Math.abs(value - expected[index])));
}

/** The framing spring of the host (`Foldable3DSpring.zoom`), from 0 toward 1, after `steps`. */
function zoomAfter(steps: number): number {
  let value = 0;
  let velocity = 0;
  const dt = 1 / 60;
  const omega = 2 / 0.22;
  for (let step = 0; step < steps; step += 1) {
    if (Math.abs(value - 1) < 0.001 && velocity === 0) { value = 1; break; }
    const x = omega * dt;
    const e = 1 / (1 + x + 0.48 * x * x + 0.235 * x * x * x);
    const change = value - 1;
    const temp = (velocity + omega * change) * dt;
    velocity = (velocity - omega * temp) * e;
    let next = 1 + (change + temp) * e;
    if ((1 > value) === (next > 1)) { next = 1; velocity = 0; }
    if (Math.abs(next - 1) < 0.001 && Math.abs(velocity) < 0.01) { next = 1; velocity = 0; }
    value = next;
  }
  return value;
}

// MARK: Packing

function read(directory: string, motion: string): Recording {
  return JSON.parse(readFileSync(join(directory, `${motion}.json`), 'utf8')) as Recording;
}

/** The PNG's size in pixels. */
function pngSize(file: string): { width: number; height: number } {
  const bytes = readFileSync(file);
  return { width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20) };
}

/** The picture as lossless WebP, scaled to `width` pixels across when given. */
function webp(png: string, scratch: string, width?: number): Uint8Array {
  const target = join(scratch, 'shell.webp');
  const resize = width ? ['-resize', String(width), '0'] : [];
  execFileSync(cwebp, ['-quiet', '-lossless', '-z', '9', '-metadata', 'none', ...resize, png, '-o', target]);
  return readFileSync(target);
}

function pack(appearance: string): void {
  const directory = join(resolve(library!), 'shells', appearance);
  // The sharpness of the host's moving shells, in pixels per point: the tables' pictures get it.
  const densities: number[] = [];
  for (const turn of TURNS) {
    if (!existsSync(join(directory, `${turn.name}.json`))) continue;
    for (const shell of read(directory, turn.name).shells) {
      if (!shell.settled) densities.push(pngSize(join(directory, shell.file)).width / shell.shellWidth);
    }
  }
  densities.sort((a, b) => a - b);
  const motionDensity = densities[Math.floor(densities.length / 2)] ?? 0;
  const scratch = mkdtempSync(join(tmpdir(), 'tether-duo-pack-'));
  const numbers = new Numbers();
  const images: Uint8Array[] = [];
  let imageBytes = 0;
  const frames: object[] = [];
  const frameOf = new Map<string, number>();

  const addFrame = (shell: Shell, sharp = true): number => {
    const key = shell.file;
    const known = frameOf.get(key);
    if (known !== undefined) return known;
    const file = join(directory, shell.file);
    const width = pngSize(file).width;
    const wanted = Math.round(shell.shellWidth * motionDensity);
    const image = webp(file, scratch, !sharp && motionDensity > 0 && wanted < width ? wanted : undefined);
    const index = frames.length;
    frames.push({
      display: shell.activeDisplay,
      preview: shell.previewingOpening,
      hinge: round(shell.hingeAngle, 2),
      rect: [round(shell.shellX), round(shell.shellY), round(shell.shellWidth), round(shell.shellHeight)],
      image: [imageBytes, image.length],
      screen: packMesh(numbers, shell.screen),
      outgoing: packMesh(numbers, shell.outgoing),
      buttons: shell.buttons.map((button) => ({
        button: button.button,
        outline: button.outline.map((value) => round(value, 2)),
        centre: [round(button.centreX, 2), round(button.centreY, 2)],
        depth: round(button.depth, 4),
      })),
    });
    images.push(image);
    imageBytes += image.length;
    frameOf.set(key, index);
    return index;
  };

  // The tables: the shells at rest, a few degrees apart, and at each posture's angle.
  const recordedTables: Record<Display, Map<number, Shell>> = { cover: new Map(), inner: new Map() };
  for (const display of ['cover', 'inner'] as const) {
    const recording = read(directory, display);
    recording.shells.forEach((shell, index) => recordedTables[display].set(recording.angles![index], shell));
  }
  const keep: Record<Display, (angle: number) => boolean> = {
    cover: (angle) => angle % coverStep === 0 || angle === 38,
    inner: (angle) => (180 - angle) % innerStep === 0 || angle === 130 || angle === 22,
  };
  const tables: Record<Display, Array<[number, number]>> = { cover: [], inner: [] };
  for (const display of ['cover', 'inner'] as const) {
    for (const [angle, shell] of [...recordedTables[display]].sort((a, b) => a[0] - b[0])) {
      if (keep[display](angle)) tables[display].push([angle, addFrame(shell, POSTURE_ANGLES.has(angle))]);
    }
  }

  // The turns: from the fold's start until the shells match the tables again.
  const turns: object[] = [];
  for (const turn of TURNS) {
    if (!existsSync(join(directory, `${turn.name}.json`))) {
      console.warn(`${appearance}: no ${turn.name} recorded, skipped`);
      continue;
    }
    const { shells } = read(directory, turn.name);
    const switchIndex = shells.findIndex((shell) => shell.activeDisplay === turn.to);
    if (switchIndex < 0) throw new Error(`${appearance} ${turn.name}: the display never changes`);
    let end = shells.length;
    for (let index = shells.length - 1; index >= switchIndex; index -= 1) {
      if (distance(shells[index], recordedTables[turn.to]) >= tolerance) break;
      end = index;
    }
    const switchUs = shells[switchIndex].atUs;
    const kept: object[] = [];
    for (let index = 0; index < end; index += 1) {
      const shell = shells[index];
      const late = shell.atUs / 1000 > turnFullMs;
      if (late && index % turnEvery !== 0 && index !== end - 1) continue;
      const after = shell.activeDisplay === turn.to;
      const steps = after ? Math.round((shell.atUs - switchUs) / (1e6 / 60)) + 1 : 0;
      kept.push({ frame: addFrame(shell), atMs: round(shell.atUs / 1000, 1), zoom: after ? round(zoomAfter(steps), 4) : 0 });
    }
    turns.push({
      name: turn.name, from: turn.from, to: turn.to,
      startHinge: round(shells[0].hingeAngle, 2), endHinge: round(shells[end - 1].hingeAngle, 2),
      target: round(shells.at(-1)!.hingeAngle),
      frames: kept,
    });
    console.log(`${appearance} ${turn.name}: ${kept.length} of ${shells.length} shells, ${shells[end - 1].atUs / 1000} ms, ends at ${round(shells[end - 1].hingeAngle, 1)}°`);
  }

  const first = read(directory, 'cover').shells[0];
  const header = {
    version: 1,
    appearance,
    view: [first.viewWidth, first.viewHeight],
    /** How many 16-bit numbers follow the header, before the pictures. */
    numbers: numbers.values.length,
    frames,
    tables,
    turns,
  };
  const headerBytes = new TextEncoder().encode(JSON.stringify(header));
  const numberBytes = numbers.bytes();
  const pad = (4 + headerBytes.length) % 2;
  const meta = new Uint8Array(4 + headerBytes.length + pad + numberBytes.length);
  new DataView(meta.buffer).setUint32(0, headerBytes.length, true);
  meta.set(headerBytes, 4);
  meta.set(numberBytes, 4 + headerBytes.length + pad);
  const compressed = deflateSync(meta, { level: 9 });
  const file = new Uint8Array(8 + compressed.length + imageBytes);
  file.set(new TextEncoder().encode('TDS1'), 0);
  new DataView(file.buffer).setUint32(4, compressed.length, true);
  file.set(compressed, 8);
  let offset = 8 + compressed.length;
  for (const image of images) {
    file.set(image, offset);
    offset += image.length;
  }
  if (offset !== file.length) throw new Error('the pack is not the size it should be');
  mkdirSync(out, { recursive: true });
  const target = join(out, 'duo.bin');
  writeFileSync(target, file);
  rmSync(scratch, { recursive: true, force: true });
  const brotli = brotliCompressSync(file, { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } }).length;
  const kb = (bytes: number) => `${(bytes / 1024).toFixed(1)} KB`;
  console.log(`${appearance}: ${frames.length} shells; header ${kb(headerBytes.length)} and meshes ${kb(numberBytes.length)}, ${kb(compressed.length)} compressed; pictures ${kb(imageBytes)}; ${kb(file.length)} in all (${kb(brotli)} with Brotli)`);
}

/** Whether the other appearances' shells at rest are those of the one packed. */
function checkAppearances(): void {
  const root = join(resolve(library!), 'shells');
  for (const other of readdirSync(root)) {
    if (other === packed) continue;
    for (const display of ['cover', 'inner']) {
      const ours = read(join(root, packed), display).shells;
      const theirs = read(join(root, other), display).shells;
      const differ = ours.some((shell, index) => !theirs[index]
        || !readFileSync(join(root, packed, shell.file)).equals(readFileSync(join(root, other, theirs[index].file))));
      if (differ) {
        console.error(`The ${other} shells differ from the ${packed} ones: the demo would need a pack for each appearance.`);
        process.exit(1);
      }
    }
    console.log(`${other}: the same shells at rest as ${packed}`);
  }
}

checkAppearances();
pack(packed);
