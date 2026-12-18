/**
 * A dialog that closes hands focus back to the control that opened it. The browser does that itself
 * only when that control still has focus at the moment the dialog opens. A button that disables
 * itself while its request runs (Create Link, Save) has already lost focus by then, so closing the
 * dialog leaves focus on the page, and the next Tab starts again from the top.
 */

export interface Opener {
  isConnected: boolean;
  matches(selector: string): boolean;
  getClientRects(): ArrayLike<unknown>;
}

/** Whether focus should go back to `opener`: it is still there, usable, and focus has nowhere else. */
export function returnsFocus(opener: Opener | undefined, active: unknown, body: unknown, anotherDialogOpen: boolean): boolean {
  if (!opener || anotherDialogOpen || !opener.isConnected || opener.matches(':disabled') || !opener.getClientRects().length) return false;
  return active === null || active === undefined || active === body;
}

/**
 * Remembers the control a person activated with focus on it, and returns focus to it when the dialog
 * it opened closes with focus lost. A control that never had focus (a touch tap in Safari does not
 * focus a button) is left to the browser.
 */
export function keepDialogOpeners(page: Document = document) {
  let activated: HTMLElement | null = null;
  const openers = new WeakMap<HTMLDialogElement, HTMLElement>();
  page.addEventListener('click', event => {
    const control = event.target instanceof Element ? event.target.closest<HTMLElement>('button, a[href], summary, [role="button"]') : null;
    activated = control && control === page.activeElement && !control.closest('dialog') ? control : null;
  }, true);
  page.addEventListener('focusin', event => {
    // Focus moving into the dialog that is opening is not the person moving on.
    if (event.target !== activated && !(event.target instanceof Element && event.target.closest('dialog[open]'))) activated = null;
  }, true);
  new MutationObserver(records => {
    for (const { target } of records) {
      if (target instanceof HTMLDialogElement && target.open && activated && !openers.has(target)) openers.set(target, activated);
    }
  }).observe(page, { subtree: true, attributes: true, attributeFilter: ['open'] });
  // `close` does not bubble, so listen while it travels down.
  page.addEventListener('close', event => {
    const dialog = event.target;
    if (!(dialog instanceof HTMLDialogElement)) return;
    const opener = openers.get(dialog);
    openers.delete(dialog);
    if (returnsFocus(opener, page.activeElement, page.body, !!page.querySelector('dialog[open]'))) opener!.focus();
  }, true);
}
