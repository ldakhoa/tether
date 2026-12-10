// What an app saved in its UserDefaults, as `get_user_defaults` answers with `format: "json"`, and
// the words the Mac's User Defaults sheet shows it in. Read only: the browser changes nothing.

import type { RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

export interface Preference {
  key: string;
  /** string, integer, real, bool, date, data, array or dictionary. */
  type: string;
  /** Missing when the value was too long to send. */
  value?: unknown;
  /** The start of a value that was too long to send. */
  omitted?: string;
}

export interface PreferenceDomain {
  name: string;
  isAppGroup: boolean;
  entries: Preference[];
}

export interface Preferences {
  /** The app's own domain first, then its app groups. */
  domains: PreferenceDomain[];
  /** How many preferences there were past what one answer holds. */
  leftOut: number;
}

export function parsePreferences(result: RemoteResult): Preferences {
  const data = parseJSON<{ domains?: unknown; left_out?: unknown }>(result, 'preferences');
  if (!Array.isArray(data?.domains)) throw new Error('Tether sent preferences the page cannot read.');
  const domains: PreferenceDomain[] = [];
  for (const raw of data.domains) {
    if (typeof raw?.domain !== 'string' || !Array.isArray(raw.entries)) continue;
    const entries: Preference[] = [];
    for (const entry of raw.entries) {
      if (typeof entry?.key !== 'string' || typeof entry.type !== 'string') continue;
      entries.push(entry.omitted
        ? { key: entry.key, type: entry.type, omitted: String(entry.summary ?? '') }
        : { key: entry.key, type: entry.type, value: entry.value });
    }
    domains.push({ name: raw.domain, isAppGroup: raw.kind === 'app-group', entries });
  }
  return { domains, leftOut: typeof data.left_out === 'number' ? data.left_out : 0 };
}

export function domainTitle(domain: PreferenceDomain): string {
  return domain.isAppGroup ? domain.name : 'App';
}

export function typeTitle(type: string): string {
  return type.charAt(0).toUpperCase() + type.slice(1);
}

function tagged(value: unknown, tag: string): string {
  const text = (value as Record<string, unknown> | null)?.[tag];
  return typeof text === 'string' ? text : '';
}

function counted(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? '' : 's'}`;
}

function realText(value: unknown): string {
  const number = Number(value);
  return Number.isInteger(number) && Math.abs(number) < 1e15 ? number.toFixed(1) : String(number);
}

/** The value as one line, shortened as the Mac's sheet shortens it. */
export function preferenceSummary(entry: Preference): string {
  if (entry.omitted !== undefined) return entry.omitted;
  const { type, value } = entry;
  switch (type) {
    case 'string': {
      const text = String(value).replaceAll('\n', '⏎');
      return text.length > 120 ? `${text.slice(0, 120)}…` : text;
    }
    case 'real': return realText(value);
    case 'date': return tagged(value, '$date');
    case 'data': {
      const base64 = tagged(value, '$data').replace(/[\s=]/g, '');
      return counted(Math.floor((base64.length * 3) / 4), 'byte');
    }
    case 'array': return counted(Array.isArray(value) ? value.length : 0, 'item');
    case 'dictionary': return counted(Object.keys((value ?? {}) as object).length, 'key');
    default: return String(value);
  }
}

/** The whole value as text, to read and to copy; null when it was too long to send. */
export function preferenceText(entry: Preference): string | null {
  if (entry.omitted !== undefined) return null;
  const { type, value } = entry;
  switch (type) {
    case 'real': return realText(value);
    case 'date': return tagged(value, '$date');
    case 'data': return tagged(value, '$data');
    case 'array':
    case 'dictionary': return JSON.stringify(value, null, 2);
    default: return String(value);
  }
}

const folded = (text: string) => text.normalize('NFD').replace(/\p{Diacritic}/gu, '').toLowerCase();

/** The entries whose key, type or value contains the text, ignoring case and accents. */
export function filterPreferences(entries: readonly Preference[], query: string): Preference[] {
  const wanted = folded(query.trim());
  if (!wanted) return [...entries];
  return entries.filter((entry) =>
    [entry.key, entry.type, preferenceSummary(entry)].some((text) => folded(text).includes(wanted)));
}
