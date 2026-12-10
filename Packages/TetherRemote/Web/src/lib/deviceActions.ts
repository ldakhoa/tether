// What the page offers to do with a device, without the DOM: a sidebar row's context menu, the
// system items in More Actions, and the rotate button's orientation picker. They follow the Mac
// app's DeviceContextMenu, DeviceActionItems and RotateButton: the same names, order and the same
// device kinds. An item is left out, not disabled, when the host offers no tool for it or it does
// not apply to the device's kind or state. Nothing here deletes or overwrites: Delete, Wipe Data
// and Remove from List stay on the Mac, where the person can confirm them.

import type { Device, HardwareButton, Orientation, RemoteResult } from '../types.ts';
import { EDIT_TOOL, canDuplicateEmulator, canEditEmulator } from './emulatorEdit.ts';
import { nameProblem } from './newSimulator.ts';
import { parseJSON } from './tools.ts';

export const BOOT_TOOL = 'boot_device';
export const SYSTEM_ACTION_TOOL = 'system_action';
export const SET_SETTING_TOOL = 'set_device_setting';

const isAppleHandheld = (device: Pick<Device, 'platform'>): boolean =>
  device.platform === 'ios' || device.platform === 'ipadOs';

const isAndroidEmulator = (device: Pick<Device, 'kind' | 'platform'>): boolean =>
  device.kind === 'emulator' && device.platform === 'android';

// MARK: The row's context menu

export type RowAction =
  | 'reconnect'
  | 'stopMirroring'
  | 'copyIdentifier'
  | 'rename'
  | 'edit'
  | 'duplicate'
  | 'start'
  | 'coldBoot'
  | 'restart'
  | 'shutDown';

export interface RowMenuItem {
  action: RowAction;
  label: string;
}

/** An item, or a line between groups. */
export type RowMenuEntry = RowMenuItem | 'separator';

export interface RowMenuContext {
  /** The tools the host offers this browser. */
  tools: ReadonlySet<string>;
  /** Whether the page is mirroring this device now (its picture is live or connecting). */
  mirroring: boolean;
  /** Whether the browser can put text on its own clipboard (a secure page with the API). */
  canCopy: boolean;
  /** Whether the page is starting or shutting the device down already. */
  busy: boolean;
}

/** What the Mac calls the device's identifier: "UDID", "AVD Name" or "ADB Serial". */
export function identifierLabel(device: Pick<Device, 'kind' | 'platform'>): string {
  if (device.platform !== 'android') return 'UDID';
  return device.kind === 'emulator' ? 'AVD Name' : 'ADB Serial';
}

/** Whether Rename… is offered: a stopped Android emulator, renamed through `edit_emulator`. A
 *  simulator's name has no tool a browser may call, so it is renamed on the Mac. */
export function canRename(device: Device, tools: ReadonlySet<string>): boolean {
  return isAndroidEmulator(device) && device.state === 'shutdown' && tools.has(EDIT_TOOL);
}

/** Whether Cold Boot is offered: a stopped Android emulator on a host that offers `boot_device`. */
export function canColdBoot(device: Device, tools: ReadonlySet<string>): boolean {
  return isAndroidEmulator(device) && device.state === 'shutdown' && device.canBoot && tools.has(BOOT_TOOL);
}

/** A row's context menu in the Mac's order: the mirror, copying, changing the device, then
 *  starting or stopping it. Groups with nothing in them leave no line behind. */
export function deviceRowMenu(device: Device, context: RowMenuContext): RowMenuEntry[] {
  const groups: RowMenuItem[][] = [];
  const booted = device.state === 'booted';

  if (context.mirroring && booted) {
    groups.push([
      { action: 'reconnect', label: 'Reconnect' },
      { action: 'stopMirroring', label: 'Stop Mirroring' },
    ]);
  }
  if (context.canCopy) {
    groups.push([{ action: 'copyIdentifier', label: `Copy ${identifierLabel(device)}` }]);
  }
  const changes: RowMenuItem[] = [];
  if (!context.busy) {
    if (canRename(device, context.tools)) changes.push({ action: 'rename', label: 'Rename…' });
    if (canEditEmulator(device, context.tools)) changes.push({ action: 'edit', label: 'Edit…' });
    if (canDuplicateEmulator(device, context.tools)) changes.push({ action: 'duplicate', label: 'Duplicate…' });
  }
  groups.push(changes);

  const lifecycle: RowMenuItem[] = [];
  if (device.kind !== 'physical' && device.canBoot && !context.busy) {
    if (booted) {
      lifecycle.push({ action: 'restart', label: 'Restart' });
      lifecycle.push({ action: 'shutDown', label: 'Shut Down…' });
    } else if (device.state === 'shutdown') {
      lifecycle.push({ action: 'start', label: 'Start' });
      if (canColdBoot(device, context.tools)) lifecycle.push({ action: 'coldBoot', label: 'Cold Boot' });
    }
  }
  groups.push(lifecycle);

  const entries: RowMenuEntry[] = [];
  for (const group of groups.filter((items) => items.length > 0)) {
    if (entries.length) entries.push('separator');
    entries.push(...group);
  }
  return entries;
}

/** Why Rename can't be pressed with `name`, or null. The name it has, or none, disables Rename
 *  without a message. */
export function renameProblem(device: Pick<Device, 'name'>, name: string): string | null {
  const trimmed = name.trim();
  if (trimmed === '' || trimmed === device.name.trim()) return null;
  return nameProblem(trimmed, 'android');
}

/** What Rename sends to `edit_emulator`, or null when it can't be pressed. */
export function renameArguments(device: Pick<Device, 'name'>, name: string): { name: string } | null {
  const trimmed = name.trim();
  if (trimmed === '' || trimmed === device.name.trim() || renameProblem(device, trimmed)) return null;
  return { name: trimmed };
}

/** The Mac's Shut Down confirmation. */
export const shutDownPrompt = (device: Pick<Device, 'name'>) => ({
  title: `Shut Down “${device.name}”?`,
  message: 'Apps running on it, and any agent using it, will stop.',
});

// MARK: More Actions

export type SystemActionName = 'control_center' | 'notification_center' | 'spotlight';

export interface SystemMenuItem {
  action: SystemActionName;
  label: string;
}

/** The Mac's System section: Control Center and Notification Center (Quick Settings and the
 *  Notification Shade on Android), and Spotlight Search on an iPhone or iPad. Offered on the
 *  simulators and emulators where they open, when the host offers `system_action`. */
export function systemMenuItems(device: Device, tools: ReadonlySet<string>): SystemMenuItem[] {
  if (!tools.has(SYSTEM_ACTION_TOOL)) return [];
  if (isAndroidEmulator(device)) {
    return [
      { action: 'control_center', label: 'Quick Settings' },
      { action: 'notification_center', label: 'Notification Shade' },
    ];
  }
  if (device.kind === 'simulator' && isAppleHandheld(device)) {
    return [
      { action: 'control_center', label: 'Control Center' },
      { action: 'notification_center', label: 'Notification Center' },
      { action: 'spotlight', label: 'Spotlight Search' },
    ];
  }
  return [];
}

/** Whether More Actions offers Mute: an iPhone or iPad simulator, which has no ring/silent switch,
 *  so the page turns its own volume (the Mac's 0 means muted) down with `set_device_setting`. */
export function canMute(device: Device, tools: ReadonlySet<string>): boolean {
  return device.kind === 'simulator' && isAppleHandheld(device) && tools.has(SET_SETTING_TOOL);
}

/** The volume a simulator gets back when it is unmuted and the page did not see the one before. */
export const UNMUTED_VOLUME = 0.5;

/** The `set_device_setting` arguments that mute, or bring back `previous` (a fraction 0 to 1). */
export function muteArguments(mute: boolean, previous: number | null): { setting: 'volume'; value: number } {
  if (mute) return { setting: 'volume', value: 0 };
  const value = previous !== null && previous > 0 && previous <= 1 ? previous : UNMUTED_VOLUME;
  return { setting: 'volume', value };
}

/** More Actions' Mute item while a change is under way: a simulator's volume moves one button
 *  press at a time, so muting can take a few seconds. */
export function muteMenuItem(muted: boolean, busy: boolean): { label: string; disabled: boolean } {
  if (busy) return { label: muted ? 'Unmuting…' : 'Muting…', disabled: true };
  return { label: muted ? 'Unmute' : 'Mute', disabled: false };
}

/** What the page says while, and once, a simulator is muted or unmuted. */
export function muteProgress(name: string, mute: boolean, done: boolean): string {
  if (done) return mute ? `Muted ${name}.` : `Unmuted ${name}.`;
  return mute
    ? `Muting ${name}: the volume steps down one button press at a time…`
    : `Unmuting ${name}: the volume steps up one button press at a time…`;
}

/** The volume in `get_device_settings`' JSON (a fraction 0 to 1), or null when it has none. */
export function volumeFrom(result: RemoteResult): number | null {
  const value = parseJSON<{ settings?: { volume?: { value?: unknown } } }>(result, 'device settings')
    ?.settings?.volume?.value;
  return typeof value === 'number' && value >= 0 && value <= 1 ? value : null;
}

/** The assistant button's name: "Assistant" on Android, as on the Mac. */
export function assistantButton(device: Pick<Device, 'platform'>): { label: string; button: HardwareButton } {
  return { label: device.platform === 'android' ? 'Assistant' : 'Siri', button: 'siri' };
}

/** What the page says after a button press that shows nothing at once: an iOS simulator takes
 *  several seconds to bring Siri up, longest the first time after a boot. */
export function buttonNote(device: Pick<Device, 'kind' | 'platform' | 'name'>, button: HardwareButton): string | null {
  if (button !== 'siri' || device.kind !== 'simulator' || device.platform === 'android') return null;
  return `Asked Siri to start on ${device.name}. It can take several seconds to appear, longest the first time after a boot.`;
}

// MARK: Orientation

/** The Mac's orientation picker, in `DeviceOrientation.allCases` order. */
export const ORIENTATIONS: readonly { value: Orientation; label: string }[] = [
  { value: 'portrait', label: 'Portrait' },
  { value: 'landscapeLeft', label: 'Landscape Left' },
  { value: 'portraitUpsideDown', label: 'Upside Down' },
  { value: 'landscapeRight', label: 'Landscape Right' },
];
