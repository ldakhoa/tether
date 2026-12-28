// What the page offers to do with a device, without the DOM: a sidebar row's context menu, the
// system items in More Actions, and the rotate button's orientation picker. They follow the Mac
// app's DeviceContextMenu, DeviceActionItems and RotateButton: the same names, order, groups and
// device kinds. A row's item that does not apply to the device's state right now is shown
// greyed out, as on the Mac; one whose tool this host does not offer at all, or that has no
// meaning in a browser (Show in Finder, Unpair…, Remove from List), is left out.
// Each destructive action asks for confirmation in the page.

import type { Device, HardwareButton, Orientation, RemoteResult } from '../types.ts';
import { controlLabel, offersControl, type ControlStatus } from './deviceControl.ts';
import { DUPLICATE_TOOL, EDIT_TOOL } from './emulatorEdit.ts';
import { nameProblem } from './newSimulator.ts';
import { canErase, canRestart } from './powerCycle.ts';
import { parseJSON } from './tools.ts';

/** Whether the device has a lock screen Tether can help with: a connected real iPhone or iPad. */
export function canUnlock(device: Device | null): boolean {
  return device?.kind === 'physical' && device.state === 'booted'
    && (device.platform === 'ios' || device.platform === 'ipadOs');
}

export function canRequestUnlock(device: Device | null, tools: ReadonlySet<string>): boolean {
  return tools.has('request_unlock') && canUnlock(device);
}

export const BOOT_TOOL = 'boot_device';
export const SYSTEM_ACTION_TOOL = 'system_action';
export const SET_SETTING_TOOL = 'set_device_setting';
/** Renames a simulator or an Android emulator, running or not. */
export const RENAME_TOOL = 'rename_simulator';
export const CLONE_TOOL = 'clone_simulator';
export const ERASE_TOOL = 'erase_simulator';
/** Deletes a simulator or an Android emulator, shutting it down first when it runs. */
export const DELETE_TOOL = 'delete_simulator';
/** Erases a shut-down Android emulator's apps and data. */
export const WIPE_TOOL = 'wipe_emulator_data';

const isAppleHandheld = (device: Pick<Device, 'platform'>): boolean =>
  device.platform === 'ios' || device.platform === 'ipadOs';

export const isIOSSimulator = (device: Pick<Device, 'kind' | 'platform'>): boolean =>
  device.kind === 'simulator' && isAppleHandheld(device);

export const isAndroidEmulator = (device: Pick<Device, 'kind' | 'platform'>): boolean =>
  device.kind === 'emulator' && device.platform === 'android';

/** What the Mac's `canManage` covers: the devices Tether can create, rename and delete. */
const isManaged = (device: Pick<Device, 'kind' | 'platform'>): boolean =>
  device.kind === 'simulator' || isAndroidEmulator(device);

// MARK: The row's context menu

export type RowAction =
  | 'openInNewWindow'
  | 'addToCanvas'
  | 'removeFromCanvas'
  | 'reconnect'
  | 'stopMirroring'
  | 'control'
  | 'copyIdentifier'
  | 'rename'
  | 'clone'
  | 'edit'
  | 'duplicate'
  | 'wipeData'
  | 'delete'
  | 'start'
  | 'coldBoot'
  | 'restart'
  | 'erase'
  | 'shutDown';

export interface RowMenuItem {
  action: RowAction;
  label: string;
  /** Shown greyed out: it does not apply to the device as it is now. */
  disabled: boolean;
  /** Erases something, drawn in the destructive colour as the Mac does. */
  destructive?: boolean;
  /** Why it is switched off, when that is not the device's state: someone else holds the device. */
  reason?: string;
}

/** An item, or a line between groups. */
export type RowMenuEntry = RowMenuItem | 'separator';

export interface RowMenuContext {
  /** The tools the host offers this browser. */
  tools: ReadonlySet<string>;
  /** Whether the page is mirroring this device now (its picture is live or connecting). */
  mirroring: boolean;
  /** Whether the person stopped this device's mirror, which Reconnect starts again. */
  mirrorStopped?: boolean;
  /** Whether the browser can put text on its own clipboard (a secure page with the API). */
  canCopy: boolean;
  /** Whether the page can open another window of itself. */
  canOpenWindow?: boolean;
  /** Current membership and whether there is space for another device. */
  canvas?: 'member' | 'available' | 'full';
  control?: ControlStatus;
  /** Whether the page is starting or shutting the device down already. */
  busy: boolean;
  /** Why this person may not act on the device (`heldReason`): someone else holds it. */
  held?: string | null;
}

/** The row actions that only look or open the page's own windows; the rest act on the device. */
const LOOKING_ROW_ACTIONS: ReadonlySet<RowAction> = new Set<RowAction>([
  'openInNewWindow', 'addToCanvas', 'removeFromCanvas', 'reconnect', 'stopMirroring', 'copyIdentifier',
]);

/** What the Mac calls the device's identifier: "UDID", "AVD Name" or "ADB Serial". */
export function identifierLabel(device: Pick<Device, 'kind' | 'platform'>): string {
  if (device.platform !== 'android') return 'UDID';
  return device.kind === 'emulator' ? 'AVD Name' : 'ADB Serial';
}

/** Whether Rename… is offered: a simulator or an Android emulator, running or not, on a host that
 *  offers `rename_simulator`. Greyed out only while the device starts or shuts down. */
export function canRename(device: Device, tools: ReadonlySet<string>): boolean {
  return isManaged(device) && tools.has(RENAME_TOOL);
}

/** Whether Cold Boot is offered: a stopped Android emulator on a host that offers `boot_device`. */
export function canColdBoot(device: Device, tools: ReadonlySet<string>): boolean {
  return isAndroidEmulator(device) && device.state === 'shutdown' && device.canBoot && tools.has(BOOT_TOOL);
}

/** Whether Delete… can be chosen: a simulator or an Android emulator that is not starting or
 *  shutting down. A running one is shut down first, as on the Mac. */
export function canDelete(device: Device, tools: ReadonlySet<string>): boolean {
  return isManaged(device) && tools.has(DELETE_TOOL) && !isTransitioning(device);
}

/** Whether Wipe Data… can be chosen: a shut-down Android emulator. */
export function canWipeData(device: Device, tools: ReadonlySet<string>): boolean {
  return isAndroidEmulator(device) && device.state === 'shutdown' && tools.has(WIPE_TOOL);
}

const isTransitioning = (device: Pick<Device, 'state'>): boolean =>
  device.state === 'booting' || device.state === 'shuttingDown';

/** A row's context menu in the Mac's order and groups: the mirror, copying, changing the device,
 *  then starting or stopping it. Groups with nothing in them leave no line behind. On a device
 *  someone else holds, what acts on it is greyed out with the reason. */
export function deviceRowMenu(device: Device, context: RowMenuContext): RowMenuEntry[] {
  const groups: RowMenuItem[][] = [];
  const booted = device.state === 'booted';
  const busy = context.busy || isTransitioning(device);
  const held = context.held ?? null;
  const item = (action: RowAction, label: string, enabled: boolean, destructive = false): RowMenuItem => {
    const entry: RowMenuItem = { action, label, disabled: !enabled };
    if (destructive) entry.destructive = true;
    if (held && !LOOKING_ROW_ACTIONS.has(action)) {
      entry.disabled = true;
      entry.reason = held;
    }
    return entry;
  };

  const mirror: RowMenuItem[] = [];
  if (context.canOpenWindow ?? true) mirror.push(item('openInNewWindow', 'Open in New Window', booted));
  if (context.canvas === 'member') mirror.push(item('removeFromCanvas', 'Remove from Canvas', true));
  else if (context.canvas) mirror.push(item('addToCanvas', 'Add to Canvas', context.canvas === 'available'));
  mirror.push(item('reconnect', 'Reconnect', booted && (context.mirroring || Boolean(context.mirrorStopped))));
  mirror.push(item('stopMirroring', 'Stop Mirroring', booted && context.mirroring));
  if (offersControl(device, context.tools)) mirror.push(item('control', controlLabel(context.control), true));
  groups.push(mirror);

  if (context.canCopy) {
    groups.push([item('copyIdentifier', `Copy ${identifierLabel(device)}`, true)]);
  }

  const changes: RowMenuItem[] = [];
  if (isManaged(device)) {
    const stopped = device.state === 'shutdown' && !busy;
    if (context.tools.has(RENAME_TOOL)) changes.push(item('rename', 'Rename…', !busy));
    if (isIOSSimulator(device)) {
      if (context.tools.has(CLONE_TOOL)) changes.push(item('clone', 'Duplicate…', stopped));
      if (context.tools.has(ERASE_TOOL) && !canErase(device, context.tools)) changes.push(item('erase', 'Erase All Content and Settings…', stopped, true));
    }
    if (isAndroidEmulator(device)) {
      // All three change files the running emulator holds open, so only while it is stopped.
      if (context.tools.has(EDIT_TOOL)) changes.push(item('edit', 'Edit…', stopped));
      if (context.tools.has(DUPLICATE_TOOL)) changes.push(item('duplicate', 'Duplicate…', stopped));
      if (context.tools.has(WIPE_TOOL)) changes.push(item('wipeData', 'Wipe Data…', stopped, true));
    }
    // A shut-down emulator's is Wipe Data… above, the same thing under Android's name for it.
    if (canErase(device, context.tools) && !(isAndroidEmulator(device) && device.state === 'shutdown')) {
      changes.push(item('erase', 'Erase All Content and Settings…', !busy, true));
    }
    if (context.tools.has(DELETE_TOOL)) changes.push(item('delete', 'Delete…', !busy, true));
  }
  groups.push(changes);

  const lifecycle: RowMenuItem[] = [];
  if (device.kind !== 'physical' && device.canBoot) {
    if (booted) {
      lifecycle.push(item('restart', canRestart(device, context.tools) ? 'Restart…' : 'Restart', !busy));
      lifecycle.push(item('shutDown', 'Shut Down…', !busy, true));
    } else {
      lifecycle.push(item('start', 'Start', device.state === 'shutdown' && !busy));
      if (isAndroidEmulator(device) && context.tools.has(BOOT_TOOL)) {
        // Boots Android from the start instead of resuming its saved state.
        lifecycle.push(item('coldBoot', 'Cold Boot', device.state === 'shutdown' && !busy));
      }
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
export function renameProblem(device: Pick<Device, 'name' | 'platform'>, name: string): string | null {
  const trimmed = name.trim();
  if (trimmed === '' || trimmed === device.name.trim()) return null;
  return nameProblem(trimmed, device.platform === 'android' ? 'android' : 'apple');
}

/** What Rename sends to `rename_simulator`, or null when it can't be pressed. */
export function renameArguments(device: Pick<Device, 'name' | 'platform'>, name: string): { name: string } | null {
  const trimmed = name.trim();
  if (trimmed === '' || trimmed === device.name.trim() || renameProblem(device, trimmed)) return null;
  return { name: trimmed };
}

/** A confirmation that erases a device, in the words of the Mac's sidebar. */
export interface ErasePrompt {
  title: string;
  message: string;
  /** The destructive button. */
  button: string;
  /** The button while the call runs. */
  busyLabel: string;
  /** The tool it calls, with no arguments: the device comes with the call. */
  tool: typeof DELETE_TOOL | typeof WIPE_TOOL | typeof ERASE_TOOL;
}

export function eraseSimulatorPrompt(device: Pick<Device, 'name'>): ErasePrompt {
  return {
    title: `Erase all content and settings on “${device.name}”?`,
    message: 'All installed apps, data and settings will be erased. The simulator keeps its name and identifier. This can’t be undone.',
    button: 'Erase',
    busyLabel: 'Erasing…',
    tool: ERASE_TOOL,
  };
}

/** The Mac's Delete confirmation. */
export function deletePrompt(device: Pick<Device, 'name' | 'kind'>): ErasePrompt {
  return {
    title: `Delete “${device.name}”?`,
    message: device.kind === 'emulator'
      ? 'The Android emulator and all of its apps and data will be deleted. This can’t be undone.'
      : 'The simulator and all of its apps and data will be deleted. This can’t be undone.',
    button: 'Delete',
    busyLabel: 'Deleting…',
    tool: DELETE_TOOL,
  };
}

/** The Mac's Wipe Data confirmation (`WipeDataPrompt`). */
export function wipeDataPrompt(device: Pick<Device, 'name'>): ErasePrompt {
  return {
    title: `Wipe the data of “${device.name}”?`,
    message: `Every app and all the data on “${device.name}” will be erased, and it will start as new on its next boot. `
      + 'The emulator and its settings stay. This can’t be undone.',
    button: 'Wipe Data',
    busyLabel: 'Wiping…',
    tool: WIPE_TOOL,
  };
}

export type EraseKind = 'delete' | 'wipeData' | 'erase';

/** A simulator that starts or disappears while a sheet is open is no longer a valid target. */
export function stoppedSimulator(devices: readonly Device[], id: string): Device | null {
  return devices.find((device) => device.id === id && isIOSSimulator(device) && device.state === 'shutdown') ?? null;
}

/** The device a Delete or Wipe Data confirmation is about, while it still applies: gone when the
 *  device leaves the list, or for Wipe Data when it is no longer shut down. */
export function eraseCandidate(
  devices: readonly Device[],
  asked: { id: string; kind: EraseKind } | null,
): Device | null {
  if (!asked) return null;
  if (asked.kind === 'erase') return stoppedSimulator(devices, asked.id);
  const device = devices.find((entry) => entry.id === asked.id);
  if (!device || !isManaged(device)) return null;
  if (asked.kind === 'wipeData' && !(isAndroidEmulator(device) && device.state === 'shutdown')) return null;
  return device;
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
