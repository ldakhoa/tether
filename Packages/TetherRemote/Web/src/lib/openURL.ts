// Open URL: a link typed on the page, opened on the device in whatever app the device chooses.

import { errorMessage } from '../types.ts';
import type { Device, RemoteResult } from '../types.ts';
import { replyText } from './tools.ts';
import { forPeople } from './wording.ts';

/** Why a link cannot be opened on `device` now, or null. */
export function openURLRefusal(device: Pick<Device, 'state'> | null | undefined): string | null {
  return device?.state === 'booted' ? null : 'Start a device to open a URL on it.';
}

/** What the page can say once the device took the link; it cannot know which screen opened. */
export function openedMessage(deviceName: string): string {
  return `${deviceName} accepted the URL.`;
}

/**
 * Opens what was typed on the device. Returns null when the device accepted it, and otherwise what
 * it, or Tether, said about it.
 */
export async function openURL(
  call: (deviceId: string, tool: string, args: Record<string, unknown>) => Promise<RemoteResult>,
  deviceId: string,
  typed: string,
): Promise<string | null> {
  try {
    // A pasted link often brings a space or a line break with it.
    replyText(await call(deviceId, 'open_url', { url: typed.trim() }), 'reply');
    return null;
  } catch (error) {
    return forPeople(errorMessage(error));
  }
}
