// The apps list's scopes and wording, as the Apps tab of Tether's inspector on the Mac has them.

import type { Device } from '../types.ts';
import { isAndroidEmulator, isIOSSimulator } from './deviceActions.ts';
import { hostComputer } from './host.ts';
import type { InstalledAppEntry } from './tools.ts';

export type AppScope = 'all' | 'developer' | 'removable' | 'apple';

/** The scope pop-up's choices. Android names two of them for what they mean there. */
export function appScopeOptions(isAndroid: boolean): { value: AppScope; label: string }[] {
  return [
    { value: 'all', label: 'All' },
    { value: 'developer', label: isAndroid ? 'Installed' : 'Developer' },
    { value: 'removable', label: 'Removable' },
    { value: 'apple', label: isAndroid ? 'System' : 'Apple' },
  ];
}

/** Whether the person is likely working on `app`: one a developer installed. */
export function isDeveloperApp(app: InstalledAppEntry): boolean {
  return app.developer ?? !app.system;
}

/** Whether the Apps tab offers to uninstall `app`: one the person installed, on a host that can. */
export function canUninstall(app: InstalledAppEntry, tools: ReadonlySet<string>): boolean {
  return tools.has('uninstall_app') && !app.system && (app.removable ?? true);
}

/** The host asks its person before it uninstalls anything, and the answer may take a while. */
export function uninstallWaitingMessage(appName: string): string {
  return `Uninstalling ${appName}: allow it on the ${hostComputer()}.`;
}

export function uninstalledMessage(appName: string): string {
  return `Uninstalled ${appName}.`;
}


/** Only offer a data reset for an installed, non-system app on a running virtual device. */
export function canClearAppData(device: Device, app: InstalledAppEntry, tools: ReadonlySet<string>): boolean {
  return tools.has('clear_app_data') && device.state === 'booted' && Boolean(app.bundleId) && !app.system
    && (isAndroidEmulator(device) || (isIOSSimulator(device) && isDeveloperApp(app)));
}

export function canInspectNotifications(device: Device, tools: ReadonlySet<string>): boolean {
  return isIOSSimulator(device) && device.state === 'booted'
    && (tools.has('list_notifications') || tools.has('clear_notifications'));
}

export function clearAppDataPrompt(device: Device, app: InstalledAppEntry) {
  const scope = isIOSSimulator(device)
    ? 'Its data container will be erased. Keychain items and shared app groups stay.'
    : 'Its local files, preferences and accounts will be erased.';
  return {
    title: `Clear data for “${app.name || app.bundleId}”?`,
    message: `${app.bundleId} will stop on “${device.name}”. ${scope} The app stays installed. The host Mac must approve this action. This can’t be undone.`,
    button: 'Clear Data',
    busyLabel: 'Clearing…',
  };
}

function inScope(app: InstalledAppEntry, scope: AppScope, isAndroid: boolean): boolean {
  switch (scope) {
    case 'developer': return isDeveloperApp(app);
    case 'removable': return app.removable ?? !app.system;
    case 'apple': return isAndroid ? Boolean(app.system) : app.bundleId.startsWith('com.apple.');
    default: return true;
  }
}

export function compareAppNames(a: InstalledAppEntry, b: InstalledAppEntry): number {
  return String(a.name || a.bundleId).localeCompare(String(b.name || b.bundleId), undefined, {
    numeric: true,
    sensitivity: 'base',
  });
}

/** The apps in `scope` whose name, identifier or version holds every word of `query`, by name. */
export function appsInList(
  apps: readonly InstalledAppEntry[],
  scope: AppScope,
  query: string,
  isAndroid: boolean,
): InstalledAppEntry[] {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  return apps
    .filter((app) => {
      if (!inScope(app, scope, isAndroid)) return false;
      const text = `${app.name} ${app.bundleId} ${app.version ?? ''}`.toLowerCase();
      return words.every((word) => text.includes(word));
    })
    .sort(compareAppNames);
}

/** The identifier in `get_foreground_app`'s answer, or null when it names no app. */
export function parseForegroundApp(answer: string): string | null {
  const match = /^Foreground app: .*\(([^()\s]+)\)\.$/s.exec(answer.trim());
  return match ? match[1] : null;
}

/** The name and identifier in `get_foreground_app`'s answer, or null when it names no app. */
export function parseForegroundAppName(answer: string): { name: string; bundleId: string } | null {
  const match = /^Foreground app: (.*) \(([^()\s]+)\)\.$/s.exec(answer.trim());
  return match ? { name: match[1].trim() || match[2], bundleId: match[2] } : null;
}

/**
 * The app App Actions starts on, as on the Mac: the one in front when a developer installed it,
 * else the first of the developer's apps by name, else none.
 */
export function defaultTarget(apps: readonly InstalledAppEntry[], foreground: string | null): string | null {
  const developer = apps.filter(isDeveloperApp);
  if (developer.some((app) => app.bundleId === foreground)) return foreground;
  return developer.sort(compareAppNames)[0]?.bundleId ?? null;
}

/**
 * The sections of a Target App pop-up: the developer's apps, the others, and `rest` (such as the
 * choice to type an identifier) after them without a heading.
 */
export function targetAppGroups(
  apps: readonly InstalledAppEntry[],
  rest: readonly { value: string; label: string }[],
): { label: string; options: { value: string; label: string }[] }[] {
  const section = (label: string, wanted: boolean) => ({
    label,
    options: apps
      .filter((app) => isDeveloperApp(app) === wanted)
      .sort(compareAppNames)
      .map((app) => ({ value: app.bundleId, label: app.name || app.bundleId })),
  });
  return [section('Developer Apps', true), section('Other Apps', false), { label: '', options: [...rest] }]
    .filter((group) => group.options.length > 0);
}

/** The largest payload file the page reads: far more than a notification may hold. */
export const MAX_PAYLOAD_FILE_BYTES = 64 * 1024;

/** The text of a push payload file from the browser's disk, or a failure saying why not. */
export async function readPayloadFile(file: Pick<File, 'name' | 'size' | 'arrayBuffer'>): Promise<string> {
  if (!/\.(json|apns)$/i.test(file.name)) {
    throw new Error(`${file.name} isn’t a payload file. Choose a .json or .apns file.`);
  }
  if (file.size > MAX_PAYLOAD_FILE_BYTES) throw new Error(`${file.name} is too large for a push payload.`);
  const bytes = await file.arrayBuffer();
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    throw new Error(`${file.name} isn’t a text file.`);
  }
}

/** The installed app a payload names under "Simulator Target Bundle", which becomes the target. */
export function payloadTarget(json: string, apps: readonly InstalledAppEntry[]): string | null {
  let value: unknown;
  try {
    value = JSON.parse(json);
  } catch {
    return null;
  }
  const named = value && typeof value === 'object'
    ? (value as Record<string, unknown>)['Simulator Target Bundle']
    : undefined;
  const bundleId = typeof named === 'string' ? named.trim() : '';
  return apps.some((app) => app.bundleId === bundleId) ? bundleId : null;
}
