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
