import { inputControl } from './flowEffects.ts';
import type { Action, CaptureScreen } from './flowCapture.ts';
import type { ElementTree, Rect, TreeElement } from '../types.ts';

export type FrameSource = (screen: CaptureScreen) => HTMLCanvasElement | null;
export interface Picture {
  width: number;
  height: number;
  status: number;
  pixels: Uint8ClampedArray;
}

export interface StepPicture {
  picture: Picture;
  from?: [number, number];
  to?: [number, number];
}

export const PICTURE_BUDGET = 16 * 1024 * 1024;
export const PICTURE_WINDOW = 300;

function changed(first: Picture, second: Picture, offset: number) {
  return Math.abs(first.pixels[offset] - second.pixels[offset])
    + Math.abs(first.pixels[offset + 1] - second.pixels[offset + 1])
    + Math.abs(first.pixels[offset + 2] - second.pixels[offset + 2]) > 90;
}

export function samePicture(first: Picture, second: Picture): boolean {
  if (first.width !== second.width || first.height !== second.height || first.status !== second.status) return false;
  let differences = 0;
  for (let offset = first.status * first.width * 4; offset < first.pixels.length; offset += 4) {
    if (changed(first, second, offset) && ++differences >= 6) return false;
  }
  return true;
}

export function canTakePicture(tree: ElementTree, [width, height]: [number, number]): boolean {
  if (tree.omitted || tree.screen.width !== width || tree.screen.height !== height
    || !(width > 0 && height > 0) || !tree.root.children.length) return false;
  const sensitive = (element: TreeElement): boolean => inputControl(element) || element.children.some(sensitive);
  return !sensitive(tree.root);
}

export function takePicture(source: FrameSource, screen: CaptureScreen, [wide, tall]: [number, number]): Picture | null {
  const canvas = source(screen);
  if (!canvas?.width || !canvas.height || !(wide > 0 && tall > 0) || Math.abs(canvas.width / canvas.height * tall / wide - 1) > 0.04) return null;
  const scale = 216 / Math.max(wide, tall);
  const width = Math.round(wide * scale);
  const height = Math.round(tall * scale);
  const status = Math.ceil(Math.min(tall * 0.12, 60) * scale);
  if (Math.min(width, height) < 32) return null;
  const small = document.createElement('canvas');
  try {
    small.width = width;
    small.height = height;
    const context = small.getContext('2d', { willReadFrequently: true });
    if (!context || context.isContextLost?.()) return null;
    context.drawImage(canvas, 0, 0, width, height);
    context.clearRect(0, 0, width, status);
    const pixels = context.getImageData(0, 0, width, height).data;
    if (!pixels.some((value, index) => index % 4 === 3 && value > 0)) return null;
    return { width, height, status, pixels };
  } catch {
    return null;
  } finally {
    small.width = 0;
  }
}

export function skipPicture(steps: readonly Action[], index: number) {
  const fling = (step?: Action) => typeof step === 'object' && 'swipe' in step && step.swipe.duration_ms < 300;
  const step = steps[index];
  return fling(step) || (typeof step === 'object' && 'tap' in step && fling(steps[index - 1]));
}

interface Difference {
  mostly: boolean;
  areas: Rect[];
}

export interface Mismatch extends Difference {
  recorded: StepPicture;
  current: Picture | null;
  ignored: { area: Rect; index: number }[];
}

function groups(cells: Uint8Array, columns: number, width: number, height: number, status: number, size: number): Rect[] {
  const areas: Rect[] = [];
  for (let start = 0; start < cells.length; start++) {
    if (!cells[start]) continue;
    let left = width, top = height, right = 0, bottom = 0;
    const pending = [start];
    cells[start] = 0;
    while (pending.length) {
      const index = pending.pop()!;
      const column = index % columns;
      const row = Math.floor(index / columns);
      left = Math.min(left, column * size);
      top = Math.min(top, row * size);
      right = Math.max(right, (column + 1) * size);
      bottom = Math.max(bottom, (row + 1) * size);
      for (let vertical = row - 1; vertical <= row + 1; vertical++) {
        for (let horizontal = Math.max(0, column - 1); horizontal <= Math.min(columns - 1, column + 1); horizontal++) {
          const next = vertical * columns + horizontal;
          if (!cells[next]) continue;
          cells[next] = 0;
          pending.push(next);
        }
      }
    }
    top = Math.max(status, top);
    areas.push({ x: left, y: top, width: Math.min(right, width) - left, height: Math.min(bottom, height) - top });
  }
  return areas;
}

export function comparePictures(recorded: Picture, current: Picture, ignored: Rect[] = []): Difference | null {
  const { width, height, status } = recorded;
  if (width !== current.width || height !== current.height || status !== current.status) return { mostly: true, areas: [] };
  const size = 5;
  const columns = Math.ceil(width / size);
  const cells = new Uint8Array(columns * Math.ceil(height / size));
  const mask = new Uint8Array(width * height);
  for (const area of ignored) {
    for (let row = area.y; row < area.y + area.height; row++) {
      const start = row * width + area.x;
      mask.fill(1, start, start + area.width);
    }
  }
  let compared = 0, differences = 0;
  for (let row = status; row < height; row++) {
    for (let column = 0; column < width; column++) {
      const pixel = row * width + column;
      if (mask[pixel]) continue;
      compared++;
      if (!changed(recorded, current, pixel * 4)) continue;
      differences++;
      cells[Math.floor(row / size) * columns + Math.floor(column / size)] = 1;
    }
  }
  if (differences > compared / 2) return { mostly: true, areas: [] };
  if (differences < 6) return null;
  return { mostly: false, areas: groups(cells, columns, width, height, status, size) };
}

export class PictureChecks {
  #exceptions = new Map<number, Difference & { picture: Picture }>();

  clear() {
    this.#exceptions.clear();
  }

  fragile(index: number) {
    return this.#exceptions.get(index)?.mostly === true;
  }

  differed(index: number) {
    return this.#exceptions.has(index);
  }

  async check(index: number, recorded: StepPicture, read: (remaining: number) => Promise<Picture | null>,
    decide: (mismatch: Mismatch) => Promise<boolean>, active: () => boolean,
    wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms))): Promise<boolean> {
    if (!active()) return false;
    if (this.fragile(index)) return true;
    const ignored: Mismatch['ignored'] = [];
    for (const [source, exception] of this.#exceptions) {
      if (source > index || exception.mostly || !samePicture(recorded.picture, exception.picture)) continue;
      for (const area of exception.areas) ignored.push({ area, index: source });
    }
    const limit = performance.now() + 3000;
    for (let attempt = 0; active(); attempt++) {
      const current = await read(Math.max(150, limit - performance.now())).catch(() => null);
      if (!active()) return false;
      const difference = current ? comparePictures(recorded.picture, current, ignored.map(item => item.area)) : { mostly: false, areas: [] };
      if (!difference) return true;
      const remaining = limit - performance.now();
      if (remaining > 0 && attempt < 6) {
        await wait(Math.min(remaining, 500));
        continue;
      }
      const proceed = await decide({ recorded, current, ignored, ...difference });
      if (!proceed || !active()) return false;
      if (current) {
        const previous = this.#exceptions.get(index)?.areas ?? [];
        this.#exceptions.set(index, { picture: recorded.picture, mostly: difference.mostly,
          areas: difference.mostly ? [] : [...previous, ...difference.areas] });
      }
      return true;
    }
    return false;
  }
}
