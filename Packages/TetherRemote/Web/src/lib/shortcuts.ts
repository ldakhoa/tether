// The page's keyboard shortcuts for the toolbar's actions. An action the Mac app has in its menus
// keeps the Mac app's key equivalent. Every shortcut holds Command and is matched by the key's
// place on the keyboard, so it works on any layout.

export type ShortcutAction = 'openURL';

export interface Shortcut {
  code: string;
  control?: boolean;
  option?: boolean;
  shift?: boolean;
  /** As a tooltip writes it. */
  symbols: string;
}

export const SHORTCUTS: Record<ShortcutAction, Shortcut> = {
  // The Mac app has no menu item for this. No browser takes Control-Command-U for itself.
  openURL: { code: 'KeyU', control: true, symbols: '⌃⌘U' },
};

/** The page's text fields: while the caret is in one, a key is the field's. */
const TEXT_FIELDS = 'textarea, select, [contenteditable]:not([contenteditable="false"]), '
  + 'input:not([type]), input[type="text"], input[type="search"], input[type="url"], '
  + 'input[type="number"], input[type="password"], input[type="email"]';

/** A dialog over the page, which the keys belong to while it is there. */
const DIALOGS = 'dialog[open], [aria-modal="true"]';

export function shortcutFor(
  event: Pick<KeyboardEvent, 'code' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>,
): ShortcutAction | null {
  if (!event.metaKey) return null;
  const match = (Object.keys(SHORTCUTS) as ShortcutAction[]).find((action) => {
    const shortcut = SHORTCUTS[action];
    return shortcut.code === event.code
      && Boolean(shortcut.control) === event.ctrlKey
      && Boolean(shortcut.option) === event.altKey
      && Boolean(shortcut.shift) === event.shiftKey;
  });
  return match ?? null;
}

/** Where the keyboard is when a shortcut is pressed. */
export interface KeyboardPlace {
  /** The caret is in one of the page's own text fields. */
  typing: boolean;
  /** A dialog is open. */
  dialog: boolean;
}

export function keyboardPlace(target: EventTarget | null, page: Pick<Document, 'querySelector'>): KeyboardPlace {
  const element = target as Partial<Element> | null;
  return {
    typing: Boolean(element?.closest?.(TEXT_FIELDS)),
    dialog: page.querySelector(DIALOGS) !== null,
  };
}

/**
 * What a shortcut does: `run` acts, `swallow` keeps the key from the browser and the device and
 * does nothing (a held key acts once), and `pass` leaves the key to whatever has it.
 */
export function shortcutVerdict(event: { repeat: boolean }, place: KeyboardPlace): 'run' | 'swallow' | 'pass' {
  if (place.typing || place.dialog) return 'pass';
  return event.repeat ? 'swallow' : 'run';
}
