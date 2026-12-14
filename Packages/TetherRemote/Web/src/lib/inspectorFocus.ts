export function inspectorFocus(page: Document): Element | null {
  const active = page.activeElement;
  return active?.closest('#tools') ? active : null;
}

export function restoreInspectorFocus(page: Document, previous: Element | null) {
  if (!previous || (page.activeElement !== previous && page.activeElement !== page.body)) return;
  if (previous.isConnected && !previous.matches(':disabled') && !previous.closest('[hidden], [inert]')) return;
  if (page.querySelector('dialog[open], [aria-modal="true"]')) return;
  for (const selector of ['#tools [role="tab"][aria-selected="true"]', '#button-tools', '#button-more-actions', '#stage']) {
    const target = page.querySelector<HTMLElement>(selector);
    if (!target || target.matches(':disabled') || target.closest('[hidden], [inert]') || !target.getClientRects().length) continue;
    target.focus({ preventScroll: true });
    if (page.activeElement === target) return;
  }
}
