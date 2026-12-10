import type { Device } from '../types.ts';
import type { Connection } from './connection.ts';

export const MAX_MEDIA_BYTES = 25 * 1024 * 1024;
const CHUNK_BYTES = 256 * 1024;
const MEDIA_EXTENSIONS = new Set([
  'png', 'jpg', 'jpeg', 'heic', 'heif', 'tif', 'tiff', 'gif', 'bmp', 'webp', 'mov', 'mp4', 'm4v',
]);
const APP_EXTENSIONS = new Set(['app', 'ipa', 'apk']);
/** What the Import Media… file chooser offers. */
export const MEDIA_ACCEPT = [...MEDIA_EXTENSIONS].map((extension) => `.${extension}`).join(',');

/** Whether the page lets photos and videos be dropped on this device: an iPhone or iPad simulator or an Android emulator. */
export function acceptsMedia(device: Pick<Device, 'kind' | 'platform'>) {
  return (device.kind === 'simulator' && (device.platform === 'ios' || device.platform === 'ipadOs'))
    || (device.kind === 'emulator' && device.platform === 'android');
}

export function classifyDrop(name: string): { kind: 'media'; fileExtension: string } | { kind: 'app' | 'unsupported' } {
  const extension = /\.([^./]+)\/?$/.exec(name)?.[1]?.toLowerCase() ?? '';
  if (APP_EXTENSIONS.has(extension)) return { kind: 'app' };
  if (MEDIA_EXTENSIONS.has(extension)) return { kind: 'media', fileExtension: extension };
  return { kind: 'unsupported' };
}

export async function uploadMedia(
  connection: Pick<Connection, 'request'>,
  deviceId: string,
  file: File,
  fileExtension: string,
  onProgress: (percent: number) => void,
  signal: AbortSignal,
) {
  for (let offset = 0; offset < file.size;) {
    const data = new Uint8Array(await file.slice(offset, offset + CHUNK_BYTES).arrayBuffer());
    signal.throwIfAborted();
    const reply = await connection.request((requestId) => ({
      type: 'mediaUploadChunk', requestId, deviceId, fileExtension, offset, totalBytes: file.size, data,
    }));
    if (reply.type === 'failed') throw new Error(reply.message);
    if (reply.type !== 'done') throw new Error('Tether sent an unexpected media upload reply.');
    offset += data.length;
    signal.throwIfAborted();
    onProgress(Math.floor(offset * 100 / file.size));
  }
}
