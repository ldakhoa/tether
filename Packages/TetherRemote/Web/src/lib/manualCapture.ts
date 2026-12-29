import { hostAction } from './fleetIntent.ts';
import { FlowCapture } from './flowCapture.ts';

type Target = { path: string; member?: string; device?: string; session?: string };
type Draft = { id: number; target: Target; context: string; capture: FlowCapture; expires: number };
export type ActiveCapture = { draft: Draft; check: () => Promise<boolean>; valid: () => boolean; close: () => void };

export function sameTarget(held: Target, next: Target, recovering = false) {
  // A dropped stream temporarily removes the device and session from the page.
  // It never changes the signed-in member or the host route.
  return held.path === next.path && held.member === next.member
    && (held.device === next.device || (recovering && !next.device))
    && (held.session === next.session || (recovering && !next.session));
}

/** One tab's in-memory recording. Only the hub can confirm continuity of the grant. */
export class ManualCapture {
  #sequence = 0;
  #draft?: Draft;
  #dismissed?: string;

  watch(target: Target, recovering: boolean, eligible: () => boolean, publish: (active: ActiveCapture | null) => void) {
    const { member, device, session } = target;
    const controller = new AbortController();
    const { signal } = controller;
    let active: ActiveCapture | null = null;
    let pending: Promise<boolean> | undefined;
    let expiry: ReturnType<typeof setTimeout> | undefined;
    let interval: ReturnType<typeof setInterval> | undefined;
    const stop = () => {
      controller.abort();
      clearTimeout(expiry);
      clearInterval(interval);
    };
    const hide = () => {
      active = null;
      publish(null);
    };
    const discard = () => {
      clearTimeout(expiry);
      this.#draft = undefined;
      hide();
    };
    const suspend = () => {
      hide();
      const held = this.#draft;
      if (!held) return;
      held.capture.screenChanged();
      // Repeated failures, polls and socket retries must never extend the window.
      if (!held.expires) held.expires = Date.now() + 30_000;
      clearTimeout(expiry);
      expiry = setTimeout(() => {
        if (!signal.aborted && this.#draft === held && held.expires) discard();
      }, Math.max(0, held.expires - Date.now()));
    };

    if (this.#draft && !sameTarget(this.#draft.target, target, recovering)) this.#draft = undefined;
    // Only a suspended draft may cross subscriptions. A new control token
    // without an intervening disconnect means the previous owner lost control.
    if (recovering || this.#draft?.expires) suspend();
    else discard();
    if (recovering || !member || !device || !session) return stop;

    const validate = async () => {
      if (signal.aborted) return false;
      if (!eligible()) { discard(); return false; }
      const previous = this.#draft;
      let result;
      try {
        result = await hostAction('capture', { member, device, session },
          AbortSignal.any([signal, AbortSignal.timeout(6000)]));
      } catch (error) {
        // A fetch can lose its connection before the WebSocket notices. Hide the
        // draft immediately. A refusal, sign-out or malformed reply ends it.
        if (!signal.aborted) {
          if (error instanceof TypeError || (error instanceof DOMException && error.name === 'TimeoutError')) suspend();
          else discard();
        }
        return false;
      }
      if (signal.aborted) return false;
      if (!eligible() || result?.enabled !== true || typeof result.context !== 'string' || !result.context.trim()) {
        discard();
        this.#dismissed = undefined;
        return false;
      }
      if (this.#dismissed === result.context) return false;
      this.#dismissed = undefined;
      if (previous && this.#draft === previous && previous.context === result.context
          && (!previous.expires || previous.expires > Date.now())) {
        clearTimeout(expiry);
        previous.expires = 0;
        reveal(previous);
        return true;
      }
      // A new grant starts empty. Never carry an editor action across grants.
      this.#draft = { id: ++this.#sequence, target, context: result.context, capture: new FlowCapture(true), expires: 0 };
      reveal(this.#draft);
      return false;
    };
    const check = () => pending ??= validate().finally(() => { pending = undefined; });
    const reveal = (draft: Draft) => {
      if (active?.draft === draft) return;
      const current = () => !signal.aborted && active === recording && eligible();
      const recording: ActiveCapture = {
        draft, valid: current,
        check: async () => current() && await check() && current(),
        close: () => {
          if (!current()) return;
          this.#dismissed = draft.context;
          discard();
        },
      };
      active = recording;
      publish(recording);
    };
    void check();
    interval = setInterval(check, 3000);
    return stop;
  }
}
