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

export interface CopierOptions {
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
  /** Devices that answered that they have no clipboard here: their keys go straight to them. */
  #without = new Set<string>();
  #toldOld = false;
  /** The copy still on its way, as the text it will put on this computer's clipboard. */
  #inFlight: Promise<string | null> | null = null;

  constructor(options: CopierOptions) {
    this.#options = options;
  }

  /** A new connection may be to a newer host, or a device may be reached another way. */
  reset(): void {
    this.#without.clear();
    this.#toldOld = false;
  }

  /**
   * What a copy that is still on its way will put on this computer's clipboard: its text once it
   * is written there, or null when it puts nothing there (it failed, was too slow or the browser
   * refused). Null when no copy is on its way. A paste that starts meanwhile waits for it, as the
   * browser's paste would otherwise bring what the clipboard held before.
   */
  pending(): Promise<string | null> | null {
    return this.#inFlight;
  }

  /**
   * Takes ⌘C or ⌘X from the stage. False leaves the key to be sent to the device as any other;
   * true means the host presses it, and `press` sends it after all if the host could not. Must be
   * called in the key press's own task: a browser lets a page write the clipboard only then.
   */
  take(deviceId: string, cut: boolean, press: () => void): boolean {
    if (this.#without.has(deviceId)) return false;
    const offered = this.#options.offered();
    if (offered !== true) {
      if (offered === false && !this.#toldOld) {
        this.#toldOld = true;
        this.#options.say(OLD_HOST);
      }
      return false;
    }
    void this.#bring(deviceId, cut, press);
    return true;
  }

  async #bring(deviceId: string, cut: boolean, press: () => void): Promise<void> {
    const { say, timeoutMs = COPY_TIMEOUT_MS } = this.#options;
    const environment = (this.#options.environment ?? browser)();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(TOO_SLOW)), timeoutMs);
    });
    const answer = Promise.race([this.#options.copy(deviceId, cut), late])
      .finally(() => clearTimeout(timer));
    const text = answer.then((reply) => {
      if (!reply.copied) throw new Error(reply.reason);
      return reply.text;
    });
    // Begun now, before anything is awaited, with the text to follow.
    const written = environment.secure ? write(environment, text) : null;
    // Each rejection is read below, or does not matter once another has been said.
    text.catch(() => {});
    written?.catch(() => {});
    // Bounded by the copy's own limit, as a browser's write may never settle.
    let gaveUp: ReturnType<typeof setTimeout> | undefined;
    const inFlight = written
      ? Promise.race([
        Promise.all([text, written]).then(([value]) => value, () => null),
        new Promise<null>((resolve) => { gaveUp = setTimeout(() => resolve(null), timeoutMs); }),
      ]).finally(() => clearTimeout(gaveUp))
      : Promise.resolve(null);
    this.#inFlight = inFlight;
    void inFlight.then(() => {
      if (this.#inFlight === inFlight) this.#inFlight = null;
    });

    let reply: CopyAnswer;
    try {
      reply = await answer;
    } catch (error) {
      say(error instanceof Error ? error.message : String(error));
      return;
    }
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
      say(REFUSED);
      return;
    }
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
): Promise<void> {
  const writeText = async (value: string): Promise<void> => {
    if (!clipboard?.writeText) throw new Error('no clipboard');
    await clipboard.writeText(value);
  };
  if (ClipboardItem && clipboard?.write) {
    try {
      const blob = text.then((value) => new Blob([value], { type: 'text/plain' }));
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
