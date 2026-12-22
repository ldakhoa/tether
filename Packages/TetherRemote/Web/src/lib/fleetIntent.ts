import type { Device } from '../types.ts';

/** A build link may describe a free device before the tester has asked to control it.
 * A restored selection, another device and an unopened tile are never installation targets. */
export function buildSelection(visible: Device | null, idle: boolean, linked: string | null, preview: boolean) {
  const match = visible?.id === linked ? visible : null;
  const unopened = idle || (preview && match) ? visible : null;
  const selectedDevice = unopened ? null : visible;
  const reviewDevice = preview || selectedDevice ? match : null;
  return { unopened, selectedDevice, reviewDevice };
}

export type QAReview = {
  revision: string; hostName: string; deviceName: string;
  boot: boolean; canClean: boolean; installed: boolean;
};

/** Names are part of the hub's revision. The daemon may have a different name for the Mac. */
export function isQAReview(value: unknown, device: Device): value is QAReview {
  if (!value || typeof value !== 'object') return false;
  const info = value as Partial<QAReview>;
  return typeof info.revision === 'string' && !!info.revision.trim()
    && typeof info.hostName === 'string' && !!info.hostName.trim()
    && info.deviceName === device.name && !!device.name.trim()
    && typeof info.boot === 'boolean' && typeof info.installed === 'boolean' && typeof info.canClean === 'boolean';
}

// These calls use the signed-in hub session, never the paired Mac's credentials.
export async function hostAction(kind: 'capture' | 'qa', fields: object, signal: AbortSignal) {
  const host = /^\/h\/([^/]+)\/$/.exec(location.pathname)?.[1];
  if (!host) throw new Error('No Fleet host');
  for (let attempt = 0; ; attempt++) {
    signal.throwIfAborted();
    const response = await fetch('/api/hosts/' + host + '/' + kind, {
      method: 'POST', credentials: 'same-origin', mode: 'same-origin', redirect: 'error',
      cache: 'no-store', referrerPolicy: 'origin', signal,
      headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(fields),
    });
    if (response.status === 200) {
      const result = await response.json();
      signal.throwIfAborted();
      return result;
    }
    if (response.status !== 425 || attempt >= 5) throw new Error('Fleet request refused');
    await new Promise(resolve => setTimeout(resolve, 400));
  }
}

export async function verifyDownload(file: Blob, expected: string) {
  const digest = await crypto.subtle.digest('SHA-256', await file.arrayBuffer());
  const hex = Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('');
  if (hex !== expected) throw new Error('Build changed');
}
