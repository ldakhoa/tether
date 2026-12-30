// Text between this computer's clipboard and a device's: ⌘C and ⌘X bring what the device copies
// here, and a paste is typed on the device. The host presses the key and watches the device's
// clipboard (`copy_selection`); the page only writes what comes back.

import { CLIPBOARD_SHORTCUTS } from './shortcuts.ts';

export type ClipboardChord = 'copy' | 'cut' | 'paste';

/** The most text a paste carries to the device, in bytes of UTF-8. */
export const MAX_PASTE_BYTES = 1024 * 1024;

export const PASTE_TOO_LARGE = 'Nothing was pasted: the text is larger than the 1 MB a paste carries.';

/** How long the page waits for what was copied. */
export const COPY_TIMEOUT_MS = 5000;

export function pasteTooLarge(text: string): boolean {
  // No character takes more than three bytes per UTF-16 unit, so most texts need no encoding.
  return text.length * 3 > MAX_PASTE_BYTES && new TextEncoder().encode(text).length > MAX_PASTE_BYTES;
}

/** Whether this computer's keyboard has a Command key, as Apple's do. */
export function hasCommandKey(platform: string | undefined = globalThis.navigator?.platform): boolean {
  return /^(Mac|iPhone|iPad|iPod)/.test(platform ?? '');
}

/**
 * The clipboard key this press is: ⌘C, ⌘X or ⌘V, or the same with Control on a keyboard without
 * ⌘, where Control alone is what copies and pastes.
 */
export function clipboardChord(
  event: Pick<KeyboardEvent, 'code' | 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>,
  commandKey: boolean,
): ClipboardChord | null {
  const command = event.metaKey && !event.ctrlKey;
  const control = !commandKey && event.ctrlKey && !event.metaKey;
  if (!(command || control) || event.altKey || event.shiftKey) return null;
  // As the layout types the letter, and by the key's place where it types no Latin letter.
  const code = /^[a-z]$/i.test(event.key) ? `Key${event.key.toUpperCase()}` : event.code;
  const chords = Object.keys(CLIPBOARD_SHORTCUTS) as ClipboardChord[];
  return chords.find((chord) => CLIPBOARD_SHORTCUTS[chord].code === code) ?? null;
}

/** `copy_selection`'s answer as JSON. */
export type CopyAnswer =
  | { copied: true; text: string }
  | { copied: false; pressed: boolean; reason: string };

/** A paste may target a different device, but still needs the original source hold. */
export interface PendingCopy {
  readonly text: Promise<string | null>;
  readonly current: () => boolean;
}

export interface CopierOptions {
  controlKey: (deviceId: string) => string | null;
  /** Read at each press, as a browser may give or withdraw them. */
  environment?: () => {
    secure: boolean;
    clipboard?: Partial<Pick<Clipboard, 'write' | 'writeText'>>;
    ClipboardItem?: typeof ClipboardItem;
  };
  /** Whether the host has `copy_selection`; null while its tools are not listed yet. */
  offered: () => boolean | null;
  copy: (deviceId: string, cut: boolean) => Promise<CopyAnswer>;
  deviceName: (deviceId: string) => string | undefined;
  say: (message: string) => void;
  timeoutMs?: number;
}

const browser = (): ReturnType<NonNullable<CopierOptions['environment']>> => ({
  secure: globalThis.isSecureContext !== false,
  clipboard: globalThis.navigator?.clipboard,
  ClipboardItem: globalThis.ClipboardItem,
});

const OLD_HOST = 'Copying stays on the device: Tether on the Mac is too old to send it here. Update Tether.';
const NEEDS_SECURE = 'Copied on the device. The page needs HTTPS or localhost to bring it to this computer.';
const REFUSED = 'Copied on the device, but this browser did not let the page write to your clipboard.';
const TOO_SLOW = 'The device is taking too long to copy. Nothing was put on your clipboard.';

export class DeviceCopier {
  #options: CopierOptions;
  #session = 0;
  /** Devices that answered that they have no clipboard here: their keys go straight to them. */
  #without = new Set<string>();
  #toldOld = false;
  /** The copy still on its way, as the text it will put on this computer's clipboard. */
  #inFlight: PendingCopy | null = null;

  constructor(options: CopierOptions) {
    this.#options = options;
  }

  /** A new connection may be to a newer host, or a device may be reached another way. */
  reset(): void {
    this.#session++;
    this.#inFlight = null;
    this.#without.clear();
    this.#toldOld = false;
  }

  /**
   * What a copy that is still on its way will put on this computer's clipboard: its text once it
   * is written there, or null when it puts nothing there (it failed, was too slow or the browser
   * refused). Null when no copy is on its way. A paste that starts meanwhile waits for it, as the
   * browser's paste would otherwise bring what the clipboard held before.
   */
  pending(): PendingCopy | null {
    return this.#inFlight;
  }

  /**
   * Takes ⌘C or ⌘X from the stage. False leaves the key to be sent to the device as any other;
   * true means the host presses it, and `press` sends it after all if the host could not. Must be
   * called in the key press's own task: a browser lets a page write the clipboard only then.
   */
  take(deviceId: string, cut: boolean, press: () => void): boolean {
    const control = this.#options.controlKey(deviceId);
    if (control === null || this.#without.has(deviceId)) return false;
    const offered = this.#options.offered();
    if (offered !== true) {
      if (offered === false && !this.#toldOld) {
        this.#toldOld = true;
        this.#options.say(OLD_HOST);
      }
      return false;
    }
    void this.#bring(deviceId, cut, press, control);
    return true;
  }

  async #bring(deviceId: string, cut: boolean, press: () => void, control: string): Promise<void> {
    const session = this.#session;
    const current = () => session === this.#session && control === this.#options.controlKey(deviceId);
    const { say, timeoutMs = COPY_TIMEOUT_MS } = this.#options;
    const environment = (this.#options.environment ?? browser)();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(TOO_SLOW)), timeoutMs);
    });
    const answer = Promise.race([this.#options.copy(deviceId, cut), late])
      .finally(() => clearTimeout(timer));
    const text = answer.then((reply) => {
      if (!current()) throw new Error('Disconnected');
      if (!reply.copied) throw new Error(reply.reason);
      return reply.text;
    });
    // Begun now, before anything is awaited, with the text to follow.
    const written = environment.secure ? write(environment, text, current) : null;
    // Each rejection is read below, or does not matter once another has been said.
    text.catch(() => {});
    written?.catch(() => {});
    // Bounded by the copy's own limit, as a browser's write may never settle.
    let gaveUp: ReturnType<typeof setTimeout> | undefined;
    const inFlight = written
      ? Promise.race([
        Promise.all([text, written]).then(([value]) => current() ? value : null, () => null),
        new Promise<null>((resolve) => { gaveUp = setTimeout(() => resolve(null), timeoutMs); }),
      ]).finally(() => clearTimeout(gaveUp))
      : Promise.resolve(null);
    const pending = { text: inFlight, current };
    this.#inFlight = pending;
    void inFlight.then(() => {
      if (this.#inFlight === pending) this.#inFlight = null;
    });

    let reply: CopyAnswer;
    try {
      reply = await answer;
    } catch (error) {
      if (current()) say(error instanceof Error ? error.message : String(error));
      return;
    }
    if (!current()) return;
    if (!reply.copied) {
      if (reply.pressed) {
        say(reply.reason);
        return;
      }
      this.#without.add(deviceId);
      say(`Copying stays on the device. ${reply.reason}`);
      press();
      return;
    }
    if (!written) {
      say(NEEDS_SECURE);
      return;
    }
    try {
      await written;
    } catch {
      if (current()) say(REFUSED);
      return;
    }
    if (!current()) return;
    const name = this.#options.deviceName(deviceId);
    say(name ? `Copied from ${name}.` : 'Copied.');
  }
}

/**
 * Writes the text that is still to come. Safari accepts a write only from the key press's own
 * task, so it is given a ClipboardItem that holds a promise; `writeText` is for a browser
 * without one.
 */
function write(
  { clipboard, ClipboardItem }: ReturnType<NonNullable<CopierOptions['environment']>>,
  text: Promise<string>,
  current: () => boolean,
): Promise<void> {
  const writeText = async (value: string): Promise<void> => {
    if (!current()) throw new Error('Disconnected');
    if (!clipboard?.writeText) throw new Error('no clipboard');
    await clipboard.writeText(value);
  };
  if (ClipboardItem && clipboard?.write) {
    try {
      const blob = text.then((value) => {
        if (!current()) throw new Error('Disconnected');
        return new Blob([value], { type: 'text/plain' });
      });
      // Not every browser reads the promise when the write fails before it is needed.
      blob.catch(() => {});
      return clipboard.write([new ClipboardItem({ 'text/plain': blob })])
        // A browser that takes no promise there may still take the text once it is here.
        .catch(async () => writeText(await text));
    } catch {
      // Falls through to writeText.
    }
  }
  return text.then(writeText);
}
// Send Clipboard and Get Clipboard, as in the Mac app's Edit menu: a device's pasteboard is its
// own, so the page moves text between it and the browser's clipboard on request. The browser
// may refuse the page its clipboard (no permission, or no secure context); the page then shows
// the text in a sheet to paste into or copy from by hand.

import { errorMessage, type Orientation, type RemoteResult } from '../types.ts';
import { parseJSON, replyText } from './tools.ts';
import type { ClipboardSheet } from '../components/ClipboardDialog.tsx';

/** The tool that puts text on the device's pasteboard (`insert: false` leaves it there). */
export const SEND_CLIPBOARD_TOOL = 'paste_text';
/** The tool that reads the text on the device's pasteboard. */
export const GET_CLIPBOARD_TOOL = 'get_pasteboard';

/** Whether More Actions offers Send Clipboard: the host lists `paste_text` for the browser. */
export const canSendClipboard = (tools: ReadonlySet<string>): boolean => tools.has(SEND_CLIPBOARD_TOOL);

/** Whether More Actions offers Get Clipboard: the host lists `get_pasteboard` for the browser. */
export const canGetClipboard = (tools: ReadonlySet<string>): boolean => tools.has(GET_CLIPBOARD_TOOL);

/** The `paste_text` arguments that put `text` on the pasteboard without pasting it. */
export const sendClipboardArguments = (text: string): { text: string; insert: false } => ({ text, insert: false });

/** The text in `get_pasteboard`'s reply, or null when the pasteboard holds none. */
export function pasteboardTextFrom(result: RemoteResult): string | null {
  const reply = parseJSON<{ text?: unknown }>(result, 'pasteboard');
  return typeof reply?.text === 'string' && reply.text.length > 0 ? reply.text : null;
}

/** The part of the browser's Clipboard API the page uses, so tests can pass their own. */
export type TextClipboard = Pick<Clipboard, 'readText' | 'writeText'>;

/** The browser's clipboard, or null where the page has none (an insecure context). */
export function browserClipboard(): TextClipboard | null {
  return typeof navigator !== 'undefined' && navigator.clipboard ? navigator.clipboard : null;
}

/** What reading the browser's clipboard gave: its text, or that the browser refused. */
export type ClipboardRead = { text: string } | { refused: true };

/** Reads the browser's clipboard; a refusal (permission, focus, no API) is not an error. */
export async function readClipboard(clipboard: TextClipboard | null): Promise<ClipboardRead> {
  if (!clipboard?.readText) return { refused: true };
  try {
    return { text: await clipboard.readText() };
  } catch {
    return { refused: true };
  }
}

/** Writes the browser's clipboard, and says whether the browser let it. */
export async function writeClipboard(clipboard: TextClipboard | null, text: string): Promise<boolean> {
  if (!clipboard?.writeText) return false;
  try {
    await clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** What the page says once text has moved, or why none did. */
export const clipboardNotice = {
  nothingToSend: 'The clipboard holds no text to send.',
  sent: (device: string) => `Sent the clipboard to ${device}.`,
  nothingToGet: (device: string) => `${device}’s pasteboard holds no text.`,
  received: (device: string) => `Copied ${device}’s pasteboard to the clipboard.`,
};

/** Both Copy Screen and the screenshot preview may outlive the original
 * view. Do not touch the clipboard or a preview until its reply is current. */
export async function deliverScreenshot(
  current: () => boolean,
  request: () => Promise<RemoteResult>,
  accept: (blob: Blob, orientation: Orientation) => Promise<void>,
): Promise<void> {
  if (!current()) return;
  const result = await request();
  if (!current()) return;
  if (result.type !== 'screenshot') throw new Error('Tether sent no picture.');
  await accept(new Blob([result.png], { type: 'image/png' }), result.orientation);
}

/** The toolbar and its fallback sheet share one selection. Browser permission
 * and the device reply can both outlive it, including on a failed request. */
export function toolbarClipboard({ current, name, call, show, say, clipboard = browserClipboard }: {
  current: () => boolean;
  name: string;
  call: (tool: string, args?: Record<string, unknown>) => Promise<RemoteResult>;
  show: (sheet: ClipboardSheet) => void;
  say: (message: string) => void;
  clipboard?: () => TextClipboard | null;
}) {
  async function sendText(text: string) {
    if (!current()) return;
    try {
      const result = await call(SEND_CLIPBOARD_TOOL, sendClipboardArguments(text));
      if (!current()) return;
      replyText(result, 'pasteboard reply');
      say(clipboardNotice.sent(name));
    } catch (error) {
      if (current()) say(`Could not send the clipboard. ${errorMessage(error)}`);
    }
  }

  async function send() {
    if (!current()) return;
    const read = await readClipboard(clipboard());
    if (!current()) return;
    if ('refused' in read) show({ mode: 'send' });
    else if (!read.text) say(clipboardNotice.nothingToSend);
    else await sendText(read.text);
  }

  async function get() {
    if (!current()) return;
    try {
      const result = await call(GET_CLIPBOARD_TOOL);
      if (!current()) return;
      const text = pasteboardTextFrom(result);
      if (text === null) return say(clipboardNotice.nothingToGet(name));
      const copied = await writeClipboard(clipboard(), text);
      if (!current()) return;
      if (copied) say(clipboardNotice.received(name));
      else show({ mode: 'get', text });
    } catch (error) {
      if (current()) say(`Could not get the clipboard. ${errorMessage(error)}`);
    }
  }

  async function copy(text: string) {
    return current() && await writeClipboard(clipboard(), text) && current();
  }

  return { send, get, sendText, copy };
}
