// The New Simulator dialog without the DOM: what `list_simulator_models` offers, grouped by
// family, the OS versions that run each device type, the name the Mac's sheet would suggest and
// the checks Tether makes on a name a browser sends. Rendered by NewSimulatorDialog.tsx and
// checked under Node.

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
  /** Runtime ids that run this type, newest first. */
  runtimes: string[];
}

export interface SimulatorRuntime {
  id: string;
  name: string;
  platform: string;
  version: string;
}

export interface SimulatorCatalog {
  models: SimulatorModel[];
  runtimes: SimulatorRuntime[];
}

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
];

const isString = (value: unknown): value is string => typeof value === 'string';

/** Reads `list_simulator_models` with `format: "json"`, keeping only well-formed entries. */
export function parseSimulatorCatalog(result: RemoteResult): SimulatorCatalog {
  const value = parseJSON<{ models?: unknown; runtimes?: unknown } | null>(result, 'simulator models');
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
    .map((model) => ({ ...model, runtimes: model.runtimes.filter((id) => isString(id) && known.has(id)) }))
    .filter((model) => model.runtimes.length > 0);
  return { models, runtimes };
}

/** The device types under a heading per family, families in the Mac's order, types as listed. */
export function groupModels(catalog: SimulatorCatalog): ModelGroup[] {
  const groups = FAMILIES
    .map(([platform, label]) => ({ label, models: catalog.models.filter((model) => model.platform === platform) }))
    .filter((group) => group.models.length > 0);
  const others = catalog.models.filter((model) => !FAMILIES.some(([platform]) => platform === model.platform));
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
  modelId: string | null;
  runtimeId: string | null;
  name: string;
  /** Whether the person typed a name of their own; until then the name follows the type. */
  nameEdited: boolean;
}

/** Starts on the first device type (an iPhone when there is one) and the newest OS for it. */
export function initialForm(catalog: SimulatorCatalog): NewSimulatorForm {
  const first = groupModels(catalog)[0]?.models[0] ?? null;
  return selectModel(catalog, { modelId: null, runtimeId: null, name: '', nameEdited: false }, first?.id ?? null);
}

/** Picks a device type and the newest OS that runs it; the name follows unless it was edited. */
export function selectModel(catalog: SimulatorCatalog, form: NewSimulatorForm, modelId: string | null): NewSimulatorForm {
  const model = catalog.models.find((candidate) => candidate.id === modelId) ?? null;
  return {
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
 * Why Tether would refuse `name` from a browser, or null when it would take it. The same rules as
 * `check_remote_simulator_name` in the core: 1 to 64 characters; letters, digits, spaces and
 * - _ . , ( ) ' ’ +; no space at either end and no two in a row. An empty name is reported as
 * missing, which the dialog shows only by disabling Create.
 */
export function nameProblem(name: string): string | null {
  const characters = Array.from(name);
  if (characters.length === 0 || name.trim() === '') return 'A simulator needs a name.';
  if (characters.length > MAX_SIMULATOR_NAME) {
    return `A simulator name can be at most ${MAX_SIMULATOR_NAME} characters long.`;
  }
  if (name.trim() !== name || name.includes('  ')) {
    return 'A simulator name cannot start or end with a space or have two spaces in a row.';
  }
  const bad = characters.find((character) => !/^[\p{Alphabetic}\p{N} \-_.,()'’+]$/u.test(character));
  if (bad !== undefined) {
    const shown = /^[!-~]$/.test(bad)
      ? `"${bad}"`
      : `U+${bad.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}`;
    return `A simulator name can hold letters, digits, spaces and - _ . , ( ) ' + only, not ${shown}.`;
  }
  return null;
}

/** Whether Create can be pressed: a type, an OS that runs it, and a name Tether would take. */
export function canCreate(catalog: SimulatorCatalog, form: NewSimulatorForm): boolean {
  return runtimesFor(catalog, form.modelId).some((runtime) => runtime.id === form.runtimeId)
    && nameProblem(form.name) === null;
}

/** The arguments `create_simulator` takes for the form: the type's id and the OS version. */
export function createArguments(catalog: SimulatorCatalog, form: NewSimulatorForm): Record<string, string> | null {
  if (!canCreate(catalog, form) || form.modelId === null) return null;
  const runtime = catalog.runtimes.find((candidate) => candidate.id === form.runtimeId)!;
  return { name: form.name, model: form.modelId, os_version: runtime.version };
}

/** The new simulator's id in `create_simulator`'s answer ("…, id ABC. It is shut down; …"). */
export function createdSimulatorId(answer: string): string | null {
  const at = answer.lastIndexOf(', id ');
  if (at < 0) return null;
  const id = answer.slice(at + ', id '.length).trim().split(/\s+/)[0]?.replace(/\.+$/, '') ?? '';
  return id === '' ? null : id;
}
