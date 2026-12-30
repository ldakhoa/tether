// Shared by Live and the preview host. Only the display's source differs.
import type { Posture } from '../types.ts';

/** How long a foldable takes to go from closed to flat open, as a hand opens it. */
export const FOLD_MS = 700;
/** The rate of the hinge's reports while a foldable folds. */
const FOLD_FPS = 30;
/** The angles of the postures the page's buttons ask for. */
export const POSTURE_ANGLES: Record<Posture, number> = { closed: 0, halfOpen: 130, open: 180 };
/** A foldable uses its inner display from this angle up, and its cover display from the next down. */
const INNER_FROM = 40;
const COVER_FROM = 20;
/**
 * While the page draws the 3D model, a fold that ends on the other display switches to it this long
 * after it begins, as a simulator does once its posture is set, and the model turns the body from
 * the fold's start, as a host's does.
 */
const MODEL_SWITCH_MS = 50;

/** A fold under way: the hinge moving from one angle to another, as a hand moves it. */
interface Fold {
  from: number;
  to: number;
  start: number;
  duration: number;
  timer: ReturnType<typeof setTimeout> | undefined;
  /**
   * With the 3D model, the display the fold shows (inner or not) whatever the hinge's angle: its
   * starting display, then the one it ends on from a moment after it begins.
   */
  inner?: boolean;
  switchTimer?: ReturnType<typeof setTimeout>;
  done: () => void;
}

interface Hooks {
  transitions(): boolean;
  modelComing(target: number): Promise<void> | null;
  modelPlays(): boolean;
  started(degrees: number, fromRest: boolean): void;
  changed(switched: boolean): void;
}

export class DuoHinge {
  hingeAngle: number;
  displayRevision = 0;
  #inner: boolean;
  #hooks: Hooks;
  #fold: Fold | null = null;

  constructor(hooks: Hooks, inner = true, angle = POSTURE_ANGLES.open) {
    this.#hooks = hooks;
    this.#inner = inner;
    this.hingeAngle = angle;
  }

  get inner(): boolean { return this.#inner; }
  get folding(): boolean { return this.#fold !== null; }

  /** The posture the page's fold controls show, from the hinge's angle. */
  get posture(): Posture {
    return this.hingeAngle <= 5 ? 'closed' : this.hingeAngle >= 175 ? 'open' : 'halfOpen';
  }

  /** The `postureChanged` event for one of this foldable's streams. */
  postureEvent(streamId: number): Record<string, unknown> {
    return {
      type: 'postureChanged', streamId, posture: this.posture, hingeAngle: Math.round(this.hingeAngle * 10) / 10,
      settable: ['closed', 'halfOpen', 'open'], angleSettable: true, displayRevision: this.displayRevision,
    };
  }

  /**
   * Folds a foldable to an angle, moving the hinge as a hand does (at once without transitions).
   * A newer fold takes over from one under way, which then ends where it got to. Resolves when
   * the hinge reaches the angle or another fold takes over.
   *
   * A fold from rest asked for while the page's 3D model is still loading waits for it (see
   * `DemoHost.modelComing`), so that the fold plays in 3D and not as a jump between displays.
   */
  fold(degrees: number): Promise<void> {
    const coming = this.#fold === null ? this.#hooks.modelComing(degrees) : null;
    if (!coming) {
      this.#wantedFold = null;
      return this.#foldNow(degrees);
    }
    const wanted = { degrees };
    this.#wantedFold = wanted;
    return coming.then(() => {
      if (this.#wantedFold !== wanted) return;
      this.#wantedFold = null;
      return this.#foldNow(degrees);
    });
  }

  /** A fold waiting for the 3D model; a newer one replaces it. */
  #wantedFold: { degrees: number } | null = null;

  #foldNow(degrees: number): Promise<void> {
    const to = Math.min(180, Math.max(0, degrees));
    const fromRest = this.#fold === null;
    this.#fold?.done();
    return new Promise((resolve) => {
      const from = this.hingeAngle;
      const duration = this.#hooks.transitions() ? Math.abs(to - from) / 180 * FOLD_MS : 0;
      const fold: Fold = {
        from, to, start: performance.now(), duration, timer: undefined,
        done: () => {
          clearTimeout(fold.timer);
          clearTimeout(fold.switchTimer);
          if (this.#fold === fold) this.#fold = null;
          resolve();
        },
      };
      this.#fold = fold;
      this.#hooks.started(to, fromRest);
      if (duration > 0 && this.#hooks.modelPlays()) {
        // The display the fold ends on, as the model decides it, is the one shown throughout: the
        // fold's own display at once, the other one a moment after the fold begins.
        const inner = to >= INNER_FROM ? true : to <= COVER_FROM ? false : this.#inner;
        fold.inner = this.#inner;
        if (inner !== this.#inner) {
          fold.switchTimer = setTimeout(() => {
            if (this.#fold !== fold) return;
            fold.inner = inner;
            this.#setHinge(this.hingeAngle);
          }, MODEL_SWITCH_MS);
        }
      }
      const step = () => {
        if (this.#fold !== fold) return;
        const progress = duration > 0 ? Math.min(1, (performance.now() - fold.start) / duration) : 1;
        // Ease in and out, as a hinge starts and stops.
        const eased = progress < 0.5 ? 2 * progress * progress : 1 - (-2 * progress + 2) ** 2 / 2;
        this.#setHinge(from + (to - from) * eased);
        if (progress >= 1) fold.done();
        else fold.timer = setTimeout(step, 1000 / FOLD_FPS);
      };
      step();
    });
  }

  /** Moves the hinge, switching displays past the thresholds, and tells the streams. */
  #setHinge(angle: number): void {
    this.hingeAngle = angle;
    const inner = this.#fold?.inner ?? (angle >= INNER_FROM ? true : angle <= COVER_FROM ? false : this.#inner);
    const switched = inner !== this.#inner;
    if (switched) {
      this.#inner = inner;
      this.displayRevision += 1;
    }
    this.#hooks.changed(switched);
  }
}
