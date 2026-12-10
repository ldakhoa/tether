// Which text a device can be typed into with, so the page can say so itself: a `text` message has
// no reply, and a host that cannot type one drops it.

import type { Device } from '../types.ts';

/** Line breaks as the device's Return key, whatever the text came with. */
export function normalizeText(text: string): string {
  return text.replace(/\r\n?/g, '\n');
}

/** What a US keyboard types: the printable ASCII characters, Return and Tab. */
const US_KEYBOARD = /^[\x20-\x7e\n\t]$/;

/** The characters of `text`, as a reader sees them, that a US keyboard has no key for. */
export function untypeable(text: string): string[] {
  const found = new Set<string>();
  for (const { segment } of new Intl.Segmenter().segment(text)) {
    if (!US_KEYBOARD.test(segment)) found.add(segment);
  }
  return [...found];
}

const SHOWN_CHARACTERS = 5;

/** A character as it can be read in a sentence: one with nothing to see goes by its number. */
function named(character: string): string {
  if (!/^[\p{Z}\p{C}\p{M}]/u.test(character)) return `“${character}”`;
  return [...character].map((part) => `U+${part.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}`).join(' ');
}

/**
 * Why `text` cannot be typed on `device`, or null when it can. A simulator is typed into key by
 * key, as the Mac app does it: pasting would go through the simulator's pasteboard, which Xcode
 * keeps in step with the Mac's clipboard. Android and real devices type any text.
 */
export function typingRefusal(device: Pick<Device, 'kind'> | null | undefined, text: string): string | null {
  if (device?.kind !== 'simulator') return null;
  const refused = untypeable(text);
  if (!refused.length) return null;
  const shown = refused.slice(0, SHOWN_CHARACTERS).map(named).join(', ');
  const more = refused.length - SHOWN_CHARACTERS;
  return `Nothing was typed: a simulator takes only the characters of a US keyboard, not ${shown}`
    + `${more > 0 ? ` and ${more} more` : ''}. Pasting them would go through the simulator’s pasteboard, `
    + 'which Xcode syncs to the Mac’s clipboard.';
}
