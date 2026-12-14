// Reads the file of recorded iPhone Duo shells the demo plays its 3D Duo from (`shells/duo.bin`,
// written by `scripts/pack-duo-shells.ts` from shells a real host rendered; see "The demo build" in
// README.md): the shells' meshes and places, and their pictures as WebP.

import type { FoldableButtonRegion, FoldableScreenMesh } from '../lib/foldable3d.ts';
import type { HardwareButton } from '../types.ts';

export type Display = 'cover' | 'inner';

/** Where a list of numbers is in the pack: offset, count, steps per unit, interleaved components. */
type Packed = [number, number, number, number];

interface PackedMesh {
  xs: Packed;
  ys: Packed;
  points: Packed;
  depths: Packed;
  outline: Packed;
  cells: [number, number, number, number];
  screen: [number, number, number, number];
  display: [number, number];
}

interface PackedFrame {
  display: Display;
  preview: boolean;
  hinge: number;
  rect: [number, number, number, number];
  image: [number, number];
  screen: PackedMesh | null;
  outgoing: PackedMesh | null;
  buttons: Array<{ button: HardwareButton; outline: number[]; centre: [number, number]; depth: number }>;
}

/** The header of a pack, as `pack-duo-shells.ts` writes it. */
export interface ShellPackHeader {
  version: 1;
  /** The stage size the shells were recorded for, in points. */
  view: [number, number];
  /** How many 16-bit numbers follow the header. */
  numbers: number;
  frames: PackedFrame[];
  /** The shells at rest of each display: [angle, frame], by angle. */
  tables: Record<Display, Array<[number, number]>>;
  turns: Array<{
    name: string;
    from: Display;
    to: Display;
    startHinge: number;
    endHinge: number;
    target: number;
    frames: Array<{ frame: number; atMs: number; zoom: number }>;
  }>;
}

/** One recorded shell, with its places in the recorded stage. */
export interface ShellFrame {
  display: Display;
  previewingOpening: boolean;
  hingeAngle: number;
  shellX: number;
  shellY: number;
  shellWidth: number;
  shellHeight: number;
  screen: FoldableScreenMesh | null;
  outgoing: FoldableScreenMesh | null;
  buttons: FoldableButtonRegion[];
}

/** The shells of one turn from a display to the other, from the start of the fold. */
export interface ShellTurn {
  name: string;
  from: Display;
  to: Display;
  /** The hinge's angle at the fold's start, at the turn's last shell, and asked for. */
  startHinge: number;
  endHinge: number;
  target: number;
  /**
   * Each shell, when it shows after the fold began, and how far the framing has gone from the
   * display the fold left to the other one (0 until the body shows the other display).
   */
  frames: Array<{ frame: number; atMs: number; zoom: number }>;
}

export interface ShellPack {
  view: { width: number; height: number };
  frames: ShellFrame[];
  tables: Record<Display, Array<{ angle: number; frame: number }>>;
  turns: ShellTurn[];
  /** The WebP picture of a frame. */
  image(frame: number): Uint8Array<ArrayBuffer>;
}

const MAGIC = 'TDS1';

function unpack(numbers: Int16Array, [offset, count, quantum, stride]: Packed): number[] {
  const values = new Array<number>(count);
  const running = new Array<number>(stride).fill(0);
  for (let index = 0; index < count; index += 1) {
    const component = index % stride;
    running[component] += numbers[offset + index];
    values[index] = running[component] / quantum;
  }
  return values;
}

function mesh(numbers: Int16Array, packed: PackedMesh | null): FoldableScreenMesh | null {
  if (!packed) return null;
  const [screenColStart, screenColEnd, screenRowStart, screenRowEnd] = packed.cells;
  const [screenX, screenY, screenWidth, screenHeight] = packed.screen;
  return {
    xs: unpack(numbers, packed.xs),
    ys: unpack(numbers, packed.ys),
    screenColStart, screenColEnd, screenRowStart, screenRowEnd,
    screenX, screenY, screenWidth, screenHeight,
    points: unpack(numbers, packed.points),
    depths: unpack(numbers, packed.depths),
    outline: unpack(numbers, packed.outline),
    displayWidth: packed.display[0],
    displayHeight: packed.display[1],
  };
}

/** Undoes zlib's deflate. */
async function inflate(bytes: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
  const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('deflate'));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

/** Reads a pack; rejects a file that is not one. */
export async function parseShellPack(bytes: Uint8Array<ArrayBuffer>): Promise<ShellPack> {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (bytes.byteLength < 8 || new TextDecoder().decode(bytes.subarray(0, 4)) !== MAGIC) {
    throw new Error('This is not a file of recorded shells.');
  }
  const compressedLength = view.getUint32(4, true);
  const meta = await inflate(bytes.slice(8, 8 + compressedLength));
  const headerLength = new DataView(meta.buffer).getUint32(0, true);
  const header = JSON.parse(new TextDecoder().decode(meta.subarray(4, 4 + headerLength))) as ShellPackHeader;
  if (header.version !== 1) throw new Error(`Recorded shells of version ${String(header.version)} are not known.`);
  const numbersOffset = 4 + headerLength + ((4 + headerLength) % 2);
  const numbers = new Int16Array(meta.buffer, numbersOffset, header.numbers);
  const imagesOffset = 8 + compressedLength;
  const frames = header.frames.map((frame): ShellFrame => ({
    display: frame.display,
    previewingOpening: frame.preview,
    hingeAngle: frame.hinge,
    shellX: frame.rect[0],
    shellY: frame.rect[1],
    shellWidth: frame.rect[2],
    shellHeight: frame.rect[3],
    screen: mesh(numbers, frame.screen),
    outgoing: mesh(numbers, frame.outgoing),
    buttons: frame.buttons.map((button) => ({
      button: button.button, outline: button.outline, centreX: button.centre[0], centreY: button.centre[1], depth: button.depth,
    })),
  }));
  const last = header.frames.at(-1);
  if (last && imagesOffset + last.image[0] + last.image[1] > bytes.byteLength) throw new Error('The file of recorded shells is cut short.');
  return {
    view: { width: header.view[0], height: header.view[1] },
    frames,
    tables: {
      cover: header.tables.cover.map(([angle, frame]) => ({ angle, frame })),
      inner: header.tables.inner.map(([angle, frame]) => ({ angle, frame })),
    },
    turns: header.turns,
    image: (frame) => {
      const [offset, length] = header.frames[frame].image;
      return bytes.slice(imagesOffset + offset, imagesOffset + offset + length);
    },
  };
}
