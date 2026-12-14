// Turns a recorded shell's WebP picture into the PNG a host sends (8-bit RGBA, see `png.ts`), in
// the worker of `shellConvert.worker.ts` or, in a browser without one that can draw, on the page.

import { encodePng } from './png.ts';

/** A canvas the picture can be drawn on and read back from. */
type Canvas = OffscreenCanvas | HTMLCanvasElement;

function canvas(width: number, height: number): Canvas {
  if (typeof OffscreenCanvas === 'function') return new OffscreenCanvas(width, height);
  const element = document.createElement('canvas');
  element.width = width;
  element.height = height;
  return element;
}

export async function webpToPng(webp: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
  const bitmap = await createImageBitmap(new Blob([webp], { type: 'image/webp' }), {
    premultiplyAlpha: 'none',
    colorSpaceConversion: 'none',
  });
  try {
    const { width, height } = bitmap;
    const surface = canvas(width, height);
    const context = surface.getContext('2d', { willReadFrequently: true }) as
      OffscreenCanvasRenderingContext2D | CanvasRenderingContext2D | null;
    if (!context) throw new Error('This browser cannot read a picture back.');
    context.drawImage(bitmap, 0, 0);
    const { data } = context.getImageData(0, 0, width, height);
    return await encodePng(width, height, data);
  } finally {
    bitmap.close();
  }
}

/** A request to the worker: the pictures to turn into PNG, in order. */
export interface ConvertRequest {
  images: Array<Uint8Array<ArrayBuffer>>;
}

/** The worker's replies: one PNG at a time, then the end, or what went wrong. */
export type ConvertReply =
  | { index: number; png: Uint8Array<ArrayBuffer> }
  | { done: true }
  | { error: string };
