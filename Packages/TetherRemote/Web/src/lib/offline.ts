// Take Offline and Bring Online, without the DOM: who the button can act on and why not, what it
// says, and how one change is followed until the device has answered.
//
// The state shown is the one the device last reported, never one the page assumes. On Android it
// is airplane mode, the device's own setting, which outlives the page and a restart. An iPhone or
// iPad, simulated or real, has no way to do it that would be true, so the button is there with the
// reason and does nothing.

import type { Device } from '../types.ts';

export const SETTINGS_READ_TOOL = 'get_device_settings';
export const SETTINGS_SET_TOOL = 'set_device_setting';
export const AIRPLANE_SETTING = 'airplane_mode';

/** How long a change may go unanswered before the page says it cannot tell that anything changed. */
export const OFFLINE_LATE_MS = 8_000;

export const SIMULATOR_REASON =
  'A simulator uses the Mac’s network connection. Cutting it off needs a system network extension, which Tether does not have.';
export const REAL_APPLE_REASON =
  'Tether cannot switch a real iPhone’s or iPad’s network. Use Airplane Mode in Control Center on the device.';
const NOT_REPORTED_REASON = 'This host does not report the device’s airplane mode.';

/** What a device said about its network. */
export interface NetworkState {
  /** Airplane mode; null when the device did not say. */
  airplane: boolean | null;
  /** Wi-Fi is on although airplane mode is, so the device is still on the network. */
  wifiOn: boolean;
  /** Why airplane mode cannot be changed; null when it can. */
  reason: string | null;
}

/** The network part of a `get_device_settings` answer in JSON. */
export function networkFrom(text: string): NetworkState {
  const unreadable = { airplane: null, wifiOn: false, reason: NOT_REPORTED_REASON };
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return unreadable;
  }
  if (!data || typeof data !== 'object') return unreadable;
  const { settings, wifiOnInAirplaneMode, readError } = data as {
    settings?: Record<string, { value?: unknown; supported?: unknown; reason?: unknown } | undefined>;
    wifiOnInAirplaneMode?: unknown;
    readError?: unknown;
  };
  const entry = settings?.[AIRPLANE_SETTING];
  if (!entry) return unreadable;
  const reason = entry.supported === true
    ? null
    : typeof entry.reason === 'string' && entry.reason ? entry.reason
    : typeof readError === 'string' && readError ? readError : NOT_REPORTED_REASON;
  return {
    airplane: typeof entry.value === 'boolean' ? entry.value : null,
    wifiOn: wifiOnInAirplaneMode === true,
    reason,
  };
}

/** Whether the page asks the host about this device's network at all: only an Android device that
 *  is running can answer, and a read is listed in the activity, so no other device is asked. */
export function readsNetwork(device: Device, tools: ReadonlySet<string>): boolean {
  return device.platform === 'android' && device.state === 'booted'
    && tools.has(SETTINGS_READ_TOOL) && tools.has(SETTINGS_SET_TOOL);
}

export interface OfflineControl {
  label: 'Take Offline' | 'Bring Online';
  /** What a click asks for: true takes the device offline. */
  take: boolean;
  /** Airplane mode is on. */
  pressed: boolean;
  /** A change is on its way. */
  waiting: boolean;
  /** Why a click changes nothing; null when it does. */
  unavailable: string | null;
  tooltip: string;
}

/** The button for the selected device: none without a device, or on a host that cannot change
 *  settings. `state` is undefined while the device has not been asked yet. */
export function offlineControl(
  device: Device | null | undefined,
  tools: ReadonlySet<string>,
  state: NetworkState | undefined,
  waiting: boolean,
): OfflineControl | null {
  if (!device || !tools.has(SETTINGS_READ_TOOL) || !tools.has(SETTINGS_SET_TOOL)) return null;
  const pressed = device.platform === 'android' && state?.airplane === true;
  const label = pressed ? 'Bring Online' : 'Take Offline';
  const control = (unavailable: string | null, tooltip = unavailable ?? label): OfflineControl =>
    ({ label, take: !pressed, pressed, waiting, unavailable, tooltip });

  if (device.platform !== 'android') {
    return control(device.kind === 'physical' ? REAL_APPLE_REASON : SIMULATOR_REASON);
  }
  if (device.state !== 'booted') return control('The device is not running.');
  if (waiting) return control('Waiting for the device to answer.');
  if (!state) return control('Reading the device’s network state…');
  if (state.reason) return control(state.reason);
  if (state.airplane === null) return control('The device has not said whether it is offline.');
  if (!pressed) return control(null, 'Take Offline: turns on the device’s airplane mode.');
  return control(null, state.wifiOn
    ? 'Airplane mode is on but Wi-Fi is too, so the device is still on the network. Click to turn airplane mode off.'
    : 'Bring Online: the device is in airplane mode, and stays so through a restart until turned off.');
}

/** What to say once the device has answered a change: from what it reports now, or, when that
 *  could not be read, from the error the change ended in. */
export function outcome(name: string, take: boolean, state: NetworkState | null, error: string | null): string {
  const airplane = state?.airplane ?? null;
  if (airplane === take) {
    if (!take) return `“${name}” is back online.`;
    return state?.wifiOn
      ? `“${name}” has airplane mode on, but its Wi-Fi is on too, so it is still on the network.`
      : `“${name}” is offline. It stays offline, through a restart too, until you bring it back online.`;
  }
  const why = error ? ` ${error}` : '';
  if (airplane !== null) {
    return `“${name}” did not ${take ? 'go offline' : 'come back online'}: it still says airplane mode is ${airplane ? 'on' : 'off'}.${why}`;
  }
  return `Tether cannot tell whether “${name}” ${take ? 'went offline' : 'came back online'}.${why}`;
}

/** What is said when a change has not been answered in `OFFLINE_LATE_MS`. */
export function lateNotice(name: string): string {
  return `“${name}” has not answered. Its network state is unchanged as far as Tether can tell.`;
}

export interface NetworkChange {
  name: string;
  take: boolean;
  /** Asks the device to change. */
  set: () => Promise<unknown>;
  /** Reads what the device says now; null when that fails. */
  read: () => Promise<NetworkState | null>;
  /** Shows a line of news. */
  say: (message: string) => void;
  lateMs?: number;
}

/** One change, to its end: says so if the device has not answered in time, and says what the
 *  device reports whenever the answer comes. Returns that report. */
export async function changeNetwork({ name, take, set, read, say, lateMs = OFFLINE_LATE_MS }: NetworkChange): Promise<NetworkState | null> {
  const late = setTimeout(() => say(lateNotice(name)), lateMs);
  let error: string | null = null;
  try {
    await set();
  } catch (failure) {
    error = failure instanceof Error ? failure.message : String(failure);
  }
  const state = await read();
  clearTimeout(late);
  say(outcome(name, take, state, error));
  return state;
}
