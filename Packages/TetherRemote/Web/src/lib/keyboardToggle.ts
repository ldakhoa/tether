// Toggle Software Keyboard: shows or hides the on-screen keyboard of an iPhone or iPad simulator,
// which may otherwise stay away because a simulator takes the Mac's keyboard as attached.

import { errorMessage } from '../types.ts';
import type { Device, RemoteResult } from '../types.ts';
import { replyText } from './tools.ts';
import { forPeople } from './wording.ts';

/** How long the page waits for the device before it says nothing came back. */
export const KEYBOARD_TIMEOUT_MS = 8000;

/** Whether the device's keyboard can be toggled: an iPhone or iPad simulator, on a host that
 *  offers the tool. */
export function canToggleKeyboard(
  device: Pick<Device, 'kind' | 'platform'> | null | undefined,
  tools: ReadonlySet<string>,
): boolean {
  return tools.has('toggle_keyboard') && device?.kind === 'simulator'
    && (device.platform === 'ios' || device.platform === 'ipadOs');
}

export function keyboardTimeoutMessage(deviceName: string): string {
  return `${deviceName} has not answered. As far as this page can tell, its keyboard is where it was.`;
}

/**
 * Toggles the keyboard and says what happened. A device that stays silent is reported after
 * `KEYBOARD_TIMEOUT_MS`, and an answer that arrives after that is still passed on, since the
 * keyboard may have moved.
 */
export async function toggleKeyboard(
  call: (deviceId: string, tool: string, args: Record<string, unknown>) => Promise<RemoteResult>,
  device: Pick<Device, 'id' | 'name'>,
  say: (message: string) => void,
): Promise<void> {
  const late = setTimeout(() => say(keyboardTimeoutMessage(device.name)), KEYBOARD_TIMEOUT_MS);
  try {
    const answer = replyText(await call(device.id, 'toggle_keyboard', {}), 'keyboard reply').trim();
    if (answer) say(forPeople(answer));
  } catch (error) {
    say(forPeople(errorMessage(error)));
  } finally {
    clearTimeout(late);
  }
}
