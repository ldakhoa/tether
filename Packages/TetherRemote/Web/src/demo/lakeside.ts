// Lakeside, the sample app the demo's devices run, as a small state machine: which screen it
// shows, what is typed in its sign-in form, whether the listing is saved, which rows of Your trip
// were pressed, and what a tap at a point does there. The screens and the places of their controls
// are data in `screens.ts`.
//
// Lakeside itself is in Tools/LakesideDemo. Like it, this one signs in with sam@example.com and
// lakeside42, books with `POST /bookings`, and writes the same log lines.

import {
  FLOW,
  type Box,
  type Control,
  type Layout,
  type PlaceName,
  type ScreenName,
} from './screens.ts';

export const TEST_EMAIL = 'sam@example.com';
export const TEST_PASSWORD = 'lakeside42';

/** How long Lakeside's fixture server takes to answer a booking, and to sign in. */
export const RESERVE_MS = 800;
export const SIGN_IN_MS = 700;

export type Field = 'email' | 'password';
export type SignInError = 'empty' | 'wrong';

export interface AppState {
  screen: ScreenName;
  favorite: boolean;
  email: string;
  password: string;
  focus: Field | null;
  error: SignInError | null;
  /** Bookings tried since launch, which Lakeside sends as `X-Lakeside-Attempt`. */
  attempt: number;
  /**
   * Whether "Remind me" was pressed since launch: the row reads "Reminder set" until Lakeside is
   * launched again, through leaving Your trip and signing out, as in the app.
   */
  reminder: boolean;
  /**
   * Whether Lakeside may use the location, which "Show distance" asks for. The device keeps the
   * permission across launches, and with it Your trip shows the distance as soon as it opens.
   */
  locationAllowed: boolean;
  /** Whether "I agree" was pressed on this visit to House rules: each visit starts unagreed. */
  rulesAgreed: boolean;
}

/** How far the device is from the cabin, as Your trip says: the capture's, whatever the location. */
export const DISTANCE_KM = 20;

export function launchState(): AppState {
  return {
    screen: 'listing', favorite: false, email: '', password: '', focus: null, error: null, attempt: 0,
    reminder: false, locationAllowed: false, rulesAgreed: false,
  };
}

/** What became of a booking: Lakeside's fixture answers at once, unless the network is off. */
export interface BookingOutcome {
  /** No connection: the app shows its offline screen. */
  offline: boolean;
  /** Extra time the network took, in milliseconds. */
  delayMs: number;
}

export interface AppHooks {
  /** The state changed; `screen` is set when the screen changed. */
  changed(screen?: ScreenName): void;
  log(level: 'info' | 'notice' | 'error', message: string): void;
  /** Lakeside sends a booking; the host records it and says how the network treats it. */
  book(attempt: number): BookingOutcome;
}

export const SIGN_IN_ERRORS: Record<SignInError, string> = {
  empty: 'Enter your email and password.',
  wrong: 'Email or password is incorrect.',
};

/** Whether `point` is inside `box`. */
export function contains(box: Box, x: number, y: number): boolean {
  return x >= box[0] && x <= box[0] + box[2] && y >= box[1] && y <= box[1] + box[3];
}

/**
 * The box a control answers taps in: its place, grown to at least 44 points each way around its
 * middle, as a touch target is.
 */
export function touchBox(box: Box): Box {
  const width = Math.max(box[2], 44);
  const height = Math.max(box[3], 44);
  return [box[0] + (box[2] - width) / 2, box[1] + (box[3] - height) / 2, width, height];
}

/** The place of a control on the screen as it is drawn now, which moves on the sign-in error form. */
export function placeOf(layout: Layout, state: AppState, place: PlaceName): Box | undefined {
  if (state.error && (place === 'email' || place === 'password')) {
    return layout.errorPlaces?.[place] ?? layout.places[place];
  }
  return layout.places[place];
}

/** Both tap handling and the demo's hints use the same enabled targets. */
export function targetBox(layout: Layout, state: AppState, place: PlaceName): Box | undefined {
  if (place === 'agree' && state.rulesAgreed) return;
  if (place === 'back' && state.screen === 'reserving') return;
  const box = placeOf(layout, state, place);
  return box && touchBox(box);
}

/** The control at a point of the upright screen, if any. */
export function controlAt(layout: Layout, state: AppState, x: number, y: number): Control | undefined {
  return FLOW[state.screen].controls.find((control) => {
    const box = targetBox(layout, state, control.place);
    return box !== undefined && contains(box, x, y);
  });
}

/** US keyboard layout: what each key types without and with Shift, by HID usage. */
const KEYS = new Map<number, [string, string]>();
for (let index = 0; index < 26; index += 1) {
  const letter = String.fromCharCode(97 + index);
  KEYS.set(0x04 + index, [letter, letter.toUpperCase()]);
}
'1234567890'.split('').forEach((digit, index) => KEYS.set(0x1E + index, [digit, '!@#$%^&*()'[index]]));
for (const [usage, plain, shifted] of [
  [0x2C, ' ', ' '], [0x2D, '-', '_'], [0x2E, '=', '+'], [0x2F, '[', '{'], [0x30, ']', '}'],
  [0x31, '\\', '|'], [0x33, ';', ':'], [0x34, '\'', '"'], [0x35, '`', '~'], [0x36, ',', '<'],
  [0x37, '.', '>'], [0x38, '/', '?'],
] as const) {
  KEYS.set(usage, [plain, shifted]);
}
const ENTER = 0x28;
const BACKSPACE = 0x2A;
const TAB = 0x2B;
const SHIFT = 1;
const COMMAND = 8;
const CONTROL = 2;

/** The longest text a field keeps, as a guard against pasting a book into it. */
const FIELD_LIMIT = 64;

export class LakesideApp {
  state: AppState = launchState();
  #hooks: AppHooks;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #busySince = 0;

  constructor(hooks: AppHooks) {
    this.#hooks = hooks;
  }

  /** When the current busy screen (reserving or signing in) began, for its spinner. */
  get busySince(): number { return this.#busySince; }

  /**
   * Starts Lakeside again from its first screen, signed in. The saved listing and the location
   * permission stay; the reminder row reads "Remind me" again.
   */
  relaunch(): void {
    clearTimeout(this.#timer);
    const { favorite, attempt, locationAllowed } = this.state;
    this.state = { ...launchState(), favorite, attempt, locationAllowed };
    this.#hooks.log('notice', 'launch screen=start signedIn=yes scenario=success server=http://127.0.0.1:8787 remember=no language=en');
    this.#hooks.changed('listing');
  }

  /** Stops timers, as when the page goes away. */
  dispose(): void {
    clearTimeout(this.#timer);
  }

  /** A fresh data container has no session or saved listing. Cancel any pending sign-in or booking. */
  clearData(): void {
    clearTimeout(this.#timer);
    this.state = { ...launchState(), screen: 'signin' };
    this.#hooks.changed('signin');
  }

  #go(screen: ScreenName): void {
    if (this.state.screen === screen) return;
    // Each visit to House rules starts unagreed.
    this.state = { ...this.state, screen, rulesAgreed: screen === 'rules' ? false : this.state.rulesAgreed };
    this.#hooks.changed(screen);
    if (screen === 'rules') this.#hooks.log('info', 'rules loaded');
    if (screen === 'checkin') this.#hooks.log('info', 'camera granted');
    // With the permission, Your trip finds the distance by itself.
    if (screen === 'trip' && this.state.locationAllowed) this.#hooks.log('info', `distance km=${DISTANCE_KM}`);
  }

  /**
   * A tap at a point of the upright screen, in points. Returns the control it reached, or
   * undefined when nothing there reacts.
   */
  tap(layout: Layout, x: number, y: number): Control | undefined {
    const control = controlAt(layout, this.state, x, y);
    if (!control) {
      // A tap outside the fields ends editing, as it does in the app.
      if (this.state.focus && (this.state.screen === 'signin')) {
        this.state = { ...this.state, focus: null };
        this.#hooks.changed();
      }
      return undefined;
    }
    this.perform(control);
    return control;
  }

  perform(control: Control): void {
    const action = control.action;
    if ('go' in action) {
      if (action.go === 'stays' && this.state.screen === 'reserving') return;
      this.#go(action.go);
      return;
    }
    switch (action.do) {
      case 'favorite':
        this.state = { ...this.state, favorite: !this.state.favorite };
        this.#hooks.log('info', this.state.favorite ? 'favorite saved' : 'favorite removed');
        this.#hooks.changed();
        return;
      case 'reserve':
        this.#reserve();
        return;
      case 'signIn':
        this.#signIn();
        return;
      case 'signOut':
        this.state = { ...this.state, email: '', password: '', focus: null, error: null };
        this.#go('signin');
        return;
      case 'remind':
        // Lakeside asks for permission to notify, which the system grants at once once given, and
        // schedules the reminder again on every press. Its banner is not drawn.
        this.#hooks.log('info', 'notifications granted');
        this.#hooks.log('info', 'reminder scheduled');
        if (!this.state.reminder) {
          this.state = { ...this.state, reminder: true };
          this.#hooks.changed();
        }
        return;
      case 'locate':
        // The permission is granted on the first press, without the system's alert, and the
        // distance shows at once.
        this.#hooks.log('info', 'location granted');
        if (!this.state.locationAllowed) {
          this.state = { ...this.state, locationAllowed: true };
          this.#hooks.log('info', `distance km=${DISTANCE_KM}`);
          this.#hooks.changed();
        }
        return;
      case 'agree':
        // "Agreed" is disabled: a second tap does nothing.
        if (this.state.rulesAgreed) return;
        this.state = { ...this.state, rulesAgreed: true };
        this.#hooks.changed();
        return;
      case 'focusEmail':
      case 'focusPassword': {
        const focus: Field = action.do === 'focusEmail' ? 'email' : 'password';
        if (this.state.focus === focus) return;
        this.state = { ...this.state, focus };
        this.#hooks.changed();
        return;
      }
    }
  }

  #reserve(): void {
    const attempt = this.state.attempt + 1;
    this.state = { ...this.state, attempt };
    this.#busySince = performance.now();
    this.#go('reserving');
    this.#hooks.log('info', `reserve start attempt=${attempt}`);
    const outcome = this.#hooks.book(attempt);
    const duration = outcome.offline ? 300 + outcome.delayMs : RESERVE_MS + outcome.delayMs;
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => {
      if (this.state.screen !== 'reserving') return;
      if (outcome.offline) {
        this.#hooks.log('error', `reserve offline duration_ms=${Math.round(duration)}`);
        this.#go('offline');
      } else {
        this.#hooks.log('info', `reserve booked id=LK-2048 duration_ms=${Math.round(duration)}`);
        this.#go('booked');
      }
    }, duration);
  }

  #signIn(): void {
    const { email, password } = this.state;
    if (!email.trim() || !password) {
      this.#fail('empty', 'empty_fields');
      return;
    }
    if (email.trim().toLowerCase() !== TEST_EMAIL || password !== TEST_PASSWORD) {
      this.#fail('wrong', 'wrong_credentials');
      return;
    }
    this.state = { ...this.state, focus: null, error: null };
    this.#busySince = performance.now();
    this.#go('signing-in');
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => {
      if (this.state.screen !== 'signing-in') return;
      this.#hooks.log('notice', 'sign_in ok');
      this.state = { ...this.state, email: '', password: '' };
      this.#go('listing');
    }, SIGN_IN_MS);
  }

  #fail(error: SignInError, reason: string): void {
    this.state = { ...this.state, error, focus: null };
    this.#hooks.log('error', `sign_in failed reason=${reason}`);
    this.#hooks.changed();
  }

  /** Whether typing goes anywhere now. */
  get editing(): boolean {
    return this.state.screen === 'signin' && this.state.focus !== null;
  }

  /** Puts the keyboard away: the focused field loses the focus. Returns whether it had it. */
  blur(): boolean {
    if (!this.editing) return false;
    this.state = { ...this.state, focus: null };
    this.#hooks.changed();
    return true;
  }

  /** Text typed or pasted into the focused field. Returns whether it went anywhere. */
  type(text: string): boolean {
    if (!this.editing || !text) return false;
    const field = this.state.focus as Field;
    const clean = text.replace(/[\r\n\t]/g, '');
    const value = (this.state[field] + clean).slice(0, FIELD_LIMIT);
    this.state = { ...this.state, [field]: value };
    this.#hooks.changed();
    if (/[\r\n]/.test(text)) this.#return();
    return true;
  }

  /** A key pressed on the device's keyboard, by HID usage and modifier bits. */
  key(usage: number, modifiers: number): boolean {
    if (this.state.screen !== 'signin') return false;
    if (usage === ENTER) {
      if (!this.state.focus) return false;
      this.#return();
      return true;
    }
    if (usage === TAB) {
      this.state = { ...this.state, focus: this.state.focus === 'email' ? 'password' : 'email' };
      this.#hooks.changed();
      return true;
    }
    if (!this.editing) return false;
    const field = this.state.focus as Field;
    if (usage === BACKSPACE) {
      const all = (modifiers & (COMMAND | CONTROL)) !== 0;
      const value = all ? '' : this.state[field].slice(0, -1);
      if (value === this.state[field]) return true;
      this.state = { ...this.state, [field]: value };
      this.#hooks.changed();
      return true;
    }
    if (modifiers & (COMMAND | CONTROL)) return false;
    const characters = KEYS.get(usage);
    if (!characters) return false;
    return this.type(characters[modifiers & SHIFT ? 1 : 0]);
  }

  /** Return in a field: on to the password, or sign in from it. */
  #return(): void {
    if (this.state.focus === 'email') {
      this.state = { ...this.state, focus: 'password' };
      this.#hooks.changed();
    } else {
      this.#signIn();
    }
  }
}
