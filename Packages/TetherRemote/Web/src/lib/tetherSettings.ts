// Tether's own settings as the host offers them to a paired browser, without the DOM: what
// `get_tether_settings` lists, which of it the page shows and in which pane, and the arguments
// of `set_tether_setting`. The Mac app and the standalone host each offer the settings they have.

import type { RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

export const GET_SETTINGS_TOOL = 'get_tether_settings';
export const SET_SETTING_TOOL = 'set_tether_setting';

/** One of the host's settings: a switch (`value` is a boolean) or a choice among `choices`. */
export interface HostSetting {
  key: string;
  title: string;
  /** The Settings pane it lives in on the Mac: General, Appearance, Simulators, Capture, Agents. */
  pane: string;
  /** One line on what it does. */
  line: string;
  value: boolean | string;
  choices?: readonly string[];
}

/**
 * Settings about the Mac app's own windows. The page has its own of each (its appearance, frame,
 * touches and screenshots), so showing the Mac's beside them would only confuse.
 */
const MAC_WINDOW_SETTINGS: ReadonlySet<string> = new Set([
  'appearance',
  'play_sound_for_requests',
  'show_in_menu_bar',
  'show_device_frame',
  'show_touches',
  'copy_screenshots_to_clipboard',
  'screenshots_include_frame',
]);

/** Whether the host lets this browser read and change its settings. */
export function canChangeHostSettings(names: ReadonlySet<string>): boolean {
  return names.has(GET_SETTINGS_TOOL) && names.has(SET_SETTING_TOOL);
}

const isString = (value: unknown): value is string => typeof value === 'string';

/** Reads `get_tether_settings`, keeping the well-formed settings the page shows. */
export function parseHostSettings(result: RemoteResult): HostSetting[] {
  const value = parseJSON<{ settings?: unknown } | null>(result, 'settings');
  if (!Array.isArray(value?.settings)) throw new Error('Tether sent an invalid list of settings.');
  const settings: HostSetting[] = [];
  for (const entry of value.settings as Array<Record<string, unknown> | null>) {
    if (!isString(entry?.key) || !isString(entry.title) || !isString(entry.pane)) continue;
    if (MAC_WINDOW_SETTINGS.has(entry.key)) continue;
    const line = isString(entry.line) ? entry.line : '';
    const base = { key: entry.key, title: entry.title, pane: entry.pane, line };
    if (typeof entry.value === 'boolean') {
      settings.push({ ...base, value: entry.value });
    } else if (isString(entry.value) && Array.isArray(entry.choices)) {
      const choices = entry.choices.filter(isString);
      if (choices.includes(entry.value)) settings.push({ ...base, value: entry.value, choices });
    }
  }
  return settings;
}

/** The settings of one pane, in the host's order. */
export function settingsInPane(settings: readonly HostSetting[], pane: string): HostSetting[] {
  return settings.filter((setting) => setting.pane === pane);
}

/** The arguments of `set_tether_setting`. */
export function setSettingArguments(key: string, value: boolean | string): Record<string, unknown> {
  return { key, value };
}

/** The list with one setting changed, for showing a change before the host confirms it. */
export function withSetting(
  settings: readonly HostSetting[],
  key: string,
  value: boolean | string,
): HostSetting[] {
  return settings.map((setting) => (setting.key === key ? { ...setting, value } : setting));
}

const CHOICE_LABELS: Readonly<Record<string, string>> = {
  mp4: 'MPEG-4',
  mov: 'QuickTime',
};

/** A choice's word as a control shows it: "mp4" is MPEG-4, and other words are capitalised. */
export function choiceLabel(word: string): string {
  return CHOICE_LABELS[word] ?? word.charAt(0).toUpperCase() + word.slice(1).replaceAll('_', ' ');
}
