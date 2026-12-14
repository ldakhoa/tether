import type { Device } from '../types.ts';
import { MAX_APP_BYTES, appExtension } from './appUpload.ts';

export interface FleetBuild {
  id: number;
  app_id?: number;
  bundle_id?: string | null;
  process_name?: string | null;
  name: string;
  platform: 'ios' | 'android';
  version_name?: string | null;
  build_number?: string | null;
  version_label?: string | null;
  status_label: string | null;
}

export class FleetRequestError extends Error {
  readonly status: number;

  constructor(status: number, reason: string) {
    super(reason);
    this.status = status;
  }
}

export async function fleetRequest(path: string, signal: AbortSignal, body?: FormData): Promise<Response> {
  signal.throwIfAborted();
  const response = await fetch(`/api/v1/${path}`, {
    method: body ? 'POST' : 'GET', body, signal, credentials: 'same-origin', mode: 'same-origin',
    redirect: 'error', referrerPolicy: 'origin', cache: 'no-store',
  });
  if (!response.ok) {
    const reason = await response.json().then((value) => value?.error, () => null);
    throw new FleetRequestError(response.status,
      typeof reason === 'string' && reason ? reason : `The fleet returned HTTP ${response.status}.`);
  }
  return response;
}

export async function readBuild(id: number, signal: AbortSignal): Promise<FleetBuild> {
  const response = await fleetRequest(`builds/${id}`, signal);
  const build = await response.json();
  if (build?.id !== id || typeof build.name !== 'string' || !build.name.trim()
    || (build.app_id !== undefined && (!Number.isSafeInteger(build.app_id) || build.app_id < 1))
    || (build.bundle_id != null && typeof build.bundle_id !== 'string')
    || (build.process_name != null && typeof build.process_name !== 'string')
    || (build.platform !== 'ios' && build.platform !== 'android')
    || (build.status_label !== null && typeof build.status_label !== 'string')
    || (build.version_label != null && typeof build.version_label !== 'string')
    || (build.version_name != null && typeof build.version_name !== 'string')
    || (build.build_number != null && typeof build.build_number !== 'string')) {
    throw new Error('The fleet did not return the requested build.');
  }
  return build;
}

export function buildMatches(build: FleetBuild, device: Device): boolean {
  return build.platform === 'android' ? device.platform === 'android'
    : device.kind === 'simulator' && (device.platform === 'ios' || device.platform === 'ipadOs');
}

export function buildRefusal(build: FleetBuild, device: Device): string | null {
  if (!buildMatches(build, device)) return build.platform === 'ios'
    ? 'This build needs an iPhone or iPad simulator.' : 'This build needs an Android device.';
  if (build.status_label === 'Done') return 'Reopen this review before installing the build.';
  if (device.state !== 'booted') return `Start ${device.name} to install this build.`;
  return null;
}

export async function downloadBuild(
  build: FleetBuild, device: Device, signal: AbortSignal, progress: (percent: number) => void,
): Promise<File> {
  const refusal = buildRefusal(build, device);
  if (refusal) throw new Error(refusal);
  const response = await fleetRequest(`builds/${build.id}/file`, signal);
  const extension = appExtension(device);
  const disposition = response.headers.get('content-disposition');
  const filename = disposition?.match(/filename="?([^";]+)/i)?.[1];
  if (!response.body || (filename && !filename.toLowerCase().endsWith(`.${extension}`))
    || /^(text\/|application\/json)/i.test(response.headers.get('content-type') ?? '')) {
    throw new Error(`The fleet did not return an .${extension} file.`);
  }
  const total = Number(response.headers.get('content-length'));
  const reader = response.body.getReader();
  const parts: BlobPart[] = [];
  let received = 0;
  let percent = 0;
  try {
    while (total <= MAX_APP_BYTES) {
      signal.throwIfAborted();
      const chunk = await reader.read();
      if (chunk.done) return new File(parts, `build-${build.id}.${extension}`);
      received += chunk.value.byteLength;
      if (received > MAX_APP_BYTES) break;
      parts.push(chunk.value);
      const next = total > 0 ? Math.min(100, Math.floor(received * 100 / total)) : 0;
      if (next > percent) {
        percent = next;
        progress(percent);
      }
    }
    throw new Error(`An app file can be at most ${MAX_APP_BYTES / 1024 / 1024} MB.`);
  } finally {
    await reader.cancel().catch(() => {});
  }
}
