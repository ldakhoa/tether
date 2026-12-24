import { HubRefusal, segment } from './hubRequest.ts';
import type { FleetView } from './dashboard.ts';

export type Preview = { host: string; device: string; label: string; trigger: HTMLElement };

export function previewAvailable(groups: FleetView['groups'], source: Pick<Preview, 'host' | 'device'>) {
  return groups.some(group => group.entries.some(({ preview }) =>
    preview?.host === source.host && preview.device === source.device));
}

export async function readPreview(host: string, device: string, signal: AbortSignal) {
  const path = '/api/hosts/' + segment(host) + '/devices/' + segment(device) + '/preview';
  const response = await fetch(path, { signal, redirect: 'error', mode: 'same-origin', cache: 'no-store' });
  if (!response.ok) {
    const reply = await response.json().catch(() => null);
    throw new HubRefusal(response.status, reply?.error ? reply : {
      error: response.status === 409 ? 'No preview available right now.' : undefined,
    });
  }
  const image = await response.blob();
  signal.throwIfAborted();
  if (image.type !== 'image/jpeg' || !image.size || image.size > 65536) throw Error('The device returned an invalid picture.');
  return image;
}
