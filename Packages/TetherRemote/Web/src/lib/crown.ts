// The Digital Crown of an Apple Watch, turned from the page: scrolling over a watch's screen,
// or ⌘↑ and ⌘↓, turns it with `rotate_crown`, as in Tether on the Mac.

/**
 * Crown units that move a watchOS list by one row. watchOS Settings moved exactly one row for 33
 * units whether they were spread over 64, 100 or 150 ms.
 */
export const CROWN_UNITS_PER_ROW = 33;
/** The height of a watchOS list row, in device points (Settings rows are 63.5). */
export const CROWN_ROW_HEIGHT = 63.5;
/**
 * How long each turn takes. watchOS reads the crown's speed, not just how far it went, so a turn
 * sent as one jump barely moves a list; turns that pile up meanwhile go out together.
 */
export const CROWN_TURN_MS = 64;
/** ⌘↑ or ⌘↓: one row, a little slower so a held key reads as separate rows. */
export const CROWN_KEY_TURN_MS = 150;

export interface CrownTurn {
  amount: number;
  durationMs: number;
}

/**
 * The turn for a vertical wheel movement over a watch's screen. A wheel that reports lines turns
 * about one row per line; pixels (a trackpad, or Chrome's mouse wheel) turn in proportion, so
 * content keeps pace with the fingers. `scale` is page pixels per device point. Scrolling down
 * (positive `deltaY`, toward the end of a list) turns the crown toward the end of a list, which
 * is a positive amount.
 */
export function crownTurnForWheel(deltaY: number, deltaMode: number, scale: number, pageHeight = 0): CrownTurn | null {
  if (!(scale > 0) || !Number.isFinite(deltaY) || deltaY === 0) return null;
  let rows: number;
  if (deltaMode === 1) rows = deltaY;
  else if (deltaMode === 2) rows = (deltaY * pageHeight) / scale / CROWN_ROW_HEIGHT;
  else rows = deltaY / scale / CROWN_ROW_HEIGHT;
  const amount = rows * CROWN_UNITS_PER_ROW;
  if (!Number.isFinite(amount) || amount === 0) return null;
  return { amount, durationMs: CROWN_TURN_MS };
}

/** ⌘↑ (`up`) or ⌘↓: one row toward the end or the start of a list. */
export function crownTurnForKey(up: boolean): CrownTurn {
  return { amount: up ? CROWN_UNITS_PER_ROW : -CROWN_UNITS_PER_ROW, durationMs: CROWN_KEY_TURN_MS };
}

/**
 * Sends crown turns one call at a time. Turns that arrive while a call is under way are added
 * together and go out as one turn over the longest of their times, so the crown keeps up with the
 * wheel instead of replaying every notch. A turn for another device drops what was waiting.
 */
export class CrownTurner {
  #call: (deviceId: string, turn: CrownTurn) => Promise<unknown>;
  #onError: ((error: unknown) => void) | undefined;
  #busy = false;
  #waiting: { deviceId: string; turn: CrownTurn } | null = null;

  constructor(call: (deviceId: string, turn: CrownTurn) => Promise<unknown>, onError?: (error: unknown) => void) {
    this.#call = call;
    this.#onError = onError;
  }

  turn(deviceId: string, turn: CrownTurn): void {
    const waiting = this.#waiting;
    if (waiting && waiting.deviceId === deviceId) {
      waiting.turn = {
        amount: waiting.turn.amount + turn.amount,
        durationMs: Math.max(waiting.turn.durationMs, turn.durationMs),
      };
    } else {
      this.#waiting = { deviceId, turn: { ...turn } };
    }
    if (!this.#busy) void this.#drain();
  }

  async #drain(): Promise<void> {
    this.#busy = true;
    try {
      while (this.#waiting) {
        const { deviceId, turn } = this.#waiting;
        this.#waiting = null;
        // Turns that cancel each other out send nothing.
        if (Math.abs(turn.amount) < 0.5) continue;
        try {
          await this.#call(deviceId, { amount: Math.round(turn.amount * 10) / 10, durationMs: turn.durationMs });
        } catch (error) {
          this.#waiting = null;
          this.#onError?.(error);
        }
      }
    } finally {
      this.#busy = false;
    }
  }
}

/** Whether the page turns this device's crown: an Apple Watch, with `rotate_crown` offered. */
export function hasDigitalCrown(device: { platform: string } | null | undefined, toolNames: Iterable<string>): boolean {
  if (device?.platform !== 'watchOs') return false;
  for (const name of toolNames) if (name === 'rotate_crown') return true;
  return false;
}

/** The `rotate_crown` arguments for a turn. */
export function rotateCrownArguments(turn: CrownTurn): { amount: number; duration_ms: number } {
  return { amount: turn.amount, duration_ms: Math.round(turn.durationMs) };
}
