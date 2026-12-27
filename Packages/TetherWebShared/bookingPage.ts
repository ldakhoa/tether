// Pass a single dashboard selection to the usual device page in this tab. Only a random
// reference appears in the fragment, never the booking, token id or selected device.
const KEY = 'tether.fleet.openScreen';
export const BOOKED = '/booked/';

export function openBooking(storage: Storage, path: string, reference: string): string {
  storage.setItem(KEY, JSON.stringify({ path, reference }));
  return BOOKED + '#' + reference;
}

// A bookmark, a reload or a link sent by another person cannot attach on its own.
export function takeBooking(storage: Storage, hash: string): string | null {
  try {
    const entry = JSON.parse(storage.getItem(KEY) ?? 'null');
    if (!entry?.reference || '#' + entry.reference !== hash) return null;
    storage.removeItem(KEY);
    return typeof entry.path === 'string' &&
      /^\/api\/account\/bookings\/[\w-]+\/[\w-]+\/screen\?sessionId=[\w%.-]+&revision=[\w%.-]+$/.test(entry.path)
      ? entry.path : null;
  } catch { return null; }
}
