// The Unlock keypad for a real iPhone or iPad: what it collects, the order in which it asks
// Tether for things, and how it reads the answers (the `passcode_keypad` tool). It follows the Mac
// app's keypad. A digit is kept only in private fields and only until it is sent: it never goes
// into the snapshot the page draws, a message, the console or an error.
// No DOM here: checked under Node, rendered by PasscodeKeypad.tsx.

import type { Device, Rect, RemoteResult, Size } from '../types.ts';
import { RemoteRequestError, errorMessage } from '../types.ts';
import { isLost } from './connection.ts';
import { canUnlock } from './deviceActions.ts';
import { replyText } from './tools.ts';

export const PASSCODE_KEYPAD_TOOL = 'passcode_keypad';
/** The most keys one call may carry. */
export const KEYS_PER_CALL = 32;
/** The shortest passcode: with fewer digits typed the device cannot have unlocked. */
const SHORTEST_PASSCODE = 4;
/** The most characters Tether types on a lock screen. */
export const LONGEST_PASSCODE = 128;
/** What the Mac can type there: the characters of a US keyboard. */
const TYPEABLE = /^[ -~]+$/;
/** How long after the last key the page asks whether the device has unlocked. */
export const UNLOCK_CHECK_MS = 1200;

export type KeypadKey = '0' | '1' | '2' | '3' | '4' | '5' | '6' | '7' | '8' | '9' | 'delete' | 'return';
export type Remember = 'touch_id' | 'without_touch_id';
export type KeypadRequest =
  | { action: 'status' }
  | { action: 'open' }
  | { action: 'saved' }
  | { action: 'forget' }
  | { action: 'press'; keys: KeypadKey[] }
  | { action: 'enter'; code: string; remember?: Remember };
/** How many digits a remembered code has. Null: any other number, and Return completes it. */
export type CodeLength = 4 | 6 | null;
/** The keypad's digits, or a text field for a passcode with letters or of any length. */
export type KeypadEntry = 'keypad' | 'keyboard';

const SAVED = ['none', 'touch_id', 'without_touch_id', 'unavailable'] as const;
const RESULTS = ['ready', 'sent', 'unlocked', 'unlocked_not_saved', 'still_locked'] as const;

export interface KeypadStatus {
  /**
   * Null when Tether cannot tell. Only `status` asks the device; other replies repeat the last
   * reading, which may be older than the last key.
   */
  locked: boolean | null;
  saved: typeof SAVED[number];
  touchIdAvailable: boolean;
  /** Whether this browser may use a passcode saved without Touch ID. */
  savedAllowed: boolean;
}

/** How this browser comes to use a passcode that is saved on the Mac already. */
export const SAVED_ELSEWHERE = 'A passcode is saved on the Mac. Enter it here once with Remember on, and this browser can use it from then on.';

export interface KeypadReply extends KeypadStatus {
  result: typeof RESULTS[number];
  message?: string;
}

export function canUseKeypad(device: Device | null, tools: ReadonlySet<string>): boolean {
  return tools.has(PASSCODE_KEYPAD_TOOL) && canUnlock(device);
}

/** Reads a reply, or throws what the tool or Tether said. */
export function readKeypadReply(reply: RemoteResult): KeypadReply {
  const text = replyText(reply, 'keypad reply');
  let data: Record<string, unknown> | null = null;
  try {
    data = JSON.parse(text) as Record<string, unknown> | null;
  } catch {
    // Said below, without the text.
  }
  const result = RESULTS.find((name) => name === data?.result);
  if (!data || !result) throw new Error('Tether sent a keypad reply the page cannot read.');
  const message = typeof data.message === 'string' ? data.message.trim() : '';
  return {
    result,
    locked: typeof data.locked === 'boolean' ? data.locked : null,
    saved: SAVED.find((name) => name === data.saved) ?? 'unavailable',
    touchIdAvailable: data.touch_id_available === true,
    savedAllowed: data.saved_allowed === true,
    ...(message ? { message } : {}),
  };
}

/** The digits collected on the page while Remember Passcode is on. */
export class PasscodeDraft {
  #digits = '';
  #enabled = false;
  #length: CodeLength = 6;

  get count(): number { return this.#digits.length; }
  get enabled(): boolean { return this.#enabled; }
  get length(): CodeLength { return this.#length; }

  setEnabled(enabled: boolean): void {
    this.#enabled = enabled;
    this.clear();
  }

  setLength(length: CodeLength): void {
    this.#length = length;
    this.clear();
  }

  clear(): void { this.#digits = ''; }
  delete(): void { this.#digits = this.#digits.slice(0, -1); }

  /** Returns the code once it is complete, and forgets it: it cannot begin the next one. */
  append(digit: string): string | null {
    if (!this.#enabled || this.#digits.length >= LONGEST_PASSCODE) return null;
    this.#digits += digit;
    return this.#digits.length === this.#length ? this.#take() : null;
  }

  /** The code so far, when its length is not known ahead. */
  submit(): string | null {
    return this.#enabled && this.#length === null && this.#digits ? this.#take() : null;
  }

  #take(): string {
    const code = this.#digits;
    this.clear();
    return code;
  }
}

/** What the keypad shows. It holds how many digits were entered, never which. */
export interface KeypadSnapshot {
  count: number;
  /** A whole code, the saved passcode or an earlier keypad's request is on its way. */
  working: boolean;
  failed: boolean;
  notice: string;
  status: KeypadStatus | null;
  remember: boolean;
  length: CodeLength;
  requireTouchId: boolean;
  entry: KeypadEntry;
}

/** Which controls follow the keypad, and what they say. */
export function keypadControls({ failed, status, remember, requireTouchId, working, entry, length, count }: KeypadSnapshot) {
  const saved = status?.saved === 'touch_id' ? {
    label: 'Unlock with Touch ID',
    note: 'Put your finger on the Mac’s Touch ID sensor when it asks.',
    disabled: failed || working,
  } : status?.saved === 'without_touch_id' ? {
    label: 'Unlock with Saved Passcode',
    note: status.savedAllowed ? '' : SAVED_ELSEWHERE,
    disabled: failed || working || !status.savedAllowed,
  } : null;
  const touchId = status?.touchIdAvailable === true;
  return {
    hint: failed ? 'Couldn’t send the key. Unlock the device itself.'
      : entry === 'keyboard' ? `For a passcode with letters or of any length.${remember ? ' It is saved on the Mac only after unlock.' : ''}`
      : remember && length === null ? 'Press Return when the code is complete. It is saved on the Mac only after unlock.'
      : remember ? 'The code is sent once it’s complete, and saved on the Mac only after unlock.'
        : 'Only the device can confirm your passcode.',
    keysDisabled: failed || working,
    returnDisabled: failed || working || (remember && (length !== null || count === 0)),
    saved,
    remember: status?.saved === 'none' || (status?.saved === 'without_touch_id' && !status.savedAllowed),
    touchId: remember && touchId,
    warning: remember && !(touchId && requireTouchId) ? 'Anyone using the Mac can then unlock the device.' : '',
  };
}

/**
 * What a key does while the keypad is open. `pass` leaves it to the control with the focus, and
 * `swallow` keeps it from the rest of the page and from the device.
 */
export function keypadKeyFor(
  event: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'isComposing'>,
  onPushButton: boolean,
): KeypadKey | 'close' | 'pass' | 'swallow' {
  if (event.metaKey || event.ctrlKey || event.altKey || event.isComposing) return 'pass';
  if (/^[0-9]$/.test(event.key)) return event.key as KeypadKey;
  switch (event.key) {
    case 'Backspace': return 'delete';
    case 'Enter': return onPushButton ? 'pass' : 'return';
    case 'Escape': return 'close';
    case 'Tab': case 'Shift': case ' ':
    case 'ArrowUp': case 'ArrowDown': case 'ArrowLeft': case 'ArrowRight':
      return 'pass';
    default: return 'swallow';
  }
}

/**
 * The last work asked for on each device, also by a keypad that has closed since. `reading`: only
 * readings of the lock are on their way, which no keypad has to say it is waiting for.
 */
const turns = new Map<string, { end: Promise<void>; reading: boolean }>();

/**
 * What Tether last said of the device the page follows, so that a keypad opens with the saved
 * passcode's button in place instead of growing it once the device's own keypad is up.
 */
const lastStatus = new Map<string, KeypadStatus>();

function statusOf({ locked, saved, touchIdAvailable, savedAllowed }: KeypadReply): KeypadStatus {
  return { locked, saved, touchIdAvailable, savedAllowed };
}

/** Runs `work` once everything asked for on the device before it has ended. */
function inTurn(deviceId: string, work: () => Promise<void>, reading = false): void {
  const earlier = turns.get(deviceId);
  const end = (earlier ? earlier.end.then(work) : work()).catch(() => {}).then(() => {
    if (turns.get(deviceId) === turn) turns.delete(deviceId);
  });
  const turn = { end, reading: reading && (earlier?.reading ?? true) };
  turns.set(deviceId, turn);
}

/** Somebody else is using the lock screen: nothing was sent, and trying again can work. */
function isBusy(error: unknown): boolean {
  return error instanceof RemoteRequestError && error.code === 'busy';
}

interface KeypadOptions {
  deviceId: string;
  deviceName: string;
  call: (request: KeypadRequest) => Promise<RemoteResult>;
  /** Closes the popover, once the device is unlocked. */
  close: () => void;
  /** Says how something ended when the keypad cannot: it has closed, or closes because of it. */
  say: (message: string) => void;
  setTimer?: (run: () => void, ms: number) => unknown;
  clearTimer?: (timer: unknown) => void;
}

type WholeRequest = Extract<KeypadRequest, { action: 'enter' | 'saved' | 'forget' }>;

/**
 * One opening of the keypad. It has at most one call on its way. Keys clicked meanwhile wait, in
 * the order of the clicks, and go out together; nothing is sent twice. Closing it cancels nothing
 * that was asked for.
 */
export class KeypadSession {
  readonly #options: KeypadOptions;
  readonly #draft = new PasscodeDraft();
  readonly #listeners = new Set<() => void>();
  #waiting: KeypadKey[] = [];
  #request: WholeRequest | null = null;
  #running = false;
  #opened = false;
  #closed = false;
  #typed = 0;
  /** Enough was typed for the device to have unlocked. */
  #mayHaveUnlocked = false;
  #checkDue = false;
  /** Another keypad or a whole code has had the device's field since: the next key opens it anew. */
  #reopens = false;
  /** The last reading said it is not locked: ask before any digit is typed into an app. */
  #checksFirst = false;
  #timer: unknown;
  #snapshot: KeypadSnapshot;

  constructor(options: KeypadOptions) {
    this.#options = options;
    this.#snapshot = {
      count: 0, working: turns.get(options.deviceId)?.reading === false, failed: false, notice: '',
      status: lastStatus.get(options.deviceId) ?? null,
      remember: false, length: 6, requireTouchId: true, entry: 'keypad',
    };
    this.#run();
  }

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  getSnapshot = (): KeypadSnapshot => this.#snapshot;

  press(key: KeypadKey): void {
    const { working, failed } = this.#snapshot;
    if (working || failed || this.#closed) return;
    this.#stopChecking();
    if (this.#draft.enabled) {
      const code = key === 'delete' ? null : key === 'return' ? this.#draft.submit() : this.#draft.append(key);
      if (key === 'delete') this.#draft.delete();
      this.#update({ notice: '' });
      if (code !== null) this.#askToEnter(code);
      return;
    }
    this.#typed = key === 'return' ? 0 : Math.max(0, this.#typed + (key === 'delete' ? -1 : 1));
    this.#mayHaveUnlocked = key === 'return' || (key !== 'delete' && this.#typed >= SHORTEST_PASSCODE);
    this.#waiting.push(key);
    this.#update({ notice: '' });
    this.#run();
  }

  setRemember(remember: boolean): void {
    this.#draft.setEnabled(remember);
    // One saved without Touch ID stays that way unless the person asks for it.
    const requireTouchId = this.#snapshot.requireTouchId && this.#snapshot.status?.saved !== 'without_touch_id';
    this.#update({ remember, requireTouchId, notice: '' });
  }

  setLength(length: CodeLength): void {
    this.#draft.setLength(length);
    this.#update({ length });
  }

  /** Drops the digits collected so far. */
  setEntry(entry: KeypadEntry): void {
    this.#draft.clear();
    this.#update({ entry, notice: '' });
  }

  /** Sends a whole passcode from the text field, once. Says why when the Mac could not type it. */
  enter(code: string): void {
    if (!code || this.#snapshot.failed) return;
    if (code.length > LONGEST_PASSCODE || !TYPEABLE.test(code)) {
      this.#update({ notice: `Tether can type only the letters, digits and symbols of a US keyboard, up to ${LONGEST_PASSCODE}.` });
      return;
    }
    this.#askToEnter(code);
  }

  #askToEnter(code: string): void {
    const { requireTouchId, status } = this.#snapshot;
    if (!this.#draft.enabled) this.#ask({ action: 'enter', code });
    else this.#ask({ action: 'enter', code, remember: requireTouchId && status?.touchIdAvailable ? 'touch_id' : 'without_touch_id' });
  }

  setRequireTouchId(requireTouchId: boolean): void { this.#update({ requireTouchId }); }

  useSaved(): void {
    const { status } = this.#snapshot;
    if (status?.saved === 'touch_id' || (status?.saved === 'without_touch_id' && status.savedAllowed)) {
      if (!this.#snapshot.failed) this.#ask({ action: 'saved' });
    }
  }

  forget(): void { this.#ask({ action: 'forget' }); }

  /** Drops the collected digits. What was asked for goes on, and says elsewhere how it ended. */
  close(): void {
    this.#closed = true;
    this.#draft.clear();
    this.#stopChecking();
    this.#update({});
  }

  #ask(request: WholeRequest): void {
    if (this.#snapshot.working || this.#closed) return;
    this.#stopChecking();
    this.#request = request;
    this.#update({ working: true, notice: '' });
    this.#run();
  }

  #update(change: Partial<KeypadSnapshot>): void {
    this.#snapshot = {
      ...this.#snapshot, ...change, count: this.#draft.enabled ? this.#draft.count : this.#typed,
    };
    for (const listener of this.#listeners) listener();
  }

  #stopChecking(): void {
    this.#checkDue = false;
    if (this.#timer === undefined) return;
    (this.#options.clearTimer ?? ((timer) => clearTimeout(timer as number)))(this.#timer);
    this.#timer = undefined;
  }

  /** Works through what is waiting, one call at a time. */
  #run(): void {
    if (this.#running) return;
    this.#running = true;
    inTurn(this.#options.deviceId, async () => {
      for (let step = this.#next(); step; step = this.#next()) await step();
      this.#running = false;
      if (!this.#mayHaveUnlocked || this.#closed || this.#snapshot.failed) return;
      this.#mayHaveUnlocked = false;
      this.#timer = (this.#options.setTimer ?? setTimeout)(() => {
        this.#timer = undefined;
        this.#checkDue = true;
        this.#run();
      }, UNLOCK_CHECK_MS);
    });
  }

  #next(): (() => Promise<void>) | null {
    if (!this.#opened) {
      this.#opened = true;
      // Closed before its turn came, with nothing asked for.
      if (this.#closed && !this.#waiting.length) return null;
      return () => this.#open();
    }
    // Only for a key: a keypad left open does not empty what somebody else is typing.
    if (this.#reopens && this.#waiting.length) {
      this.#reopens = false;
      return () => this.#send({ action: 'open' });
    }
    if (this.#checksFirst) {
      this.#checksFirst = false;
      return () => this.#check(`${this.#options.deviceName} isn’t locked.`);
    }
    if (this.#waiting.length) {
      const keys = this.#waiting.splice(0, KEYS_PER_CALL);
      return () => this.#send({ action: 'press', keys });
    }
    const request = this.#request;
    if (request) {
      this.#request = null;
      return () => request.action === 'forget' ? this.#forget() : this.#enter(request);
    }
    if (this.#checkDue) {
      this.#checkDue = false;
      return () => this.#check(this.#unlocked);
    }
    return null;
  }

  async #call(request: KeypadRequest): Promise<KeypadReply> {
    const reply = readKeypadReply(await this.#options.call(request));
    const status = statusOf(reply);
    // Only of the device being followed: of another one it would grow old.
    if (lastStatus.has(this.#options.deviceId)) lastStatus.set(this.#options.deviceId, status);
    this.#update({ status });
    return reply;
  }

  async #open(): Promise<void> {
    await this.#send({ action: 'open' });
    // A request made meanwhile keeps the keypad busy.
    if (!this.#request) this.#update({ working: false });
  }

  async #send(request: Extract<KeypadRequest, { action: 'open' | 'press' }>): Promise<void> {
    try {
      const reply = await this.#call(request);
      if (request.action === 'open') this.#checksFirst = reply.locked === false;
    } catch (error) {
      // Closed before anything was asked for: there is nothing to report.
      if (request.action === 'open' && this.#closed && !this.#waiting.length) return;
      if (isBusy(error)) {
        // Nothing was typed. What this keypad typed before is not in the field any more either.
        this.#waiting = [];
        this.#typed = 0;
        this.#mayHaveUnlocked = false;
        this.#reopens = true;
        this.#report(errorMessage(error));
        return;
      }
      this.#fail(!isLost(error) ? errorMessage(error)
        : this.#closed ? 'Tether couldn’t tell whether the keys arrived. Check the device itself.' : '');
    }
  }

  async #enter(request: Extract<WholeRequest, { action: 'enter' | 'saved' }>): Promise<void> {
    this.#typed = 0;
    this.#mayHaveUnlocked = false;
    this.#reopens = true;
    try {
      const { result, message } = await this.#call(request);
      if (result === 'unlocked' || result === 'unlocked_not_saved') {
        this.#finish(result === 'unlocked_not_saved'
          ? `Unlocked ${this.#options.deviceName}, but its passcode wasn’t saved.`
          : request.action === 'enter' && request.remember ? `${this.#unlocked} Its passcode is saved on the Mac.` : this.#unlocked);
        return;
      }
      this.#report(message ?? (request.action === 'saved'
        ? 'Still locked. If the device’s passcode has changed, forget the saved one and save it again.'
        : 'Still locked. Check the passcode, then enter it again.'));
    } catch (error) {
      const reason = isLost(error)
        ? 'Tether couldn’t tell whether the passcode arrived. Check the device itself.'
        : request.action === 'enter' && errorMessage(error).includes(request.code)
          ? 'Tether couldn’t enter the passcode.' : errorMessage(error);
      // A fingerprint that was not given leaves the keypad usable, and so does another request
      // that was running; a code that may be lost does not, as it is never sent a second time.
      if (request.action === 'enter' && !isBusy(error)) this.#fail(reason);
      else this.#report(reason);
    } finally {
      this.#update({ working: false });
    }
  }

  async #forget(): Promise<void> {
    const { deviceName, say } = this.#options;
    try {
      await this.#call({ action: 'forget' });
      if (this.#closed) say(`Forgot the passcode saved for ${deviceName}.`);
    } catch (error) {
      if (this.#closed) say(`Couldn’t forget the passcode saved for ${deviceName}. ${errorMessage(error)}`);
      else this.#update({ notice: errorMessage(error) });
    } finally {
      this.#update({ working: false });
    }
  }

  async #check(message: string): Promise<void> {
    try {
      const reply = await this.#call({ action: 'status' });
      if (reply.locked === false) this.#finish(message);
    } catch {
      // Nothing was asked for: the device shows whether it unlocked.
    }
  }

  get #unlocked(): string { return `Unlocked ${this.#options.deviceName}.`; }

  /** Keys still waiting are dropped: on an unlocked device they would be typed into an app. */
  #finish(message: string): void {
    this.#waiting = [];
    if (this.#request?.action !== 'forget') this.#request = null;
    this.#mayHaveUnlocked = false;
    this.#options.say(message);
    if (this.#closed) return;
    this.close();
    this.#options.close();
  }

  #fail(reason: string): void {
    this.#waiting = [];
    this.#request = null;
    this.#draft.clear();
    this.#update({ failed: true, working: false });
    // The open keypad's hint says the rest.
    if (this.#closed) this.#report(reason || 'Unlock the device itself.');
    else this.#update({ notice: reason });
  }

  #report(text: string): void {
    if (this.#closed) this.#options.say(`Couldn’t unlock ${this.#options.deviceName}. ${text}`);
    else this.#update({ notice: text });
  }
}

/** How long after an answer the page asks again whether the device is locked. */
export const LOCK_WATCH_MS = 3000;
/** The same after a refusal or an error. */
export const LOCK_RETRY_MS = 30_000;
/** How long a device that was locked still counts as locked while Tether cannot tell. */
export const LOCK_KEPT_MS = 10_000;

interface LockWatchOptions {
  call: (deviceId: string, request: KeypadRequest) => Promise<RemoteResult>;
  now?: () => number;
  setTimer?: (run: () => void, ms: number) => unknown;
  clearTimer?: (timer: unknown) => void;
}

/**
 * Follows whether the device shown is locked, for the button on its screen: the page is not told,
 * so it asks, one question at a time and never beside a keypad's own calls.
 */
export class LockWatch {
  readonly #options: LockWatchOptions;
  readonly #listeners = new Set<() => void>();
  #deviceId: string | null = null;
  #asking = false;
  /** Changes whenever the answer to a question already asked no longer counts. */
  #round = 0;
  #timer: unknown;
  #locked = false;
  #lockedAt = -Infinity;

  constructor(options: LockWatchOptions) { this.#options = options; }

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  /** The device being followed, while it is locked. */
  getSnapshot = (): string | null => (this.#locked ? this.#deviceId : null);

  /** Follows this device, or none. `paused` asks nothing and leaves the last reading as it is. */
  watch(deviceId: string | null, paused = false): void {
    const asking = deviceId !== null && !paused;
    const changed = deviceId !== this.#deviceId;
    if (!changed && asking === this.#asking) return;
    this.#stop();
    if (changed) {
      this.#set(false);
      if (this.#deviceId !== null) lastStatus.delete(this.#deviceId);
      this.#deviceId = deviceId;
    }
    this.#asking = asking;
    if (asking) this.#ask();
  }

  /** A keypad saw the device unlock. */
  unlocked(): void { this.#set(false); }

  #set(locked: boolean): void {
    if (!locked) this.#lockedAt = -Infinity;
    if (locked === this.#locked) return;
    this.#locked = locked;
    for (const listener of this.#listeners) listener();
  }

  #stop(): void {
    this.#round += 1;
    if (this.#timer === undefined) return;
    (this.#options.clearTimer ?? ((timer) => clearTimeout(timer as number)))(this.#timer);
    this.#timer = undefined;
  }

  #after(ms: number, run: () => void): void {
    this.#timer = (this.#options.setTimer ?? setTimeout)(() => {
      this.#timer = undefined;
      run();
    }, ms);
  }

  #ask(): void {
    const deviceId = this.#deviceId;
    const round = this.#round;
    if (deviceId === null) return;
    inTurn(deviceId, async () => {
      if (round !== this.#round) return;
      let locked: boolean | null = null;
      let wait = LOCK_RETRY_MS;
      try {
        const reply = readKeypadReply(await this.#options.call(deviceId, { action: 'status' }));
        locked = reply.locked;
        wait = LOCK_WATCH_MS;
        // Also while a keypad has just opened, which stops the questions but not this answer.
        if (deviceId === this.#deviceId) lastStatus.set(deviceId, statusOf(reply));
      } catch {
        // Nobody asked for this reading, so nothing is said; the toolbar's keypad is still there.
      }
      if (round !== this.#round) return;
      const now = (this.#options.now ?? Date.now)();
      if (locked) this.#lockedAt = now;
      const left = locked === false ? 0 : this.#lockedAt + LOCK_KEPT_MS - now;
      this.#set(left > 0);
      if (left > 0 && left < wait) {
        this.#after(left, () => {
          this.#set(false);
          this.#after(wait - left, () => this.#ask());
        });
      } else {
        this.#after(wait, () => this.#ask());
      }
    }, true);
  }
}

/** The most of the screen's width its button may take, and the button's own width with room to spare. */
const BUTTON_SHARE = 0.8;
const BUTTON_WIDTH = 110;

/**
 * Where the button on a locked screen goes, in the coordinates of `screen`: centred, right below
 * the Dynamic Island or status bar, which leaves the passcode's dots free. `fit` is how large it
 * may be drawn to stay inside the screen.
 */
export function screenButtonPlace(screen: Rect, points: Size | null): { left: number; top: number; width: number; fit: number } {
  let top = screen.height * 0.08;
  if (points && points.width > 0 && points.height > 0) {
    const inset = points.width > points.height ? 12 : points.height / points.width > 1.9 ? 62 : 30;
    top = inset * screen.height / points.height;
  }
  return { left: screen.x, top: screen.y + top, width: screen.width, fit: screen.width * BUTTON_SHARE / BUTTON_WIDTH };
}
