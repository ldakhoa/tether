// The New Simulator dialog without the DOM: what `list_simulator_models` offers, grouped by
// family, the OS versions or Android system images that run each device type, the name the Mac's
// sheet would suggest, an Android emulator's AVD ID and the checks Tether makes on a name a
// browser sends. Apple simulators and Android emulators are two platforms the dialog switches
// between, as the Mac's sheet does. Rendered by NewSimulatorDialog.tsx and checked under Node.

import type { RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

/** The tool that lists device types and OS versions, and the one that makes a simulator. */
export const LIST_MODELS_TOOL = 'list_simulator_models';
export const CREATE_TOOL = 'create_simulator';

/** The longest name Tether accepts from a browser (`MAX_REMOTE_SIMULATOR_NAME` in the core). */
export const MAX_SIMULATOR_NAME = 64;

export interface SimulatorModel {
  id: string;
  name: string;
  platform: string;
  /** An Android profile's screen, such as "1080 × 2424, 420 dpi". */
  hardware?: string;
  /** Runtime ids that run this type, newest first. */
  runtimes: string[];
}

export interface SimulatorRuntime {
  id: string;
  name: string;
  platform: string;
  version: string;
}

/** A platform the Mac cannot make devices for now, and why (Android without a system image). */
export interface UnavailablePlatform {
  platform: string;
  reason: string;
}

export interface SimulatorCatalog {
  models: SimulatorModel[];
  runtimes: SimulatorRuntime[];
  /** Absent from older Macs, which list Apple simulators only. */
  unavailable?: UnavailablePlatform[];
}

/** The two kinds of device the dialog makes. */
export type NewDevicePlatform = 'apple' | 'android';

/** Whether a catalog platform ("android", as the core writes it) is Android's. */
export const isAndroidPlatform = (platform: string): boolean => platform.toLowerCase() === 'android';

const platformOf = (model: SimulatorModel): NewDevicePlatform => (isAndroidPlatform(model.platform) ? 'android' : 'apple');

export interface ModelGroup {
  label: string;
  models: SimulatorModel[];
}

/** Families in the order the Mac lists platforms, each named as people say it. */
const FAMILIES: ReadonlyArray<readonly [platform: string, label: string]> = [
  ['iOS', 'iPhone'],
  ['iPadOS', 'iPad'],
  ['watchOS', 'Apple Watch'],
  ['tvOS', 'Apple TV'],
  ['visionOS', 'Apple Vision'],
  ['android', 'Android'],
];

const isString = (value: unknown): value is string => typeof value === 'string';

/** Reads `list_simulator_models` with `format: "json"`, keeping only well-formed entries. */
export function parseSimulatorCatalog(result: RemoteResult): SimulatorCatalog {
  const value = parseJSON<{ models?: unknown; runtimes?: unknown; unavailable?: unknown } | null>(result, 'simulator models');
  if (!Array.isArray(value?.models) || !Array.isArray(value.runtimes)) {
    throw new Error('Tether sent an invalid list of simulator models.');
  }
  const runtimes = (value.runtimes as Array<Partial<SimulatorRuntime> | null>).filter(
    (runtime): runtime is SimulatorRuntime =>
      isString(runtime?.id) && isString(runtime.name) && isString(runtime.platform) && isString(runtime.version),
  );
  const known = new Set(runtimes.map((runtime) => runtime.id));
  const models = (value.models as Array<Partial<SimulatorModel> | null>)
    .filter((model): model is SimulatorModel =>
      isString(model?.id) && isString(model.name) && isString(model.platform) && Array.isArray(model.runtimes))
    .map((model) => {
      const { hardware, ...rest } = model;
      return {
        ...rest,
        ...(isString(hardware) && hardware !== '' ? { hardware } : {}),
        runtimes: model.runtimes.filter((id) => isString(id) && known.has(id)),
      };
    })
    .filter((model) => model.runtimes.length > 0);
  const unavailable = (Array.isArray(value.unavailable) ? value.unavailable as Array<Partial<UnavailablePlatform> | null> : [])
    .filter((entry): entry is UnavailablePlatform => isString(entry?.platform) && isString(entry.reason));
  return { models, runtimes, unavailable };
}

/** The platforms the dialog offers: Apple when a simulator can be made, Android when an emulator
 * can be or the Mac says why not (its SDK has no system image), as the Mac's sheet does. */
export function platformsIn(catalog: SimulatorCatalog): NewDevicePlatform[] {
  const offered: NewDevicePlatform[] = [];
  if (catalog.models.some((model) => platformOf(model) === 'apple')) offered.push('apple');
  if (catalog.models.some((model) => platformOf(model) === 'android')
    || (catalog.unavailable ?? []).some((entry) => isAndroidPlatform(entry.platform))) {
    offered.push('android');
  }
  return offered;
}

/** Why `platform` cannot be made now, when the Mac said so. */
export function unavailableReason(catalog: SimulatorCatalog, platform: NewDevicePlatform): string | null {
  if (catalog.models.some((model) => platformOf(model) === platform)) return null;
  return (catalog.unavailable ?? []).find((entry) => (isAndroidPlatform(entry.platform) ? 'android' : 'apple') === platform)?.reason ?? null;
}

/** The device types under a heading per family, families in the Mac's order, types as listed;
 * only `platform`'s when given. */
export function groupModels(catalog: SimulatorCatalog, platform?: NewDevicePlatform): ModelGroup[] {
  const models = catalog.models.filter((model) => platform === undefined || platformOf(model) === platform);
  const family = (model: SimulatorModel) => (isAndroidPlatform(model.platform) ? 'android' : model.platform);
  const groups = FAMILIES
    .map(([name, label]) => ({ label, models: models.filter((model) => family(model) === name) }))
    .filter((group) => group.models.length > 0);
  const others = models.filter((model) => !FAMILIES.some(([name]) => name === family(model)));
  return others.length > 0 ? [...groups, { label: 'Other', models: others }] : groups;
}

/** The OS versions that run `modelId`, newest first; none for an unknown type. */
export function runtimesFor(catalog: SimulatorCatalog, modelId: string | null): SimulatorRuntime[] {
  const model = catalog.models.find((candidate) => candidate.id === modelId);
  if (!model) return [];
  return model.runtimes
    .map((id) => catalog.runtimes.find((runtime) => runtime.id === id))
    .filter((runtime): runtime is SimulatorRuntime => runtime !== undefined)
    .sort((a, b) => compareVersions(b.version, a.version));
}

/** Compares dotted versions number by number ("26.10" is newer than "26.9"). */
export function compareVersions(a: string, b: string): number {
  const left = a.split('.').map((part) => Number.parseInt(part, 10) || 0);
  const right = b.split('.').map((part) => Number.parseInt(part, 10) || 0);
  for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
    const difference = (left[index] ?? 0) - (right[index] ?? 0);
    if (difference !== 0) return difference;
  }
  return 0;
}

/** What the dialog holds, as the Mac's `CreateSimulatorForm` does. */
export interface NewSimulatorForm {
  /** Apple simulators or Android emulators. Absent means Apple. */
  platform?: NewDevicePlatform;
  modelId: string | null;
  runtimeId: string | null;
  name: string;
  /** Whether the person typed a name of their own; until then the name follows the type. */
  nameEdited: boolean;
}

/** Starts on the first device type (an iPhone when there is one) and the newest OS for it. */
export function initialForm(catalog: SimulatorCatalog): NewSimulatorForm {
  const platform = platformsIn(catalog)[0] ?? 'apple';
  return selectPlatform(catalog, { platform, modelId: null, runtimeId: null, name: '', nameEdited: false }, platform);
}

/** Switches to `platform` and its first device type, as the Mac's platform tiles do. */
export function selectPlatform(catalog: SimulatorCatalog, form: NewSimulatorForm, platform: NewDevicePlatform): NewSimulatorForm {
  const first = groupModels(catalog, platform)[0]?.models[0] ?? null;
  const switched = selectModel(catalog, { ...form, platform }, first?.id ?? null);
  // The name a type suggested does not carry over to a platform without types.
  return first || form.nameEdited ? switched : { ...switched, name: '' };
}

/** Picks a device type and the newest OS that runs it; the name follows unless it was edited. */
export function selectModel(catalog: SimulatorCatalog, form: NewSimulatorForm, modelId: string | null): NewSimulatorForm {
  const model = catalog.models.find((candidate) => candidate.id === modelId) ?? null;
  return {
    platform: model ? platformOf(model) : (form.platform ?? 'apple'),
    modelId: model?.id ?? null,
    runtimeId: runtimesFor(catalog, model?.id ?? null)[0]?.id ?? null,
    name: form.nameEdited || !model ? form.name : model.name,
    nameEdited: form.nameEdited,
  };
}

/** Takes a typed name. Clearing it, or typing the type's own name, lets it follow the type again. */
export function setName(catalog: SimulatorCatalog, form: NewSimulatorForm, name: string): NewSimulatorForm {
  const modelName = catalog.models.find((model) => model.id === form.modelId)?.name;
  return { ...form, name, nameEdited: name !== '' && name !== modelName };
}

/**
 * The AVD ID Tether makes an Android emulator's folder from its name, as the Mac's sheet shows
 * it: each run of characters other than A–Z, a–z, 0–9, `.`, `-` and `_` becomes one `_`, and `_`
 * and `.` are trimmed from the ends. Null when no letter or digit is left (`avdID(from:)` in
 * TetherAndroid).
 */
export function avdId(name: string): string | null {
  const trimmed = name.trim();
  if (trimmed === '') return null;
  const id = trimmed.replace(/[^A-Za-z0-9._-]+/g, '_').replace(/^[_.]+|[_.]+$/g, '');
  return /[A-Za-z0-9]/.test(id) ? id : null;
}

/**
 * Why Tether would refuse `name` from a browser, or null when it would take it. The same rules as
 * `check_remote_simulator_name` in the core: 1 to 64 characters; letters, digits, spaces and
 * - _ . , ( ) ' ’ +; no space at either end and no two in a row; at least one letter A–Z or digit,
 * which an Android AVD ID is made from. An empty name is reported as missing, which the dialog
 * shows only by disabling Create. On Android a name without a letter or digit is put as the Mac's
 * sheet puts it.
 */
export function nameProblem(name: string, platform: NewDevicePlatform = 'apple'): string | null {
  const characters = Array.from(name);
  const kind = platform === 'android' ? 'emulator' : 'simulator';
  const article = platform === 'android' ? 'An' : 'A';
  if (characters.length === 0 || name.trim() === '') return `${article} ${kind} needs a name.`;
  if (characters.length > MAX_SIMULATOR_NAME) {
    return `${article} ${kind} name can be at most ${MAX_SIMULATOR_NAME} characters long.`;
  }
  if (name.trim() !== name || name.includes('  ')) {
    return `${article} ${kind} name cannot start or end with a space or have two spaces in a row.`;
  }
  const bad = characters.find((character) => !/^[\p{Alphabetic}\p{N} \-_.,()'’+]$/u.test(character));
  if (bad !== undefined) {
    const shown = /^[!-~]$/.test(bad)
      ? `"${bad}"`
      : `U+${bad.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}`;
    return `${article} ${kind} name can hold letters, digits, spaces and - _ . , ( ) ' + only, not ${shown}.`;
  }
  if (!/[A-Za-z0-9]/.test(name)) {
    return `${article} ${kind} name needs at least one letter from A to Z or a digit from 0 to 9.`;
  }
  return null;
}

/** Whether Create can be pressed: a type, an OS that runs it, and a name Tether would take. */
export function canCreate(catalog: SimulatorCatalog, form: NewSimulatorForm): boolean {
  return runtimesFor(catalog, form.modelId).some((runtime) => runtime.id === form.runtimeId)
    && nameProblem(form.name, form.platform) === null;
}

/** The arguments `create_simulator` takes for the form: the type's id and the OS version, or for
 * Android the system image's id (several images share a version). */
export function createArguments(catalog: SimulatorCatalog, form: NewSimulatorForm): Record<string, string> | null {
  if (!canCreate(catalog, form) || form.modelId === null) return null;
  const runtime = catalog.runtimes.find((candidate) => candidate.id === form.runtimeId)!;
  const osVersion = isAndroidPlatform(runtime.platform) ? runtime.id : runtime.version;
  return { name: form.name, model: form.modelId, os_version: osVersion };
}

/** The words the dialog uses for `platform`, as the Mac's sheet does. */
export function platformLabels(platform: NewDevicePlatform | undefined): {
  title: string; device: string; runtime: string; noRuntime: string;
} {
  return platform === 'android'
    ? {
      title: 'New Android Emulator',
      device: 'Device',
      runtime: 'System Image',
      noRuntime: 'No compatible Android system image is installed.',
    }
    : { title: 'New Simulator', device: 'Device Type', runtime: 'OS Version', noRuntime: 'No installed OS can run this device type.' };
}

/** The new simulator's id in `create_simulator`'s answer ("…, id ABC. It is shut down; …"). */
export function createdSimulatorId(answer: string): string | null {
  const at = answer.lastIndexOf(', id ');
  if (at < 0) return null;
  const id = answer.slice(at + ', id '.length).trim().split(/\s+/)[0]?.replace(/\.+$/, '') ?? '';
  return id === '' ? null : id;
}
