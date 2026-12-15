// The tools about the apps on a device: listing and launching them, Lakeside's data container,
// its preferences and permissions, and a push notification. What they show follows Lakeside as it
// stands: whether it is signed in, the cabin saved, the reminder set and the bookings made. All of
// it is made up.

import { TEST_EMAIL } from './lakeside.ts';
import { json, type ToolOutput } from './network.ts';
import { refused, said } from './memory.ts';
import type { ToolDevice } from './tools.ts';

export function listApps(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const ios = device.spec.platform === 'ios';
  const list = [
    { name: 'Lakeside', bundleId: device.spec.bundleId, version: '1.0', system: false, developer: true, removable: true, running: true },
  ];
  if (args.include_system === true && args.running_only !== true) {
    const system = (name: string, bundleId: string, version: string) =>
      ({ name, bundleId, version, system: true, developer: false, removable: false, running: false });
    list.push(...(ios
      ? [system('Safari', 'com.apple.mobilesafari', device.spec.osVersion), system('Settings', 'com.apple.Preferences', device.spec.osVersion)]
      : [system('Chrome', 'com.android.chrome', '131.0'), system('Settings', 'com.android.settings', device.spec.osVersion)]));
  }
  return said(json({ apps: list }));
}

export function foregroundApp(device: ToolDevice): ToolOutput {
  return said(`Foreground app: Lakeside (${device.spec.bundleId}).`);
}

export function launchApp(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const bundleId = typeof args.bundle_id === 'string' ? args.bundle_id : '';
  if (!bundleId) return refused('launch_app: bundle_id is required.');
  if (bundleId !== device.spec.bundleId) {
    return refused(`The demo’s ${device.name} runs only Lakeside, so it cannot open ${bundleId}.`);
  }
  device.app.relaunch();
  const asked = [args.language, args.locale, args.time_zone].some((value) => typeof value === 'string' && value);
  return said(`Launched ${bundleId}.${asked ? ' The demo’s screens stay in English.' : ''}`);
}

export function terminateApp(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const bundleId = typeof args.bundle_id === 'string' ? args.bundle_id : '';
  if (!bundleId) return refused('terminate_app: bundle_id is required.');
  if (bundleId !== device.spec.bundleId) return refused(`${bundleId} is not running on ${device.name}.`);
  return refused(`Lakeside stays open: it is all the demo’s ${device.name} shows.`);
}

export function clearAppData(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const other = notLakeside(device, 'clear_app_data', args.bundle_id);
  if (other) return other;
  device.memory.bookings = [];
  device.app.clearData();
  return said('Cleared Lakeside’s data. The app is still installed.');
}

/** Whether Lakeside has a session: it is anywhere but its sign-in form. */
function signedIn(device: ToolDevice): boolean {
  const screen = device.app.state.screen;
  return screen !== 'signin' && screen !== 'signing-in';
}

/** Why a data tool has nothing to read for an app, or null for Lakeside. */
function notLakeside(device: ToolDevice, tool: string, bundleId: unknown): ToolOutput | null {
  return bundleId === device.spec.bundleId
    ? null
    : refused(`${tool}: the demo’s ${device.name} has only Lakeside’s data.`);
}

interface Preference {
  key: string;
  type: 'string' | 'bool' | 'array';
  value: unknown;
}

function preferences(device: ToolDevice): Preference[] {
  const state = device.app.state;
  const entries: Preference[] = [
    { key: 'favorite', type: 'bool', value: state.favorite },
    { key: 'tripReminder', type: 'bool', value: state.reminder },
    { key: 'houseRulesAgreed', type: 'bool', value: state.rulesAgreed },
    { key: 'AppleLanguages', type: 'array', value: [`${device.memory.locale.language}-${device.memory.locale.region}`] },
  ];
  if (signedIn(device)) entries.unshift({ key: 'signedInEmail', type: 'string', value: TEST_EMAIL });
  return entries;
}

export function userDefaults(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (device.spec.platform !== 'ios') {
    return refused('get_user_defaults: only a simulator’s app preferences can be read.');
  }
  return notLakeside(device, 'get_user_defaults', args.bundle_id) ?? said(json({
    domains: [{ domain: device.spec.bundleId, kind: 'app', entries: preferences(device) }],
    left_out: 0,
  }));
}

/** `trips.json` as Lakeside writes it, or null before the first booking. */
function trips(device: ToolDevice): string | null {
  if (!device.memory.bookings.length) return null;
  const items = device.memory.bookings.map((bookedAt) => `  {
    "id": "LK-2048",
    "listing": "Lakeside Cabin",
    "dates": "Jun 12 – 15",
    "total": 384,
    "bookedAt": "${bookedAt}"
  }`);
  return `[\n${items.join(',\n')}\n]\n`;
}

const xml = (text: string) => text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

/** The preferences file as the platform writes it. */
function preferencesFile(device: ToolDevice): string {
  if (device.spec.platform === 'android') {
    const session = signedIn(device) ? `\n    <string name="session">${xml(TEST_EMAIL)}</string>` : '';
    return `<?xml version='1.0' encoding='utf-8' standalone='yes' ?>\n<map>${session}\n</map>\n`;
  }
  const value = (entry: Preference) => entry.type === 'bool' ? (entry.value ? '<true/>' : '<false/>')
    : entry.type === 'array' ? `<array>${(entry.value as string[]).map((item) => `<string>${xml(item)}</string>`).join('')}</array>`
      : `<string>${xml(String(entry.value))}</string>`;
  const rows = preferences(device).map((entry) => `  <key>${entry.key}</key>\n  ${value(entry)}`);
  return `<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0">\n<dict>\n${rows.join('\n')}\n</dict>\n</plist>\n`;
}

/** The files of Lakeside's container, by their paths in it; a folder has no text. */
function container(device: ToolDevice): Map<string, string | null> {
  const booked = trips(device);
  const files = new Map<string, string | null>();
  const folders = (...paths: string[]) => paths.forEach((path) => files.set(path, null));
  if (device.spec.platform === 'ios') {
    folders('Documents', 'Library', 'Library/Caches', 'Library/Preferences', 'SystemData', 'tmp');
    if (booked) files.set('Documents/trips.json', booked);
    files.set(`Library/Preferences/${device.spec.bundleId}.plist`, preferencesFile(device));
  } else {
    folders('cache', 'code_cache', 'files', 'shared_prefs');
    if (booked) files.set('files/trips.json', booked);
    files.set('shared_prefs/lakeside.xml', preferencesFile(device));
  }
  return files;
}

const parentOf = (path: string) => path.slice(0, Math.max(path.lastIndexOf('/'), 0));
const bytes = (text: string) => new TextEncoder().encode(text);

export function listFiles(device: ToolDevice, args: Record<string, unknown>, now: number): ToolOutput {
  const other = notLakeside(device, 'list_app_files', args.bundle_id);
  if (other) return other;
  const path = typeof args.path === 'string' ? args.path.replace(/^\/+|\/+$/g, '') : '';
  const files = container(device);
  if (path && files.get(path) !== null) {
    return refused(`There is no folder ${path} in the data container of ${device.spec.bundleId} on ${device.name}.`);
  }
  const modified = Math.floor(now / 1000) - 3600;
  const entries = [...files]
    .filter(([file]) => parentOf(file) === path)
    .map(([file, text]) => ({
      name: file.slice(file.lastIndexOf('/') + 1),
      kind: text === null ? 'folder' : 'file',
      size: text === null ? 0 : bytes(text).length,
      modified,
    }))
    .sort((a, b) => (a.kind === b.kind ? a.name.localeCompare(b.name) : a.kind === 'folder' ? -1 : 1));
  return said(json({ path, total: entries.length, entries }));
}

export function readFile(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const other = notLakeside(device, 'read_app_file', args.bundle_id);
  if (other) return other;
  const path = typeof args.path === 'string' ? args.path.replace(/^\/+|\/+$/g, '') : '';
  const text = container(device).get(path);
  if (typeof text !== 'string') {
    return refused(`There is no file ${path} in the data container of ${device.spec.bundleId} on ${device.name}. list_app_files shows what is there.`);
  }
  const data = bytes(text);
  return {
    text: json({ path, size: data.length, kind: 'text' }),
    images: [{ mimeType: 'application/octet-stream', data }],
  };
}

const SERVICES = new Set(['all', 'calendar', 'contacts-limited', 'contacts', 'location', 'location-always', 'photos-add', 'photos',
  'media-library', 'microphone', 'motion', 'reminders', 'siri', 'camera', 'notifications', 'notifications-critical',
  'photos-limited', 'speech', 'face-id', 'user-tracking', 'home-kit']);

export function listPermissions(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (device.spec.kind !== 'simulator') return refused('list_app_permissions: only a simulator lists its permissions.');
  const wanted = typeof args.bundle_id === 'string' && args.bundle_id ? args.bundle_id : null;
  // What Lakeside asked for itself, then what was set with the tool.
  const granted = new Map<string, string>([['camera', 'granted']]);
  if (device.app.state.locationAllowed) granted.set('location', 'granted');
  if (device.app.state.reminder) granted.set('notifications', 'granted');
  for (const [service, state] of device.memory.permissions) {
    if (state === 'reset') granted.delete(service);
    else granted.set(service, state);
  }
  const entries = wanted && wanted !== device.spec.bundleId ? [] : [...granted]
    .map(([service, authorization]) => ({ bundle_id: device.spec.bundleId, service, authorization }));
  return said(json({ entries }));
}

export function setPermission(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const { action, service } = args;
  if (action !== 'grant' && action !== 'revoke' && action !== 'reset') {
    return refused('set_app_permission: action must be grant, revoke or reset.');
  }
  if (typeof service !== 'string' || !SERVICES.has(service)) {
    return refused(`set_app_permission: service must be one of ${[...SERVICES].join(', ')}.`);
  }
  const bundleId = typeof args.bundle_id === 'string' && args.bundle_id ? args.bundle_id : null;
  if (bundleId && bundleId !== device.spec.bundleId) return refused(`${bundleId} is not installed on ${device.name}.`);
  const state = action === 'grant' ? 'granted' : action === 'revoke' ? 'denied' : 'reset';
  const services = service === 'all' ? ['camera', 'location', 'notifications', ...device.memory.permissions.keys()] : [service];
  for (const name of services) device.memory.permissions.set(name, state);
  const what = service === 'all' ? 'every permission' : `the ${service} permission`;
  const who = `${bundleId ?? 'every app'} on ${device.name}`;
  return said(action === 'grant' ? `Granted ${what} to ${who}.`
    : action === 'revoke' ? `Revoked ${what} from ${who}.`
      : `Reset ${what} of ${who}; the app asks again when it next needs it.`);
}

export function sendPush(device: ToolDevice, args: Record<string, unknown>, now: number): ToolOutput {
  if (device.spec.platform !== 'ios') return refused('send_push_notification: only a simulator takes a push notification.');
  const payload = args.payload as { aps?: unknown } | null | undefined;
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
    return refused('send_push_notification: the payload must be a JSON object, starting with { and ending with }.');
  }
  if (!payload.aps || typeof payload.aps !== 'object') {
    return refused('send_push_notification: the payload needs an "aps" object at the top level.');
  }
  const bundleId = typeof args.bundle_id === 'string' && args.bundle_id ? args.bundle_id : device.spec.bundleId;
  if (bundleId !== device.spec.bundleId) return refused(`${bundleId} is not installed on ${device.name}.`);
  const { alert } = payload.aps as { alert?: unknown };
  if (typeof alert === 'string' || (alert && typeof alert === 'object')) {
    const content = (typeof alert === 'string' ? { body: alert } : alert) as Record<string, unknown>;
    const text = (value: unknown) => typeof value === 'string' ? value : '';
    const entries = device.memory.notifications;
    entries.unshift({
      id: `demo-${now}-${entries.length}`, date: new Date(now).toISOString(),
      title: text(content.title), subtitle: text(content.subtitle), body: text(content.body),
    });
  }
  device.log('info', 'push received');
  return said(`Sent a push notification (${bytes(json(payload)).length} bytes) to ${bundleId} on ${device.name}. `
    + 'The demo draws no notification banner.');
}

export function listNotifications(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (device.spec.platform !== 'ios') return refused('Only a simulator lists delivered notifications.');
  const other = notLakeside(device, 'list_notifications', args.bundle_id);
  if (other) return other;
  const { notifications } = device.memory;
  return said(json({ bundle_id: device.spec.bundleId, notifications, count: notifications.length }));
}

export function clearNotifications(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  if (device.spec.platform !== 'ios') return refused('Only a simulator clears delivered notifications.');
  const other = notLakeside(device, 'clear_notifications', args.bundle_id);
  if (other) return other;
  const cleared = device.memory.notifications.length;
  device.memory.notifications = [];
  return said(json({ bundle_id: device.spec.bundleId, cleared }));
}
