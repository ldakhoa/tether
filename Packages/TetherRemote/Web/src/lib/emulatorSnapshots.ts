// What the Snapshots card shows of a running Android emulator's snapshots and what it sends to
// save one, kept apart from the component so the page tests can check it. The page lists and
// saves only: loading a snapshot discards the emulator's state and deleting one loses it, so
// both are done in Tether on the Mac, where the person is asked.

import { parseJSON } from './tools.ts';
import type { RemoteResult } from '../types.ts';

/** The longest snapshot name a browser may give, in characters. */
export const MAX_SNAPSHOT_NAME = 64;
/** How many of the snapshots one browser saved may be on the Mac at once. */
export const MAX_BROWSER_SNAPSHOTS = 3;
/** The emulator's own Quick Boot snapshot, which is never listed or saved over. */
export const QUICK_BOOT_SNAPSHOT = 'default_boot';

export type SnapshotStatus = 'compatible' | 'incompatible' | 'loaded';

export interface EmulatorSnapshot {
  id: string;
  name: string;
  /** Seconds since 1970, when the emulator says. */
  createdAt: number | null;
  sizeBytes: number | null;
  status: SnapshotStatus;
}

/** Reads `list_emulator_snapshots` with `format: "json"`, newest first. */
export function parseSnapshots(result: RemoteResult | null | undefined): EmulatorSnapshot[] {
  const data = parseJSON<{ snapshots?: unknown }>(result, 'snapshot list');
  if (!data || typeof data !== 'object' || !Array.isArray(data.snapshots)) {
    throw new Error('Tether sent a snapshot list the page cannot read.');
  }
  const snapshots: EmulatorSnapshot[] = [];
  for (const raw of data.snapshots as unknown[]) {
    if (!raw || typeof raw !== 'object') continue;
    const entry = raw as Record<string, unknown>;
    if (typeof entry.id !== 'string' || entry.id === '' || entry.id === QUICK_BOOT_SNAPSHOT) continue;
    const status = entry.status === 'incompatible' || entry.status === 'loaded' ? entry.status : 'compatible';
    snapshots.push({
      id: entry.id,
      name: typeof entry.name === 'string' && entry.name !== '' ? entry.name : entry.id,
      createdAt: typeof entry.created_at === 'number' && Number.isFinite(entry.created_at) ? entry.created_at : null,
      sizeBytes: typeof entry.size_bytes === 'number' && Number.isFinite(entry.size_bytes) ? entry.size_bytes : null,
      status,
    });
  }
  return snapshots.sort((a, b) => (b.createdAt ?? 0) - (a.createdAt ?? 0));
}

/** The space a snapshot takes, in the Mac's decimal units, as Tether and the tools say it. */
export function formatSnapshotSize(bytes: number): string {
  const MB = 1_000_000;
  const GB = 1_000_000_000;
  return bytes >= GB ? `${(bytes / GB).toFixed(1)} GB` : `${Math.max(1, Math.round(bytes / MB))} MB`;
}

/** The line under a snapshot's name: when it was saved, its size and whether it can be loaded. */
export function snapshotDetail(snapshot: EmulatorSnapshot, locale?: string): string {
  const parts: string[] = [];
  if (snapshot.createdAt !== null) {
    parts.push(new Date(snapshot.createdAt * 1000).toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'short' }));
  }
  if (snapshot.sizeBytes !== null) parts.push(formatSnapshotSize(snapshot.sizeBytes));
  if (snapshot.status === 'loaded') parts.push('Loaded');
  if (snapshot.status === 'incompatible') parts.push('Cannot be loaded by this emulator');
  return parts.join(' · ');
}

/**
 * Why `typed` cannot be a new snapshot's name, or null when Tether would take it: the rules for
 * every name made from a browser, and not a name another snapshot of the emulator has.
 */
export function snapshotNameProblem(typed: string, snapshots: readonly EmulatorSnapshot[]): string | null {
  const characters = Array.from(typed);
  if (characters.length === 0 || typed.trim() === '') return 'A snapshot needs a name.';
  if (characters.length > MAX_SNAPSHOT_NAME) {
    return `A snapshot name made from a browser can be at most ${MAX_SNAPSHOT_NAME} characters long.`;
  }
  if (typed.trim() !== typed || typed.includes('  ')) {
    return 'A snapshot name cannot start or end with a space or have two spaces in a row.';
  }
  const bad = characters.find((character) => !/^[\p{Alphabetic}\p{N} \-_.,()'’+]$/u.test(character));
  if (bad !== undefined) {
    const shown = /^[!-~]$/.test(bad)
      ? `"${bad}"`
      : `U+${bad.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}`;
    return `A snapshot name can hold letters, digits, spaces and - _ . , ( ) ' + only, not ${shown}.`;
  }
  if (typed.startsWith('.')) return 'A snapshot name cannot start with a dot.';
  if (typed === QUICK_BOOT_SNAPSHOT) return `${QUICK_BOOT_SNAPSHOT} is the emulator's own Quick Boot snapshot; choose another name.`;
  const lowered = typed.toLowerCase();
  if (snapshots.some((snapshot) => snapshot.name.toLowerCase() === lowered)) {
    return `This emulator already has a snapshot named “${typed}”.`;
  }
  return null;
}

/** The arguments of `save_emulator_snapshot`, or the reason they cannot be sent. */
export function saveArgs(
  typed: string,
  snapshots: readonly EmulatorSnapshot[],
): { args: { name: string } } | { error: string } {
  const problem = snapshotNameProblem(typed, snapshots);
  return problem === null ? { args: { name: typed } } : { error: problem };
}

/** A name the Save field starts with that no snapshot has yet: "Snapshot 1", "Snapshot 2"… */
export function suggestedSnapshotName(snapshots: readonly EmulatorSnapshot[]): string {
  for (let number = 1; ; number += 1) {
    const name = `Snapshot ${number}`;
    if (snapshotNameProblem(name, snapshots) === null) return name;
  }
}
