// The page's keyboard shortcuts for the toolbar's actions. An action the Mac app has in its menus
// keeps the Mac app's key equivalent. Every shortcut holds Command. A letter is matched as the
// layout types it, as the Mac app's menus do, and by the key's place where it types no Latin
// letter (with Option held, or on a layout such as Cyrillic).

import type { DeviceCapabilities } from '../types.ts';

export type ShortcutAction =
  | 'home' | 'screenshot' | 'record' | 'rotateLeft' | 'rotateRight' | 'openURL' | 'keyboard'
  | 'sidebar';

export interface Shortcut {
  code: string;
  control?: boolean;
  option?: boolean;
  shift?: boolean;
  /** As a tooltip writes it. */
  symbols: string;
}

export const SHORTCUTS: Record<ShortcutAction, Shortcut> = {
  home: { code: 'KeyH', shift: true, symbols: '⇧⌘H' },
  screenshot: { code: 'KeyS', symbols: '⌘S' },
  record: { code: 'KeyR', option: true, symbols: '⌥⌘R' },
  rotateLeft: { code: 'ArrowLeft', symbols: '⌘←' },
  rotateRight: { code: 'ArrowRight', symbols: '⌘→' },
  // The Mac app has no menu item for this. No browser takes Control-Command-U for itself.
  openURL: { code: 'KeyU', control: true, symbols: '⌃⌘U' },
  // Toggle Software Keyboard, the key Apple's simulators have long used for it.
  keyboard: { code: 'KeyK', symbols: '⌘K' },
  // Show Sidebar and Hide Sidebar, as in the Mac app and other Mac apps.
  sidebar: { code: 'KeyS', control: true, symbols: '⌃⌘S' },
};

export const SESSION_RECORD: Shortcut = { code: 'KeyY', shift: true, symbols: '⇧⌘Y' };

/** The shortcuts that act on the device, switched off on one someone else holds. */
export const ACTING_SHORTCUTS: ReadonlySet<ShortcutAction> = new Set<ShortcutAction>([
  'home', 'rotateLeft', 'rotateRight', 'openURL', 'keyboard',
]);

/**
 * The keys the stage takes for the clipboard while the device has the keyboard. Control stands
 * for Command on a keyboard without one (see `clipboardChord`).
 */
export const CLIPBOARD_SHORTCUTS = {
  // Brings what the device copies to this computer.
  copy: { code: 'KeyC', symbols: '⌘C' },
  cut: { code: 'KeyX', symbols: '⌘X' },
  // Types this computer's clipboard text on the device.
  paste: { code: 'KeyV', symbols: '⌘V' },
} as const satisfies Record<string, Shortcut>;

/** The page's text fields: while the caret is in one, a key is the field's. */
const TEXT_FIELDS = 'textarea, select, [contenteditable]:not([contenteditable="false"]), '
  + 'input:not([type]), input[type="text"], input[type="search"], input[type="url"], '
  + 'input[type="number"], input[type="password"], input[type="email"]';

/** A dialog over the page, which the keys belong to while it is there. */
export function hasOpenDialog(page: Pick<Document, 'querySelector'>): boolean {
  return page.querySelector('dialog[open], [aria-modal="true"]') !== null;
}

/** Whether what has the focus takes typing of its own, so the device must not have it. */
export function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  // Disabling a dialog's submit button can move focus to the body. Escape
  // and paste still belong to the open dialog until it closes.
  if (hasOpenDialog(target.ownerDocument)) return true;
  return target.isContentEditable || !!target.closest(
    'input, textarea, select, dialog[open], [role="checkbox"], [role="radio"], [role="switch"], [role="slider"], ' +
    '[role="combobox"], [role="listbox"], [role="menu"], button[aria-expanded]',
  );
}

export function shortcutFor(
  event: Pick<KeyboardEvent, 'code' | 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>,
  sessionRecording = false,
): ShortcutAction | null {
  if (!event.metaKey) return null;
  const code = /^[a-z]$/i.test(event.key) ? `Key${event.key.toUpperCase()}` : event.code;
  if (sessionRecording && code === SESSION_RECORD.code && event.shiftKey && !event.ctrlKey && !event.altKey) return 'record';
  const match = (Object.keys(SHORTCUTS) as ShortcutAction[]).find((action) => {
    const shortcut = SHORTCUTS[action];
    return shortcut.code === code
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
    dialog: hasOpenDialog(page),
  };
}

/**
 * What a shortcut does: `run` acts, `swallow` keeps the key from the browser and the device and
 * does nothing (a held key acts once), and `pass` leaves the key to whatever has it. Showing and
 * hiding the sidebar works from a text field or a dialog too.
 */
export function shortcutVerdict(
  action: ShortcutAction,
  event: { repeat: boolean },
  place: KeyboardPlace,
): 'run' | 'swallow' | 'pass' {
  if (action !== 'sidebar' && (place.typing || place.dialog)) return 'pass';
  return event.repeat ? 'swallow' : 'run';
}

/** What the toolbar can do at the moment, as its buttons are enabled. */
export interface ToolbarState {
  /** The toolbar is on the page: not over the grid or under the View Inspector. */
  shown: boolean;
  connected: boolean;
  /** The selected device is running. */
  booted: boolean;
  capabilities: Pick<DeviceCapabilities, 'buttons' | 'rotation'> | undefined;
  canRecord: boolean;
  canOpenURL: boolean;
  canToggleKeyboard: boolean;
  capturingScreenshot: boolean;
  recordingBusy: boolean;
}

/** Whether the action's shortcut does anything: not where its button is missing or disabled. */
export function shortcutAvailable(action: ShortcutAction, state: ToolbarState): boolean {
  if (action === 'sidebar') return true;
  if (!state.shown || !state.connected) return false;
  switch (action) {
    case 'home': return Boolean(state.capabilities?.buttons);
    case 'screenshot': return state.booted && !state.capturingScreenshot;
    case 'record': return state.canRecord && state.booted && !state.recordingBusy;
    case 'rotateLeft':
    case 'rotateRight': return Boolean(state.capabilities?.rotation);
    // With no running device the box says to start one.
    case 'openURL': return state.canOpenURL;
    case 'keyboard': return state.canToggleKeyboard && state.booted;
  }
}
