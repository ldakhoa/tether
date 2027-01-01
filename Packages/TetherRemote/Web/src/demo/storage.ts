// The demo keeps the page's preferences in memory, never in the visitor's storage: the page reads
// and writes `localStorage` and `sessionStorage` as usual, and this module puts an in-memory
// stand-in in place of both before the page is loaded (storage the browser blocks, as in a
// third-party frame, makes no difference). It starts with what a browser paired with the demo
// host would hold, and with what the embedding page asked for in the address: the page's theme
// (`?theme=light|dark`) and the inspector tab it opens on (`?tab=<id>`, or `?tab=none` for the
// inspector closed). `?appearance=light|dark`, the devices' own appearance, is read by start.ts.

import { CLIENT_ID, CLIENT_NAME, HOST_ID, HOST_NAME, HOST_PUBLIC_KEY, IPHONE_ID, SELECTED_DEVICE_ID } from './identity.ts';
import { REQUEST_DEMOS, deviceForRequest, type RequestDemo } from './requests.ts';
import { UNLOCK_DEMOS, type UnlockDemo } from './unlock.ts';

/** `Storage`, in memory. */
export class MemoryStorage implements Storage {
  #items = new Map<string, string>();

  get length(): number { return this.#items.size; }
  key(index: number): string | null { return [...this.#items.keys()][index] ?? null; }
  getItem(key: string): string | null { return this.#items.get(String(key)) ?? null; }
  setItem(key: string, value: string): void { this.#items.set(String(key), String(value)); }
  removeItem(key: string): void { this.#items.delete(String(key)); }
  clear(): void { this.#items.clear(); }
}

function base64(bytes: Uint8Array): string {
  return btoa(String.fromCharCode(...bytes));
}

type Look = 'light' | 'dark';

function look(value: string | null): Look | null {
  return value === 'light' || value === 'dark' ? value : null;
}

/** The theme `?theme=light|dark` asks for, if any. */
export function requestedTheme(search = location.search): Look | null {
  return look(new URLSearchParams(search).get('theme'));
}

/**
 * The appearance the devices start in: `?appearance=light|dark`, else the page's theme from
 * `?theme`, else none (they follow the visitor's preference).
 */
export function requestedAppearance(search = location.search): Look | null {
  return look(new URLSearchParams(search).get('appearance')) ?? requestedTheme(search);
}

/** The inspector tab `?tab=` asks for: an id as `ToolsPanel.tsx` names its tabs, or `none`. */
export function requestedTab(search = location.search): string | null {
  const tab = new URLSearchParams(search).get('tab');
  return tab && /^[a-z]+$/.test(tab) ? tab : null;
}

/** How `?unlock=` asks for the Unlock keypad to be shown (`unlock.ts`), if it does. */
export function requestedUnlock(search = location.search): UnlockDemo | null {
  const asked = new URLSearchParams(search).get('unlock');
  return UNLOCK_DEMOS.find((name) => name === asked) ?? null;
}

/** What `?request=` asks for a device to need (`requests.ts`), if it does. */
export function requestedRequest(search = location.search): RequestDemo | null {
  const asked = new URLSearchParams(search).get('request');
  return REQUEST_DEMOS.find((name) => name === asked) ?? null;
}

/** What the embedding page can ask the demo to start with. */
export interface Seeds {
  theme?: Look | null;
  /** An inspector tab, opened with the inspector; `none` starts with the inspector closed. */
  tab?: string | null;
  /** The device to open on. */
  deviceId?: string;
  hostName?: string;
}

/** What the page's storage holds as the demo opens. */
export function seededStorage({ theme = null, tab = null, deviceId = SELECTED_DEVICE_ID, hostName = HOST_NAME }: Seeds = {}): MemoryStorage {
  const storage = new MemoryStorage();
  storage.setItem('tether.remote.v1', JSON.stringify({
    clientId: CLIENT_ID,
    clientName: CLIENT_NAME,
    privateKey: base64(new Uint8Array(32)),
    publicKey: base64(new Uint8Array(32)),
    hosts: {
      [HOST_ID]: { name: hostName, publicKey: base64(HOST_PUBLIC_KEY), pairedAt: '2026-01-01T00:00:00.000Z' },
    },
  }));
  // As if the visitor had chosen it on an earlier visit.
  storage.setItem('tether.remote.selectedDevice', deviceId);
  if (theme) storage.setItem('tether.remote.themeMode', theme);
  // An id the selected device does not offer falls back to the page's usual first tab.
  if (tab === 'none') storage.setItem('tether.remote.toolsOpen', 'false');
  else if (tab) storage.setItem('tether.remote.toolsTab', tab);
  return storage;
}

/** Puts in-memory storage in place of the browser's, for the whole page. */
export function installMemoryStorage(seeds?: Seeds): void {
  const request = requestedRequest();
  const local = seededStorage(seeds ?? {
    theme: requestedTheme(), tab: requestedTab(), deviceId: request ? deviceForRequest(request) : requestedUnlock() ? IPHONE_ID : SELECTED_DEVICE_ID,
  });
  for (const [name, value] of [['localStorage', local], ['sessionStorage', new MemoryStorage()]] as const) {
    Object.defineProperty(window, name, { value, configurable: true, enumerable: true, writable: false });
  }
}
