import type { Device, MirrorView } from '../types.ts';
import { isAndroidEmulator, isIOSSimulator } from './deviceActions.ts';
import { isAppleFoldable } from './frame.ts';

/** The host lists tools once per connection. Screen capabilities apply only to the live mirror. */
export function simulationFeatures(device: Device, tools: ReadonlySet<string>, mirror: MirrorView) {
  const running = device.state === 'booted';
  const ios = running && isIOSSimulator(device);
  const android = running && isAndroidEmulator(device);
  const live = running && mirror.deviceId === device.id && mirror.status === 'live';
  return {
    biometric: ios && tools.has('simulate_biometric'),
    radio: android && tools.has('set_radio'),
    zone: (ios || android) && tools.has('set_time_zone'),
    split: ios && (device.platform === 'ipadOs' || isAppleFoldable(device)) && tools.has('split_view'),
    gesture: live && Boolean(mirror.capabilities?.touch && mirror.capabilities.multiTouch) && tools.has('gesture'),
    fold: live && Boolean(mirror.posture?.angleSettable) && tools.has('fold_timeline'),
  };
}

export const COMMON_TIME_ZONES = [
  { value: 'UTC', label: 'UTC' },
  { value: 'America/Los_Angeles', label: 'America / Los Angeles' },
  { value: 'America/New_York', label: 'America / New York' },
  { value: 'Europe/London', label: 'Europe / London' },
  { value: 'Europe/Paris', label: 'Europe / Paris' },
  { value: 'Asia/Ho_Chi_Minh', label: 'Asia / Ho Chi Minh' },
  { value: 'Asia/Singapore', label: 'Asia / Singapore' },
  { value: 'Asia/Tokyo', label: 'Asia / Tokyo' },
  { value: 'Australia/Sydney', label: 'Australia / Sydney' },
] as const;

/** Keep host-compatible IANA names (including aliases) and reject offsets and filesystem paths. */
export function timeZoneArguments(value: string): { zone: string } | null {
  const zone = value.trim();
  if (zone.length > 128 || !/^[A-Za-z][A-Za-z0-9_+-]*(\/[A-Za-z0-9_+-]+)*$/.test(zone)) return null;
  if (zone === 'reset') return { zone };
  try {
    new Intl.DateTimeFormat('en', { timeZone: zone });
    return { zone };
  } catch {
    return null;
  }
}

export const RADIOS = [
  ['wifi', 'Wi-Fi'], ['bluetooth', 'Bluetooth'], ['mobile_data', 'Mobile Data'], ['airplane', 'Airplane Mode'],
] as const;

export const BIOMETRIC_ACTIONS = [
  ['enroll', 'Enroll'], ['unenroll', 'Unenroll'], ['match', 'Match'], ['nonmatch', 'No Match'],
] as const;

export const SPLIT_ACTIONS = [
  ['left', 'Move App to Left'], ['right', 'Move App to Right'], ['swap', 'Swap Sides'],
  ['full_left', 'Left App Full Screen'], ['full_right', 'Right App Full Screen'],
  ['home_left', 'Home on Left'], ['home_right', 'Home on Right'],
  ['pin', 'Pin Pair'], ['unpin', 'Unpin and Keep Left App'],
] as const;

export function splitActions(device: Device, mirror: MirrorView) {
  if (mirror.deviceId !== device.id || mirror.status !== 'live' || !mirror.capabilities?.touch) return [];
  if (device.platform === 'ipadOs') return SPLIT_ACTIONS.filter(([action]) => action !== 'pin' && action !== 'unpin');
  return isAppleFoldable(device) && mirror.posture?.posture !== 'closed' ? SPLIT_ACTIONS : [];
}

/** The host centers two fingers and scales the initial distance to fit the upright display. */
export const GESTURES = [
  ['Tap', { kind: 'tap' }],
  ['Pan Up', { kind: 'pan', dy: -80 }],
  ['Pinch In', { kind: 'transform', scale: 0.5 }],
  ['Pinch Out', { kind: 'transform', scale: 2 }],
  ['Rotate Left', { kind: 'rotate', degrees: -90 }],
  ['Rotate Right', { kind: 'rotate', degrees: 90 }],
] as const;

export const FOLD_SEQUENCES = [
  ['Close and Open', [180, 90, 0, 90, 180]],
  ['Open and Close', [0, 90, 180, 90, 0]],
] as const;

export function foldArguments(angles: readonly number[], intervalMs: number) {
  return { keyframes: angles.map((angle, index) => ({ at_ms: index * intervalMs, angle })) };
}
