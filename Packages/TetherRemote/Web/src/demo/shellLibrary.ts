// Loads the demo's recorded iPhone Duo shells (`shells/duo.bin`, see `shellPack.ts`) for its 3D
// Duo: one file from the demo's own folder, its pictures turned into PNG in a worker. The demo
// asks for it only once the page has shown its first picture (see `DemoHost`), and until it is
// ready the page draws the Duo in its 2D frame.

import { DuoShellAnimator, type ShellLibrary } from './duoShells.ts';
import type { DuoShells } from './host.ts';
import { webpToPng, type ConvertReply, type ConvertRequest } from './shellConvert.ts';
import { parseShellPack, type ShellPack } from './shellPack.ts';

/** The file of recorded shells, beside the demo's other files once built. */
export const SHELLS_URL = new URL('./shells/duo.bin', import.meta.url);

/** How many workers share the conversion: it takes most of the time before the 3D Duo shows. */
function convertWorkers(): number {
  const cores = typeof navigator === 'object' ? navigator.hardwareConcurrency || 2 : 2;
  return Math.max(1, Math.min(4, cores - 1));
}

/** Turns `images` into PNG in one worker, each PNG going to `pngs` at its index. */
function convertSlice(images: Array<Uint8Array<ArrayBuffer>>, indices: number[], pngs: Array<Uint8Array<ArrayBuffer>>): Promise<void> {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL('./shellConvert.worker.ts', import.meta.url), { type: 'module' });
    worker.onmessage = ({ data }: MessageEvent<ConvertReply>) => {
      if ('index' in data) {
        pngs[indices[data.index]] = data.png;
        return;
      }
      worker.terminate();
      if ('error' in data) reject(new Error(data.error));
      else resolve();
    };
    worker.onerror = (event) => {
      worker.terminate();
      reject(new Error(event.message || 'The worker that reads the shells stopped.'));
    };
    const request: ConvertRequest = { images: indices.map((index) => images[index]) };
    worker.postMessage(request);
  });
}

/** Turns the pictures into PNG in a few workers at once, each taking every n-th picture. */
async function convertInWorker(images: Array<Uint8Array<ArrayBuffer>>): Promise<Array<Uint8Array<ArrayBuffer>>> {
  const pngs = new Array<Uint8Array<ArrayBuffer>>(images.length);
  const count = convertWorkers();
  const slices = Array.from({ length: count }, (_, worker) =>
    images.map((_, index) => index).filter((index) => index % count === worker));
  await Promise.all(slices.filter((slice) => slice.length > 0).map((slice) => convertSlice(images, slice, pngs)));
  return pngs;
}

async function convertHere(images: Array<Uint8Array<ArrayBuffer>>): Promise<Array<Uint8Array<ArrayBuffer>>> {
  const pngs: Array<Uint8Array<ArrayBuffer>> = [];
  for (const image of images) {
    pngs.push(await webpToPng(image));
    // One picture at a time, leaving the page room between them.
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  return pngs;
}

/** Fetches and reads the recorded shells; rejects where the browser cannot read them. */
export async function loadShellLibrary(url: URL | string = SHELLS_URL): Promise<ShellLibrary> {
  if (typeof createImageBitmap !== 'function') throw new Error('This browser cannot read the recorded shells.');
  const response = await fetch(url);
  if (!response.ok) throw new Error(`The recorded shells did not load (${response.status}).`);
  const pack: ShellPack = await parseShellPack(new Uint8Array(await response.arrayBuffer()));
  const images = pack.frames.map((_, index) => pack.image(index));
  let pngs: Array<Uint8Array<ArrayBuffer>>;
  try {
    if (typeof Worker !== 'function' || typeof OffscreenCanvas !== 'function') throw new Error('no worker that draws');
    pngs = await convertInWorker(images);
  } catch {
    pngs = await convertHere(images);
  }
  return { pack, png: (frame) => pngs[frame] };
}

/** The recorded shells and what plays them, for the demo host (`HostOptions.shells`). */
export async function loadDuoShells(url: URL | string = SHELLS_URL): Promise<DuoShells> {
  const library = await loadShellLibrary(url);
  return { library, animate: (options) => new DuoShellAnimator({ ...options, library }) };
}
