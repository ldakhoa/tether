// Device descriptions, status and sidebar section grouping, matching the Mac window's sidebar
// (`DeviceSidebar` in the app): a section per kind, then the unavailable ones.

import type { Device } from '../types.ts';

const PLATFORMS: Record<string, string> = {
  ios: 'iOS', ipadOs: 'iPadOS', watchOs: 'watchOS', tvOs: 'tvOS', visionOs: 'visionOS',
  android: 'Android',
};
const KINDS: Record<string, string> = { simulator: 'Simulator', emulator: 'Emulator', physical: 'Device' };
const STATES: Record<string, string> = {
  shutdown: 'Shut Down', booting: 'Booting…', booted: 'Booted', shuttingDown: 'Shutting Down…',
  unavailable: 'Unavailable',
};

/** The sidebar's sections of available devices, in the Mac's order. */
const SECTIONS: ReadonlyArray<{ id: string; title: string }> = [
  { id: 'physical', title: 'Devices' },
  { id: 'simulator', title: 'Simulators' },
  { id: 'emulator', title: 'Android Emulators' },
];

export type DeviceStatusKind = 'live' | 'connecting' | 'needsAttention' | 'failed';

/** The status dot's colour and words, as `DeviceStatus` in the app. */
export const DEVICE_STATUS_LABELS: Record<DeviceStatusKind, string> = {
  live: 'Live',
  connecting: 'Connecting',
  needsAttention: 'Needs Attention',
  failed: 'Can’t Connect',
};

export interface DeviceSection {
  id: string;
  title: string;
  devices: Device[];
}

/** Whether the device can be shaken: an iPhone or iPad simulator. Real devices, Android and the
 *  other Apple platforms have no way to. */
export function canShake(device: Pick<Device, 'kind' | 'platform'>): boolean {
  return device.kind === 'simulator' && (device.platform === 'ios' || device.platform === 'ipadOs');
}

/** Whether the device has a fingerprint sensor the Mac can touch: an Android emulator. */
export function canTouchFingerprint(device: Pick<Device, 'kind' | 'platform'>): boolean {
  return device.kind === 'emulator' && device.platform === 'android';
}

/** ⌃⌘Z, Shake in the Mac app's Device menu. */
export function isShakeShortcut(event: Pick<KeyboardEvent, 'code' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>): boolean {
  return event.code === 'KeyZ' && event.metaKey && event.ctrlKey && !event.altKey && !event.shiftKey;
}

/** "iOS 26.3 Simulator" */
export function describePlatform(device: Pick<Device, 'platform' | 'osVersion' | 'kind'>): string {
  const platform = PLATFORMS[device.platform] ?? device.platform;
  const version = device.osVersion ? ` ${device.osVersion}` : '';
  return `${platform}${version} ${KINDS[device.kind] ?? ''}`.trim();
}

/** "iPhone 17 Pro · iOS 26.3 Simulator", without the model when the name already says it. */
export function describeDevice(device: Pick<Device, 'name' | 'modelName' | 'platform' | 'osVersion' | 'kind'>): string {
  const model = device.modelName && device.modelName !== device.name ? device.modelName : '';
  return [model, describePlatform(device)].filter(Boolean).join(' · ');
}

/** "iOS 26.3", the title bar's second line. */
export function describeSystem(device: Pick<Device, 'platform' | 'osVersion'>): string {
  const platform = PLATFORMS[device.platform] ?? device.platform;
  return [platform, device.osVersion].filter(Boolean).join(' ');
}

/** The row's second line: the model of a real device, else the kind. */
export function describeSubtitle(device: Pick<Device, 'kind' | 'modelName'>): string {
  switch (device.kind) {
    case 'physical': return device.modelName || 'Physical Device';
    case 'emulator': return 'Android Emulator';
    default: return 'Simulator';
  }
}

export function describeState(device: Pick<Device, 'state'>): string {
  return STATES[device.state] ?? device.state;
}

/**
 * What a device that is starting says in its place: on a Mac that starts one device at a time,
 * why it waits for its turn ("Another device is starting on this Mac; yours is next."), which the
 * Mac sends as the reason of a starting device; otherwise "Starting…".
 */
export function startingText(device: Pick<Device, 'state' | 'unavailabilityReason'>): string {
  return (device.state === 'booting' && device.unavailabilityReason?.trim()) || 'Starting…';
}

/**
 * The status dot of a device, or null for none: `live` while this page shows its picture,
 * `connecting` while it starts, `needsAttention` or `failed` when it is unavailable with or
 * without a reason.
 */
export function deviceStatus(device: Device, liveId: string | null = null): DeviceStatusKind | null {
  if (device.state === 'booting') return 'connecting';
  if (device.state === 'unavailable') {
    return device.unavailabilityReason?.trim() ? 'needsAttention' : 'failed';
  }
  if (device.state === 'booted' && device.id === liveId) return 'live';
  return null;
}

/** How the sidebar orders devices within a section, matching Mac's `DeviceSortOrder`. */
export type DeviceSortOrder = 'recent' | 'name' | 'osVersion';

/** Which device kinds the sidebar lists, matching Mac's `DeviceGroupFilter`. */
export type DeviceGroupFilter = 'all' | 'physical' | 'simulator' | 'emulator';

/** Running devices first, then by name (numbers in order), then the newest system first. */
export function inDisplayOrder(a: Device, b: Device): number {
  const running = Number(b.state === 'booted') - Number(a.state === 'booted');
  if (running) return running;
  const name = a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' });
  if (name) return name;
  return (b.osVersion ?? '').localeCompare(a.osVersion ?? '', undefined, { numeric: true })
    || a.id.localeCompare(b.id);
}

/**
 * `list` in the order it arrived from the host for `recent`, since the Mac app and the standalone
 * host both send their Recent order; else sorted here.
 */
function sortDevices(list: Device[], order: DeviceSortOrder): Device[] {
  if (order === 'recent') {
    // A stable sort, so only a device that started or stopped since the list was ordered moves.
    return [...list].sort((a, b) => Number(b.state === 'booted') - Number(a.state === 'booted'));
  }
  const base = [...list].sort(inDisplayOrder);
  if (order === 'name') return base;
  // 'osVersion': newest OS first, preserving name order within the same OS.
  return base.sort((a, b) => (
    (b.osVersion ?? '').localeCompare(a.osVersion ?? '', undefined, { numeric: true })
  ));
}

function matchesQuery(device: Device, words: string[]): boolean {
  if (!words.length) return true;
  const haystack = `${device.name} ${device.modelName ?? ''} ${device.osVersion ?? ''} ${device.platform} ${device.kind}`.toLowerCase();
  return words.every((word) => haystack.includes(word));
}

/**
 * Arranges sidebar sections with query filtering, group filter, and sort order, matching
 * Tether Mac's `SidebarArrangement`. The Mac always lists Devices, so that its "No devices" row can
 * say to connect one; under a fleet hub (`fleet`) nobody plugs a device into a Mac they sit at, so
 * a Devices section with nothing in it is left out.
 */
export function arrangeDeviceSections(
  devices: Device[],
  {
    query = '',
    group = 'all' as DeviceGroupFilter,
    order = 'recent' as DeviceSortOrder,
    fleet = false,
  } = {},
): DeviceSection[] {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const filtering = words.length > 0;
  const groupMatches = (kind: string) => group === 'all' || group === kind;

  const matched = devices.filter((device) => groupMatches(device.kind) && matchesQuery(device, words));
  const available = matched.filter((device) => device.state !== 'unavailable');
  const sections: DeviceSection[] = SECTIONS
    .filter(({ id }) => groupMatches(id))
    .map(({ id, title }) => ({
      id,
      title,
      devices: sortDevices(available.filter((device) => device.kind === id), order),
    }))
    .filter((section) => (
      section.id === 'physical'
        ? (section.devices.length > 0 || (!fleet && !filtering))
        : section.devices.length > 0
    ));

  const known = new Set(SECTIONS.map((section) => section.id));
  const other = sortDevices(available.filter((device) => !known.has(device.kind)), order);
  if (other.length) sections.push({ id: 'other', title: 'Other', devices: other });

  const unavailable = sortDevices(matched.filter((device) => device.state === 'unavailable'), order);
  if (unavailable.length) sections.push({ id: 'unavailable', title: 'Unavailable', devices: unavailable });

  return sections;
}

/**
 * The devices in the sidebar's sections: Devices (always, so the page can say none is
 * connected), Simulators and Android Emulators when there are any, then Unavailable.
 */
export function deviceSections(devices: Device[]): DeviceSection[] {
  const available = devices.filter((device) => device.state !== 'unavailable');
  const sections: DeviceSection[] = SECTIONS.map(({ id, title }) => ({
    id, title, devices: available.filter((device) => device.kind === id).sort(inDisplayOrder),
  })).filter((section) => section.id === 'physical' || section.devices.length > 0);
  // A device of a kind this page does not know still gets listed.
  const known = new Set(SECTIONS.map((section) => section.id));
  const other = available.filter((device) => !known.has(device.kind)).sort(inDisplayOrder);
  if (other.length) sections.push({ id: 'other', title: 'Other', devices: other });
  const unavailable = devices.filter((device) => device.state === 'unavailable').sort(inDisplayOrder);
  if (unavailable.length) sections.push({ id: 'unavailable', title: 'Unavailable', devices: unavailable });
  return sections;
}

/**
 * What a person can do about an unavailable device, from the reason Tether gives, as
 * `UnavailabilityAdvice` in the app. Keep the two in step.
 */
export function unavailabilityAdvice(device: Pick<Device, 'kind' | 'unavailabilityReason'>): string {
  const reason = device.unavailabilityReason?.toLowerCase() ?? '';
  const isPhysical = device.kind === 'physical';
  const mentions = (...needles: string[]) => needles.some((needle) => reason.includes(needle));
  if (mentions('usb debugging', 'unauthorized')) {
    return 'Unlock the Android device and tap Allow on the “Allow USB debugging?” prompt.';
  }
  if (mentions('offline')) {
    return 'Reconnect the USB cable, or toggle USB debugging off and back on in Developer Options.';
  }
  if (mentions('recovery', 'sideload', 'bootloader')) {
    return 'Restart the Android device normally into Android so Tether can connect.';
  }
  if (mentions('developer mode')) {
    return 'On the device, open Settings › Privacy & Security › Developer Mode, turn it on and restart when asked.';
  }
  if (mentions('trust', 'pair')) {
    return 'Unlock the device and tap Trust when it asks whether to trust this Mac.';
  }
  if (mentions('lock', 'passcode')) {
    return 'Unlock the device, then keep it awake while Tether connects.';
  }
  if (mentions('runtime', 'not installed')) {
    return 'Install the matching platform in Xcode › Settings › Components.';
  }
  if (mentions('disconnect', 'not connected', 'unreachable')) {
    return isPhysical
      ? 'Connect the device with a cable, or put it on the same Wi-Fi network as this Mac.'
      : 'Start the device again.';
  }
  return isPhysical
    ? 'Unlock the device and check its cable. If it still doesn’t appear, unplug it and plug it in again.'
    : 'Tether will connect as soon as the device is ready.';
}
