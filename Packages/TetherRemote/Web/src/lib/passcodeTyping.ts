// The end of a passcode that outlives its field. While someone types, the device can unlock, or a
// page elsewhere can answer the request: the field or the keypad goes away, and with Capture
// Keyboard on the remaining digits would be typed into an app on the device. They go nowhere
// instead, until the person pauses or clicks.

import { isEditableTarget } from './input.ts';

/** After a longer pause, a key is not the passcode's any more. */
export const PASSCODE_PAUSE_MS = 2000;

export class PasscodeTyping {
  #isOpen: (() => boolean) | null = null;
  #last = 0;
  readonly #now: () => number;

  constructor(now: () => number = () => performance.now()) { this.#now = now; }

  /** A key went into a passcode's field or keypad, which `isOpen` as long as it takes keys. */
  typed(isOpen: () => boolean): void {
    this.#isOpen = isOpen;
    this.#last = this.#now();
  }

  end(): void { this.#isOpen = null; }

  /** Whether what is typed at `target` now belongs to a passcode whose field has gone. */
  outlived(target: EventTarget | null): boolean {
    if (!this.#isOpen || this.#isOpen() || isEditableTarget(target)) return false;
    if (this.#now() - this.#last > PASSCODE_PAUSE_MS) {
      this.end();
      return false;
    }
    this.#last = this.#now();
    return true;
  }
}

/** Listens before anything else on the page: call it as the page loads. */
export function watchPasscodeTyping(typing = new PasscodeTyping()): PasscodeTyping {
  const drop = (event: Event) => {
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  window.addEventListener('keydown', (event) => {
    const field = event.target;
    if (field instanceof HTMLInputElement && field.type === 'password') {
      typing.typed(() => field.isConnected && !field.disabled);
      return;
    }
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key.length > 1 && !['Enter', 'Backspace', 'Delete'].includes(event.key)) return;
    if (typing.outlived(field)) drop(event);
  }, { capture: true });
  document.addEventListener('paste', (event) => { if (typing.outlived(event.target)) drop(event); }, { capture: true });
  window.addEventListener('pointerdown', () => typing.end(), { capture: true });
  return typing;
}
