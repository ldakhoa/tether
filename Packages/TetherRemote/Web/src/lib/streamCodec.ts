import type { VideoCodec } from '../types.ts';

export const MJPEG_PROTOCOL_VERSION = 5;
const STORAGE_KEY = 'tether.remote.streamCodec';

export type StreamCodecPreference = 'auto' | 'h264' | 'mjpeg';

export const forceSoftware = import.meta.env?.DEV && new URLSearchParams(location.search).get('decoder') === 'wasm';

function isPreference(value: string | null): value is StreamCodecPreference {
  return value === 'auto' || value === 'h264' || value === 'mjpeg';
}

export function readStreamCodec(): StreamCodecPreference {
  const requested = new URLSearchParams(location.search).get('codec');
  if (isPreference(requested)) return requested;
  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (isPreference(saved)) return saved;
  } catch {
    // Preferences still work for this page when storage is unavailable.
  }
  return 'auto';
}

export function saveStreamCodec(preference: StreamCodecPreference): void {
  try {
    localStorage.setItem(STORAGE_KEY, preference);
  } catch {
    // Preferences still work for this page when storage is unavailable.
  }
  const url = new URL(location.href);
  if (url.searchParams.has('codec')) {
    url.searchParams.delete('codec');
    history.replaceState(history.state, '', url);
  }
}

export function hasWebCodecs(): boolean {
  return typeof globalThis.VideoDecoder === 'function'
    && typeof globalThis.EncodedVideoChunk === 'function';
}

export function hasSoftwareH264(): boolean {
  return typeof globalThis.Worker === 'function' && typeof globalThis.WebAssembly === 'object'
    && typeof globalThis.ImageData === 'function' && typeof globalThis.createImageBitmap === 'function';
}

export function streamCodecs(preference: StreamCodecPreference, version: number): VideoCodec[] {
  const codecs: VideoCodec[] = [];
  if (preference !== 'mjpeg' && ((!forceSoftware && hasWebCodecs()) || hasSoftwareH264())) codecs.push('h264');
  if (preference !== 'h264' && version >= MJPEG_PROTOCOL_VERSION) codecs.push('mjpeg');
  return codecs;
}

/**
 * The canvas colour space for pictures with these colour primaries: Display P3 for the
 * Display P3 primaries ("smpte432", which TypeScript's DOM types do not list yet), sRGB
 * otherwise. The host sends BT.709 primaries for sRGB displays.
 */
export function pictureColorSpace(primaries: string | null | undefined): PredefinedColorSpace {
  return primaries === 'smpte432' ? 'display-p3' : 'srgb';
}

export interface DecodedPicture {
  source: VideoFrame | ImageBitmap | HTMLImageElement;
  width: number;
  height: number;
  /** The colour space of the picture's pixels; sRGB when not given. */
  colorSpace?: PredefinedColorSpace;
  close: () => void;
}

export function bitmapPicture(bitmap: ImageBitmap): DecodedPicture {
  return { source: bitmap, width: bitmap.width, height: bitmap.height, close: () => bitmap.close() };
}

export async function decodeJpeg(data: Uint8Array<ArrayBuffer>, signal: AbortSignal): Promise<DecodedPicture> {
  const blob = new Blob([data], { type: 'image/jpeg' });
  if (typeof globalThis.createImageBitmap === 'function') {
    return bitmapPicture(await createImageBitmap(blob));
  }

  const image = new Image();
  const url = URL.createObjectURL(blob);
  const close = () => image.removeAttribute('src');
  let abort: (() => void) | undefined;
  try {
    await new Promise<void>((resolve, reject) => {
      abort = () => {
        close();
        reject(signal.reason);
      };
      image.onload = () => resolve();
      image.onerror = () => reject(new Error('The JPEG image could not be decoded.'));
      signal.addEventListener('abort', abort, { once: true });
      image.src = url;
    });
    return { source: image, width: image.naturalWidth, height: image.naturalHeight, close };
  } catch (error) {
    close();
    throw error;
  } finally {
    image.onload = image.onerror = null;
    if (abort) signal.removeEventListener('abort', abort);
    URL.revokeObjectURL(url);
  }
}
