// The Edit… and Duplicate… dialogs for a stopped Android emulator, without the DOM. Edit reads
// the settings with `edit_emulator` and `format: "json"`, and saves only what changed; Duplicate
// sends a name to `duplicate_emulator`. Tether checks both again, with the same bounds.

import type { Device, RemoteResult } from '../types.ts';
import { avdId, createdSimulatorId, nameProblem } from './newSimulator.ts';
import { parseJSON } from './tools.ts';

export const EDIT_TOOL = 'edit_emulator';
export const DUPLICATE_TOOL = 'duplicate_emulator';

/** The memory Tether accepts for an emulator, in MB. */
export const MIN_MEMORY_MB = 512;
export const MAX_MEMORY_MB = 65_536;
/** The processor cores Tether accepts. */
export const MAX_CORES = 64;

export type BootOption = 'quick' | 'cold';

export interface EmulatorSettings {
  name: string;
  memoryMB: number;
  cores: number;
  /** Shown, never changed: growing it loses the emulator's recent data. */
  storageMB: number;
  boot: BootOption;
  /** This Mac's processor cores, which bound the choices. */
  hostCores: number;
}

/** Whether a row's menu offers Edit… and Duplicate…: a stopped Android emulator on a host that
 * offers the tool. */
export function canEditEmulator(device: Device, tools: ReadonlySet<string>): boolean {
  return device.kind === 'emulator' && device.platform === 'android' && device.state === 'shutdown'
    && tools.has(EDIT_TOOL);
}

export function canDuplicateEmulator(device: Device, tools: ReadonlySet<string>): boolean {
  return device.kind === 'emulator' && device.platform === 'android' && device.state === 'shutdown'
    && tools.has(DUPLICATE_TOOL);
}

const whole = (value: unknown, min: number, max: number): number | null =>
  typeof value === 'number' && Number.isInteger(value) && value >= min && value <= max ? value : null;

/** Reads `edit_emulator`'s JSON. */
export function parseEmulatorSettings(result: RemoteResult): EmulatorSettings {
  const raw = parseJSON<Record<string, unknown>>(result, 'emulator settings');
  const memoryMB = whole(raw?.memory_mb, 1, MAX_MEMORY_MB);
  const cores = whole(raw?.cores, 1, MAX_CORES);
  const storageMB = whole(raw?.storage_mb, 0, Number.MAX_SAFE_INTEGER);
  if (typeof raw?.name !== 'string' || memoryMB === null || cores === null || storageMB === null) {
    throw new Error('Tether sent emulator settings the page cannot read.');
  }
  return {
    name: raw.name,
    memoryMB,
    cores,
    storageMB,
    boot: raw.boot === 'cold' ? 'cold' : 'quick',
    hostCores: whole(raw.host_cores, 1, MAX_CORES) ?? cores,
  };
}

/** Common sizes up to 16 GB, and the current one. */
export function memoryChoices(settings: EmulatorSettings): number[] {
  const common = [1024, 1536, 2048, 3072, 4096, 6144, 8192, 12_288, 16_384];
  return [...new Set([...common, settings.memoryMB])].sort((a, b) => a - b);
}

/** One core up to every core of this Mac, and the current number. */
export function coreChoices(settings: EmulatorSettings): number[] {
  const all = Array.from({ length: Math.min(settings.hostCores, MAX_CORES) }, (_, index) => index + 1);
  return [...new Set([...all, settings.cores])].sort((a, b) => a - b);
}

/** "512 MB", "1.5 GB", "2 GB". */
export function sizeLabel(megabytes: number): string {
  if (megabytes < 1024) return `${megabytes} MB`;
  const gigabytes = megabytes / 1024;
  return Number.isInteger(gigabytes) ? `${gigabytes} GB` : `${Math.round(gigabytes * 10) / 10} GB`;
}

export const BOOT_LABELS: Record<BootOption, string> = { quick: 'Quick Boot', cold: 'Cold Boot' };

export const BOOT_EXPLANATIONS: Record<BootOption, string> = {
  quick: 'Starts where it left off, and saves its state when it shuts down.',
  cold: 'Starts Android from the beginning every time. Slower, but never resumes a stuck state.',
};

export interface EditForm {
  name: string;
  memoryMB: number;
  cores: number;
  boot: BootOption;
}

export const editForm = (settings: EmulatorSettings): EditForm => ({
  name: settings.name,
  memoryMB: settings.memoryMB,
  cores: settings.cores,
  boot: settings.boot,
});

/** Why Tether would refuse the name, or null. A name left as it was is always fine. */
export function editNameProblem(settings: EmulatorSettings, form: EditForm): string | null {
  const name = form.name.trim();
  if (name === settings.name.trim()) return null;
  return nameProblem(name, 'android');
}

/** What Save sends: only the settings that changed, or null when nothing did. */
export function editArguments(settings: EmulatorSettings, form: EditForm): Record<string, string | number> | null {
  const args: Record<string, string | number> = {};
  const name = form.name.trim();
  if (name !== settings.name.trim()) args.name = name;
  if (form.memoryMB !== settings.memoryMB) args.memory_mb = form.memoryMB;
  if (form.cores !== settings.cores) args.cores = form.cores;
  if (form.boot !== settings.boot) args.boot = form.boot;
  return Object.keys(args).length ? args : null;
}

export function canSave(settings: EmulatorSettings, form: EditForm): boolean {
  return editArguments(settings, form) !== null && editNameProblem(settings, form) === null;
}

/** Whether the next start is a cold boot whatever the boot option says: the emulator can't
 * resume a state saved with other hardware. */
export function changesHardware(settings: EmulatorSettings, form: EditForm): boolean {
  return form.memoryMB !== settings.memoryMB || form.cores !== settings.cores;
}

/** AVD IDs of the Android devices listed, lowercased: the file system ignores case. */
export function takenAvdIds(devices: readonly Device[]): Set<string> {
  return new Set(devices.filter((device) => device.platform === 'android').map((device) => device.id.toLowerCase()));
}

const free = (candidate: string, taken: ReadonlySet<string>): boolean => {
  const id = avdId(candidate);
  return id !== null && !taken.has(id.toLowerCase()) && nameProblem(candidate, 'android') === null;
};

/** "Pixel Copy", or "Pixel Copy 2" and on when that AVD ID is taken. */
export function suggestedCopyName(name: string, taken: ReadonlySet<string>): string {
  const base = `${name.trim()} Copy`;
  if (free(base, taken)) return base;
  for (let number = 2; number <= 99; number += 1) {
    if (free(`${base} ${number}`, taken)) return `${base} ${number}`;
  }
  return base;
}

/** Why the copy's name can't be used, or null (also while it is empty: Duplicate is disabled). */
export function duplicateNameProblem(name: string, taken: ReadonlySet<string>): string | null {
  const trimmed = name.trim();
  if (trimmed === '') return null;
  const problem = nameProblem(trimmed, 'android');
  if (problem) return problem;
  const id = avdId(trimmed);
  if (id && taken.has(id.toLowerCase())) return `An emulator with the AVD ID ${id} already exists.`;
  return null;
}

/** What Duplicate sends, or null when it can't be pressed. */
export function duplicateArguments(name: string, taken: ReadonlySet<string>): { name: string } | null {
  const trimmed = name.trim();
  if (trimmed === '' || duplicateNameProblem(trimmed, taken)) return null;
  return { name: trimmed };
}

/** The copy's ID from `duplicate_emulator`'s answer ("…, id Pixel_Copy. It is shut down…"). */
export const duplicatedId = createdSimulatorId;
