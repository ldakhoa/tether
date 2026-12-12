/**
 * How often, at most, a new fold is asked of Tether while the hinge slider moves. Tether eases
 * the hinge toward the newest angle over about a fifth of a second, so more than this adds
 * messages without making the device follow any closer.
 */
export const FOLD_SEND_INTERVAL_MS = 33;

export interface FoldSenderOptions<Request> {
  /** Asks Tether for the fold; settles when Tether answers it. */
  send(request: Request): Promise<unknown>;
  /** Called when Tether refuses a fold or the connection fails it. */
  failed(request: Request, error: unknown): void;
  /** Called when every fold asked for has been answered and none waits to be sent. */
  idle(): void;
  now?: () => number;
  setTimer?: (run: () => void, ms: number) => unknown;
  clearTimer?: (timer: unknown) => void;
}

/**
 * Sends the folds a person asks for without waiting for the device to finish the one before.
 *
 * Tether stops a fold still under way when a newer one arrives for the same device and carries
 * the hinge on from where it is, so a dragged slider is followed as it moves. Waiting for each
 * answer instead would hold every new angle back until the device had settled on the last one
 * and lit its screen. Only the pace is limited here: of the angles asked for between two sends,
 * the newest goes out.
 */
export class FoldSender<Request> {
  readonly #options: FoldSenderOptions<Request>;
  readonly #now: () => number;
  #queued: Request | null = null;
  #unanswered = 0;
  #lastSentMs = -Infinity;
  #timer: unknown = null;

  constructor(options: FoldSenderOptions<Request>) {
    this.#options = options;
    this.#now = options.now ?? (() => performance.now());
  }

  /** The fold waiting to be sent, if any. */
  get queued(): Request | null {
    return this.#queued;
  }

  request(request: Request): void {
    this.#queued = request;
    this.#pump();
  }

  /** Forgets a fold not yet sent, for a device that is no longer shown. */
  cancel(): void {
    this.#queued = null;
    this.#clearTimer();
    if (this.#unanswered === 0) this.#options.idle();
  }

  #pump(): void {
    if (this.#queued === null || this.#timer !== null) return;
    const wait = this.#lastSentMs + FOLD_SEND_INTERVAL_MS - this.#now();
    if (wait > 0) {
      const setTimer = this.#options.setTimer ?? ((run, ms) => setTimeout(run, ms));
      this.#timer = setTimer(() => {
        this.#timer = null;
        this.#pump();
      }, wait);
      return;
    }
    const request = this.#queued;
    this.#queued = null;
    this.#lastSentMs = this.#now();
    this.#unanswered += 1;
    let answer: Promise<unknown>;
    try {
      answer = this.#options.send(request);
    } catch (error) {
      answer = Promise.reject(error);
    }
    answer
      .catch((error: unknown) => this.#options.failed(request, error))
      .finally(() => {
        this.#unanswered -= 1;
        if (this.#unanswered === 0 && this.#queued === null) this.#options.idle();
      });
  }

  #clearTimer(): void {
    if (this.#timer === null) return;
    (this.#options.clearTimer ?? ((timer) => clearTimeout(timer as ReturnType<typeof setTimeout>)))(this.#timer);
    this.#timer = null;
  }
}
