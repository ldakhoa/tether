type Shortcut = Pick<KeyboardEvent, 'key' | 'altKey' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'defaultPrevented' | 'isComposing'>;

export function listMove(event: Shortcut, fromSearch: boolean, enabled = true) {
  if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return null;
  if (event.key === 'ArrowDown') return fromSearch ? 'first' : 'next';
  if (event.key === 'ArrowUp') return fromSearch ? 'last' : 'previous';
  if (fromSearch) return null;
  if (enabled && event.key === 'j') return 'next';
  if (enabled && event.key === 'k') return 'previous';
  switch (event.key) {
    case 'Home': return 'first';
    case 'End': return 'last';
    case 'Escape': case '/': return 'search';
    default: return null;
  }
}

function visible(element: HTMLElement, dialog: Element | null) {
  return element.closest('dialog') === dialog && !element.matches(':disabled, [aria-disabled="true"]')
    && !element.closest('[inert], [hidden], details:not([open])') && element.getClientRects().length > 0;
}

function field(dialog: Element | null, group: string) {
  return Array.from((dialog ?? document).querySelectorAll<HTMLInputElement>('[data-list-search]'))
    .find(input => input.dataset.listSearch === group && visible(input, dialog));
}

function focus(control: HTMLElement) {
  control.focus({ preventScroll: true });
  (control.closest('[role="listitem"], article') ?? control).scrollIntoView({ block: 'nearest' });
}

export function navigateList(event: KeyboardEvent, enabled: boolean) {
  const target = event.target;
  if (!(target instanceof HTMLElement) || document.querySelector('[role="menu"], [role="dialog"], [role="alertdialog"]')) return;
  const dialog = target.closest('dialog[open]');
  if (!dialog && document.querySelector('dialog[open]')) return;
  const search = target.dataset.listSearch;
  const move = listMove(event, !!search, enabled);
  if (!move) return;
  const group = search ?? target.dataset.listItem;
  if (!group) {
    if (event.key !== '/' || target.isContentEditable || target.closest('input, textarea, select, [role="textbox"], [role="combobox"]')) return;
  }
  let destination: HTMLElement | undefined;
  if (move === 'search') destination = field(dialog, event.key === '/' ? 'main' : group ?? 'main');
  else {
    if (!group) return;
    const rows = Array.from((dialog ?? document).querySelectorAll<HTMLElement>('[data-list-item]'))
      .filter(row => row.dataset.listItem === group && visible(row, dialog));
    const index = rows.indexOf(target);
    if (!search && index < 0) return;
    if (move === 'first') destination = rows[0];
    if (move === 'last') destination = rows.at(-1);
    if (move === 'previous') destination = rows[index - 1] ?? field(dialog, group);
    if (move === 'next') destination = rows[index + 1] ?? target;
  }
  if (!destination) return;
  event.preventDefault();
  if (destination !== target) focus(destination);
}

export function recoverListFocus(previous: HTMLElement) {
  if (previous.isConnected || document.activeElement !== document.body || document.querySelector('dialog[open], [role="menu"]')) return;
  const group = previous.dataset.listItem ?? 'main';
  const replacement = Array.from(document.querySelectorAll<HTMLElement>('[data-list-key]')).find(control =>
    control.dataset.listKey === previous.dataset.listKey && visible(control, null));
  const destination = replacement ?? field(null, group);
  if (destination) focus(destination);
}
