// The apps list's scopes and wording, as the Apps tab of Tether's inspector on the Mac has them.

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
