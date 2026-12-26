// A made-up lock screen for the Unlock keypad, answering `passcode_keypad` in the shapes a Mac
// does. The demo's devices are simulators and an emulator, which have none, so it is there only
// when the address asks: `?unlock=<state>` makes the iPhone a real, locked one.

import { json, type ToolOutput } from './network.ts';
import { refused, said } from './memory.ts';

/**
 * What is saved for the device as the demo opens: nothing, a passcode with or without Touch ID
 * (`allowed`: the Mac lets browsers use it), or no Keychain to save in. With `failure` no key
 * reaches the device.
 */
export const UNLOCK_DEMOS = ['none', 'touch_id', 'without_touch_id', 'allowed', 'unavailable', 'failure'] as const;
export type UnlockDemo = typeof UNLOCK_DEMOS[number];

export const UNLOCK_TOOLS = [
  { name: 'passcode_keypad', title: 'Unlock with the passcode' },
  { name: 'request_unlock', title: 'Request unlock' },
];

/** How long the made-up device or person takes to answer. */
const ANSWER_MS = 700;
const later = (output: ToolOutput) => new Promise<ToolOutput>((resolve) => { setTimeout(() => resolve(output), ANSWER_MS); });

export class DemoLockScreen {
  #saved: 'none' | 'touch_id' | 'without_touch_id' | 'unavailable';
  /** This browser may use a passcode saved without Touch ID: it does once one was entered in it. */
  #allowed: boolean;
  #fails: boolean;
  #locked = true;
  #typed = '';
  /** Called when the lock or the digits on it change. */
  onChange: () => void = () => {};

  constructor(demo: UnlockDemo) {
    this.#allowed = demo === 'allowed';
    this.#fails = demo === 'failure';
    this.#saved = demo === 'allowed' ? 'without_touch_id' : demo === 'failure' ? 'none' : demo;
  }

  /** How many digits the locked screen shows, or null when it is unlocked. */
  get digits(): number | null { return this.#locked ? this.#typed.length : null; }

  call(tool: string, args: Record<string, unknown>): ToolOutput | Promise<ToolOutput> {
    const before = this.digits;
    const output = this.#call(tool, args);
    if (this.digits !== before) this.onChange();
    return output;
  }

  #call(tool: string, args: Record<string, unknown>): ToolOutput | Promise<ToolOutput> {
    if (tool === 'request_unlock') return later(said('The person at the Mac unlocked the device.'));
    switch (args.action) {
      case 'status':
      case 'forget':
        if (args.action === 'forget') {
          this.#saved = 'none';
          this.#allowed = false;
        }
        return this.#reply('ready');
      case 'open':
        // Locked again, so that the keypad can be tried as often as wanted.
        this.#locked = true;
        this.#typed = '';
        return this.#reply('ready');
      case 'press':
        return this.#press(args.keys);
      case 'enter':
        if (typeof args.code !== 'string' || !/^[ -~]{1,128}$/.test(args.code)) return refused('The Mac cannot type that passcode.');
        if (this.#fails) return refused('The device did not take the passcode.');
        if (!this.#accepts(args.code)) return later(this.#reply('still_locked'));
        if (args.remember === 'touch_id' || args.remember === 'without_touch_id') this.#saved = args.remember;
        if (args.remember === 'without_touch_id') this.#allowed = true;
        return later(this.#reply('unlocked'));
      case 'saved':
        if (this.#saved === 'none' || this.#saved === 'unavailable') return refused('No passcode is saved for this device.');
        this.#locked = false;
        return later(this.#reply('unlocked'));
      default:
        return refused('There is no such keypad action.');
    }
  }

  /** Any code is the right one, except all zeros. */
  #accepts(code: string): boolean {
    this.#locked = /^0+$/.test(code);
    return !this.#locked;
  }

  #press(keys: unknown): ToolOutput {
    if (!Array.isArray(keys) || keys.length < 1 || keys.length > 32) return refused('Send 1 to 32 keys.');
    if (this.#fails) return refused('The device did not take the key.');
    for (const key of keys) {
      if (key === 'delete') this.#typed = this.#typed.slice(0, -1);
      else if (key === 'return') this.#typed = '';
      else this.#typed += String(key);
      if (this.#typed.length === 6) {
        this.#accepts(this.#typed);
        this.#typed = '';
      }
    }
    // As a Mac does: only `status` asks the device, so this is the last known state.
    return this.#reply('sent', true);
  }

  #reply(result: string, locked: boolean | null = this.#locked): ToolOutput {
    return said(json({
      result, locked, saved: this.#saved, touch_id_available: true, saved_allowed: this.#allowed,
    }));
  }
}
