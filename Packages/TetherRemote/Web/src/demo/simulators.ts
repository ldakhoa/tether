// The tools that manage simulators and emulators, and Tether's own settings. The demo's three
// devices are drawn in this page: they can be renamed, and an emulator's state saved, but none can
// be made, removed or shut down.

import { json, type ToolOutput } from './network.ts';
import { refused, said } from './memory.ts';
import type { ToolDevice } from './tools.ts';

const what = (device: ToolDevice) => device.spec.kind === 'emulator' ? 'Android emulator' : 'simulator';

export function boot(device: ToolDevice): ToolOutput {
  return said(`${device.name} is already booted.`);
}

export function shutdown(device: ToolDevice): ToolOutput {
  return refused(`The demo’s ${device.name} stays on: it is drawn in this page.`);
}

export function rename(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const name = typeof args.name === 'string' ? args.name.trim() : '';
  if (!name || name.length > 64) return refused('rename_simulator: a name has 1 to 64 characters.');
  const old = device.name;
  device.rename(name);
  return said(`Renamed the ${what(device)} "${old}" (${device.spec.id}) to "${name}". Its id stays the same.`);
}

/**
 * The refusal a real host gives when the page passes an argument its list of browser tools
 * (`REMOTE_TOOLS` in the Rust core's tools/remote.rs) does not allow, so demo-mode tests catch a
 * page that sends one; null when every argument is allowed.
 */
export function refusedArguments(tool: string, args: Record<string, unknown>, allowed: readonly string[]): ToolOutput | null {
  const key = Object.keys(args).find((name) => !allowed.includes(name));
  return key === undefined ? null : refused(`${tool}: a browser cannot pass "${key.slice(0, 64)}".`);
}

/** The demo's simulators run full, and their runtimes have a shared cache, so the Info tab
 * shows no warning. */
export function describe(device: ToolDevice, args: Record<string, unknown> = {}): ToolOutput {
  const refusal = refusedArguments('describe_simulator', args, ['format']);
  if (refusal) return refusal;
  if (device.spec.kind !== 'simulator') {
    return refused(`describe_simulator works on Apple simulators only, and ${device.name} is an Android emulator. Nothing was changed.`);
  }
  return said(json({ id: device.spec.id, name: device.name, slim: false, slim_offered: false, shared_cache: 'present' }));
}

export function buildSharedCache(device: ToolDevice, args: Record<string, unknown> = {}): ToolOutput {
  // The host builds the device's own runtime; a browser names nothing.
  const refusal = refusedArguments('build_shared_cache', args, []);
  if (refusal) return refusal;
  if (device.spec.kind !== 'simulator') {
    return refused(`build_shared_cache works on Apple simulators only, and ${device.name} is an Android emulator. Nothing was changed.`);
  }
  return said(`The runtime of ${device.name} already has its shared cache. Nothing was built.`);
}

export function remove(device: ToolDevice): ToolOutput {
  return refused(`The demo keeps its three devices, so ${device.name} cannot be deleted.`);
}

export function wipe(device: ToolDevice): ToolOutput {
  return refused(`There is nothing to wipe: ${device.name} is drawn in this page.`);
}

export function duplicate(device: ToolDevice): ToolOutput {
  return refused(`The demo keeps its three devices, so ${device.name} cannot be duplicated.`);
}

export function needsStoppedSimulator(device: ToolDevice): ToolOutput {
  if (device.spec.kind !== 'simulator') return refused('This action needs an Apple simulator.');
  return refused(`Shut down the simulator first. The demo’s ${device.name} stays on.`);
}

export function editEmulator(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (device.spec.kind !== 'emulator') return refused('edit_emulator: only an Android emulator has these settings.');
  if (['name', 'memory_mb', 'cores', 'boot'].some((key) => args[key] !== undefined)) {
    return refused('The demo’s emulator is drawn in this page, so its hardware cannot be changed.');
  }
  return said(json({ name: device.name, memory_mb: 2048, cores: 4, storage_mb: 6144, boot: 'quick', host_cores: 8 }));
}

export function listSnapshots(device: ToolDevice): ToolOutput {
  if (device.spec.kind !== 'emulator') return refused('list_emulator_snapshots: only an Android emulator has snapshots.');
  return said(json({ snapshots: device.memory.snapshots }));
}

/** The most snapshots a browser may have saved, as Tether limits it. */
const MAX_SAVED = 3;

export function saveSnapshot(device: ToolDevice, args: Record<string, unknown>, now: number): ToolOutput {
  if (device.spec.kind !== 'emulator') return refused('save_emulator_snapshot: only an Android emulator has snapshots.');
  const name = typeof args.name === 'string' ? args.name.trim() : '';
  const snapshots = device.memory.snapshots;
  if (!name || name.length > 64) return refused('save_emulator_snapshot: a snapshot name has 1 to 64 characters.');
  if (snapshots.some((snapshot) => snapshot.name.toLowerCase() === name.toLowerCase())) {
    return refused(`This emulator already has a snapshot named “${name}”.`);
  }
  // The first one was on the emulator before the visitor came.
  if (snapshots.length > MAX_SAVED) return refused(`A browser can keep ${MAX_SAVED} snapshots of an emulator.`);
  snapshots.push({ id: name, name, created_at: Math.floor(now / 1000), size_bytes: 1_260_000_000, status: 'compatible' });
  return said(`Saved the state of ${device.name} as the snapshot “${name}” (id ${name}, 1.3 GB).`);
}

export function simulatorModels(): ToolOutput {
  const ios = ['ios-27-1', 'ios-26-3'];
  return said(json({
    models: [
      { id: 'iphone-17', name: 'iPhone 17', platform: 'iOS', runtimes: ios },
      { id: 'iphone-17-pro', name: 'iPhone 17 Pro', platform: 'iOS', runtimes: ios },
      { id: 'iphone-duo', name: 'iPhone Duo', platform: 'iOS', runtimes: ['ios-27-1'] },
      { id: 'ipad-air-11', name: 'iPad Air 11-inch', platform: 'iPadOS', runtimes: ios },
      { id: 'watch-series-11', name: 'Apple Watch Series 11', platform: 'watchOS', runtimes: ['watchos-26-2'] },
      { id: 'pixel_9', name: 'Pixel 9', platform: 'Android', runtimes: ['android-36'] },
      { id: 'pixel_tablet', name: 'Pixel Tablet', platform: 'Android', runtimes: ['android-36'] },
    ],
    runtimes: [
      { id: 'ios-27-1', name: 'iOS 27.1', platform: 'iOS', version: '27.1' },
      { id: 'ios-26-3', name: 'iOS 26.3', platform: 'iOS', version: '26.3' },
      { id: 'watchos-26-2', name: 'watchOS 26.2', platform: 'watchOS', version: '26.2' },
      { id: 'android-36', name: 'Android 16', platform: 'Android', version: '16' },
    ],
    unavailable: [],
  }));
}

export function createSimulator(): ToolOutput {
  return refused('The demo cannot make devices: its three are drawn in this page. Tether on a Mac creates this one.');
}

/** Tether's settings a browser shows, as the demo starts. */
export interface TetherSettings {
  slim_simulators: boolean;
  recording_format: string;
  recordings_include_frame: boolean;
}

export function initialTetherSettings(): TetherSettings {
  return { slim_simulators: true, recording_format: 'mp4', recordings_include_frame: false };
}

const SETTINGS: ReadonlyArray<{ key: keyof TetherSettings; title: string; pane: string; line: string; choices?: string[] }> = [
  {
    key: 'slim_simulators', title: 'Slim Simulators', pane: 'Simulators',
    line: 'Start simulators without optional background services, so they start faster and use less memory.',
  },
  { key: 'recording_format', title: 'Recording Format', pane: 'Capture', line: 'The movie format recordings are saved in.', choices: ['mp4', 'mov'] },
  {
    key: 'recordings_include_frame', title: 'Draw the Device Around Recordings', pane: 'Capture',
    line: 'Recordings include the phone or tablet around the screen.',
  },
];

export function getTetherSettings(settings: TetherSettings): ToolOutput {
  return said(json({
    settings: SETTINGS.map(({ key, title, pane, line, choices }) => ({
      key, title, pane, value: settings[key], ...(choices ? { choices } : {}),
      accepts: choices ? choices.join(', ') : 'true, false', line,
    })),
    only_the_person_changes: [],
  }));
}

export function setTetherSetting(settings: TetherSettings, args: Record<string, unknown>): ToolOutput {
  const spec = SETTINGS.find((entry) => entry.key === args.key);
  if (!spec) return refused(`set_tether_setting: the demo changes ${SETTINGS.map((entry) => entry.key).join(', ')}.`);
  const text = String(args.value);
  const allowed = spec.choices ?? ['true', 'false'];
  if (!allowed.includes(text)) return refused(`set_tether_setting: ${spec.key} is one of ${allowed.join(', ')}.`);
  const shown = (value: string | boolean) => spec.choices ? String(value) : String(value) === 'true' ? 'on' : 'off';
  const old = settings[spec.key];
  if (String(old) === text) return said(`${spec.title} is already ${shown(text)}; nothing changed.`);
  Object.assign(settings, { [spec.key]: spec.choices ? text : text === 'true' });
  return said(`Changed ${spec.title} from ${shown(old)} to ${shown(text)}.`);
}
