// Files the page hands to the browser to save: a recording the host offers for download, and
// files the page makes itself (a framed screenshot, a report, a HAR file, a request's body). The
// browser saves them where it saves downloads, or asks, as its own settings say. Nothing here
// writes on the Mac or names a place on it.

/** A movie the host offers this connection once, by a reference only this connection was told. */
export interface OfferedDownload {
  /** `downloads/<reference>`, relative to the page. */
  path: string;
  name: string;
  size: number;
  type: string;
}

export interface RecordingReply {
  message: string;
  download: OfferedDownload | null;
}

const DOWNLOAD_PATH = /^downloads\/[A-Za-z0-9_-]{43}$/;

const isObject = (value: unknown): value is Record<string, unknown> =>
  Boolean(value) && typeof value === 'object' && !Array.isArray(value);

/**
 * Reads the host's answer to `stop_recording`: the sentence to show and the movie offered for
 * download, if any. Anything else the host might say is not shown, since it could name a path on
 * the Mac.
 */
export function parseRecordingReply(text: string, deviceName: string): RecordingReply {
  const fallback = { message: `Saved the recording of ${deviceName}.`, download: null };
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return fallback;
  }
  if (!isObject(value)) return fallback;
  const message = typeof value.message === 'string' && !value.message.includes('/') ? value.message : fallback.message;
  const offer = value.download;
  if (!isObject(offer) || typeof offer.path !== 'string' || !DOWNLOAD_PATH.test(offer.path)) {
    return { message, download: null };
  }
  const size = typeof offer.size === 'number' && Number.isFinite(offer.size) && offer.size >= 0 ? offer.size : 0;
  return {
    message,
    download: {
      path: offer.path,
      name: safeFileName(typeof offer.name === 'string' ? offer.name : '', 'Recording.mp4'),
      size,
      type: typeof offer.type === 'string' ? offer.type : 'application/octet-stream',
    },
  };
}

/** The download's address: relative to the page, so a page mounted under a path asks there too. */
export function downloadURL(download: Pick<OfferedDownload, 'path'>, pageURL: string): string {
  return new URL(download.path, pageURL).href;
}

/** `name` as a file name: no folders, no characters file systems refuse, never empty. */
export function safeFileName(name: string, fallback = 'Download'): string {
  const last = name.split(/[\\/]/).pop() ?? '';
  // eslint-disable-next-line no-control-regex
  const cleaned = last.replace(/[\u0000-\u001f\u007f:*?"<>|]+/g, ' ').replace(/\s+/g, ' ').trim().replace(/^\.+/, '');
  return cleaned || fallback;
}

/** "iPhone 17 Pro 2026-12-05 at 14.03.27", as the Mac names its captures. */
export function captureName(deviceName: string, now: Date = new Date()): string {
  const pad = (value: number) => String(value).padStart(2, '0');
  const date = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
  const time = `${pad(now.getHours())}.${pad(now.getMinutes())}.${pad(now.getSeconds())}`;
  return `${safeFileName(deviceName.replace(/[\\/]+/g, ' '), 'Device')} ${date} at ${time}`;
}

/** Has the browser save the file at `href` as `name`. */
export function saveURL(href: string, name: string): void {
  const link = document.createElement('a');
  link.href = href;
  link.download = name;
  link.rel = 'noopener';
  link.hidden = true;
  document.body.append(link);
  link.click();
  link.remove();
}

/** Has the browser save `data` as `name`. */
export function saveBlob(data: Blob, name: string): void {
  const url = URL.createObjectURL(data);
  saveURL(url, name);
  // The download has its own reference to the data by the time the click returns.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

/**
 * Puts `text` on the clipboard of the machine the browser runs on, as a person's click asked;
 * false when the browser refused. The host's clipboard is never involved.
 */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}
