// Installing an app file from the browser. The page sends the file to the host in chunks; the host
// asks the person at the Mac before it installs, so the last chunk's reply waits for their answer.

import type { Device } from '../types.ts';
import { errorMessage } from '../types.ts';
import type { Connection } from './connection.ts';
import { hostComputer } from './host.ts';

export const MAX_APP_BYTES = 512 * 1024 * 1024;
/** What the host lists among a browser's tools while it takes app files. Not a tool to call. */
export const APP_UPLOAD_CAPABILITY = 'install_uploaded_app';
const CHUNK_BYTES = 256 * 1024;
const MEGABYTE = 1024 * 1024;

export type AppDevice = Pick<Device, 'id' | 'name' | 'kind' | 'platform'>;

/** The one kind of app file a device takes from a browser. */
export function appExtension(device: Pick<AppDevice, 'platform'>): 'apk' | 'ipa' {
  return device.platform === 'android' ? 'apk' : 'ipa';
}

/** The file to choose for a device, as words that complete "Choose …". */
export function appFileWanted(device: Pick<AppDevice, 'kind' | 'platform'>): string {
  if (device.platform === 'android') return 'an .apk';
  return device.kind === 'physical' ? 'an .ipa signed for this device' : 'an .ipa built for the simulator';
}

/** What the page says under its Add Apps… button. */
export function appHint(device: Pick<AppDevice, 'kind' | 'platform'>): string {
  return `Add or drop ${appFileWanted(device)}, up to ${MAX_APP_BYTES / MEGABYTE} MB.`;
}

/**
 * Why this page cannot install apps through its host, or null when it can. `tools` are the names the
 * host listed for this browser.
 */
export function appInstallRefusal(protocolVersion: number, tools: ReadonlySet<string>): string | null {
  if (protocolVersion < 9) return 'Installing an app from this page needs a newer Tether on the Mac.';
  if (!tools.has(APP_UPLOAD_CAPABILITY)) return 'Installing apps from a browser is turned off on the Mac.';
  return null;
}

/**
 * Why these cannot be installed on `device`, known before anything is sent, or null when they can.
 * `folders` are the names of dropped folders, which a browser cannot send as files.
 */
export function appFileProblem(
  files: ReadonlyArray<Pick<File, 'name' | 'size'>>,
  folders: ReadonlyArray<string>,
  device: Pick<AppDevice, 'name' | 'kind' | 'platform'>,
): string | null {
  const wanted = appExtension(device);
  const choose = `Choose ${appFileWanted(device)}.`;
  if (folders.length) {
    const bundle = folders.find((name) => name.toLowerCase().endsWith('.app'));
    if (!bundle) return `A folder cannot be installed. ${choose}`;
    return wanted === 'ipa'
      ? `${bundle} is a folder, which a browser cannot send. Package it as an .ipa first.`
      : `${bundle} is for Apple devices, and ${device.name} takes an .apk.`;
  }
  if (!files.length) return choose;
  for (const file of files) {
    const name = file.name.toLowerCase();
    if (!name.endsWith(`.${wanted}`)) {
      if (wanted === 'apk' && name.endsWith('.ipa')) return `${file.name} is for Apple devices, and ${device.name} takes an .apk.`;
      if (wanted === 'ipa' && name.endsWith('.apk')) return `${file.name} is for Android, and ${device.name} takes an .ipa.`;
      return `${file.name} cannot be installed on ${device.name}. ${choose}`;
    }
    if (file.size === 0) return `${file.name} is empty.`;
    if (file.size > MAX_APP_BYTES) {
      return `${file.name} is ${Math.ceil(file.size / MEGABYTE)} MB, and an app file can be at most ${MAX_APP_BYTES / MEGABYTE} MB.`;
    }
  }
  return null;
}

export type UploadStep = { kind: 'sending'; percent: number } | { kind: 'installing' };

type UploadConnection = Pick<Connection, 'request' | 'send'>;

/**
 * Sends one app file and waits for the host to install it. Aborting `signal` tells the host to give
 * it up: the upload stops and the question to the person is withdrawn. An install that has already
 * started finishes, and then this returns as usual although `signal` is aborted.
 */
export async function uploadApp(
  connection: UploadConnection,
  deviceId: string,
  file: File,
  onStep: (step: UploadStep) => void,
  signal: AbortSignal,
) {
  signal.throwIfAborted();
  const giveUp = () => {
    connection.send({ type: 'cancelAppUpload', deviceId });
  };
  signal.addEventListener('abort', giveUp, { once: true });
  try {
    for (let offset = 0; offset < file.size;) {
      const data = new Uint8Array(await file.slice(offset, offset + CHUNK_BYTES).arrayBuffer());
      signal.throwIfAborted();
      const end = offset + data.length;
      const pending = connection.request((requestId) => ({
        type: 'appUploadChunk', requestId, deviceId, fileName: file.name, offset, totalBytes: file.size, data,
      }));
      if (end === file.size) onStep({ kind: 'installing' });
      // A refusal rejects the request, with the host's sentence.
      const reply = await pending;
      if (reply.type !== 'done') throw new Error('Tether sent an unexpected upload reply.');
      offset = end;
      if (offset < file.size) {
        signal.throwIfAborted();
        onStep({ kind: 'sending', percent: Math.floor(offset * 100 / file.size) });
      }
    }
  } finally {
    signal.removeEventListener('abort', giveUp);
  }
}

/** How installing is going, or how it ended. */
export interface InstallNotice {
  text: string;
  /** Still going: it can be cancelled, and no other install can start. */
  running?: boolean;
  error?: boolean;
  done?: boolean;
}

/**
 * Installs the files on `device` one after another, stopping at the first that fails, and reports
 * each step. Returns how many were installed. The files have passed `appFileProblem`.
 */
export async function installApps(
  connection: UploadConnection,
  device: AppDevice,
  files: File[],
  report: (notice: InstallNotice) => void,
  signal: AbortSignal,
): Promise<number> {
  let installed = 0;
  const earlier = () => (installed ? `Installed ${installed} of ${files.length} apps. ` : '');
  for (const [index, file] of files.entries()) {
    const which = files.length > 1 ? ` (${index + 1} of ${files.length})` : '';
    const sending = `Sending ${file.name}${which} to ${device.name}`;
    try {
      report({ text: `${sending} · 0%`, running: true });
      await uploadApp(connection, device.id, file, (step) => {
        report({
          text: step.kind === 'sending'
            ? `${sending} · ${step.percent}%`
            : `Installing ${file.name}${which} on ${device.name}. If the ${hostComputer()} asks, allow it there.`,
          running: true,
        });
      }, signal);
    } catch (error) {
      report(signal.aborted
        ? { text: `${earlier()}Cancelled. ${file.name} was not installed.`, done: true }
        : { text: `${earlier()}Couldn’t install ${file.name}: ${errorMessage(error)}`, error: true });
      return installed;
    }
    installed += 1;
    if (signal.aborted) {
      report({ text: `${earlier()}${file.name} was already being installed when you cancelled.`, done: true });
      return installed;
    }
  }
  const what = installed === 1 ? files[0].name : `${installed} apps`;
  report({ text: `Installed ${what} on ${device.name}.`, done: true });
  return installed;
}
