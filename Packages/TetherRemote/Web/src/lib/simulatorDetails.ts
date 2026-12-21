// What the Info tab says about a simulator: whether it runs slim, and whether its runtime has a
// shared cache. The host answers `describe_simulator`; the wording matches the Mac app's Info tab
// (`SlimDetails` and `SharedCacheDetails` in the app's InspectorView.swift).

import type { RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

export const DESCRIBE_SIMULATOR = 'describe_simulator';
export const BUILD_SHARED_CACHE = 'build_shared_cache';
export const RESTART_DEVICE = 'restart_device';

export type SharedCacheStatus = 'present' | 'missing' | 'restart_needed';

/** `describe_simulator`'s JSON. */
export interface SimulatorDetails {
  slim: boolean;
  /** Whether this simulator's runtime is offered a slim start (the host decides). */
  slimOffered: boolean;
  /** The service tier a fleet run started it with, for this boot only. */
  serviceTier?: string;
  /** With a service tier, the features it kept on, sorted. */
  keptFeatures: string[];
  /** Absent when the host can't tell. */
  sharedCache?: SharedCacheStatus;
  runtime?: string;
  /** A build of its runtime's shared cache is running on the host, whoever started it. */
  building: boolean;
}

const STATUSES: readonly SharedCacheStatus[] = ['present', 'missing', 'restart_needed'];

export function parseSimulatorDetails(result: RemoteResult | null | undefined): SimulatorDetails {
  const json = parseJSON<Record<string, unknown>>(result, 'simulator details');
  const status = typeof json.shared_cache === 'string' && (STATUSES as readonly string[]).includes(json.shared_cache)
    ? json.shared_cache as SharedCacheStatus
    : undefined;
  return {
    slim: json.slim === true,
    slimOffered: json.slim_offered === true,
    serviceTier: typeof json.service_tier === 'string' ? json.service_tier : undefined,
    sharedCache: status,
    keptFeatures: Array.isArray(json.kept_features)
      ? json.kept_features.filter((item): item is string => typeof item === 'string')
      : [],
    runtime: typeof json.runtime === 'string' ? json.runtime : undefined,
    building: json.building === true,
  };
}

// MARK: Slim

/** The Version row's value: Slim, Full, or the fleet tier. */
export function slimVersion(details: SimulatorDetails): string {
  if (details.serviceTier === 'lean') return 'Lean';
  return details.slim ? 'Slim' : 'Full';
}

/** Whether the Version row has an (i) button: a slim simulator, or one that could start slim. */
export function showsSlimDetails(details: SimulatorDetails): boolean {
  return details.slim || details.slimOffered || details.serviceTier !== undefined;
}

export function slimExplanation(details: SimulatorDetails): string {
  if (details.serviceTier) {
    if (details.serviceTier === 'stock') return 'A fleet run started this simulator with its normal services for this boot.';
    const summary = details.serviceTier === 'lean'
      ? 'A fleet run turned off some background services'
      : 'A fleet run turned off most background services';
    const kept = details.keptFeatures.length ? ` Features kept on: ${details.keptFeatures.join(', ')}.` : '';
    return `${summary} until this simulator shuts down.${kept}`;
  }
  return details.slim
    ? 'Started without background services that testing rarely needs, such as Siri, Spotlight indexing, iCloud and analytics. It starts sooner and uses less memory.'
    : 'Runs every background service. A slim simulator leaves out services that testing rarely needs, such as Siri, Spotlight indexing, iCloud and analytics, so it starts sooner and uses less memory.';
}

/** The restart button's title, or null when there is no other way to offer. */
export function slimRestartTitle(details: SimulatorDetails): string | null {
  if (details.serviceTier) return 'Restart with Saved Settings';
  if (details.slim) return 'Restart as Full Simulator';
  return details.slimOffered ? 'Restart as Slim Simulator' : null;
}

/**
 * The line under the restart button. Restart as Slim (or Full) Simulator is remembered by the
 * host, as in the Mac app; a fleet run's restart keeps the saved settings.
 */
export function slimFootnote(details: SimulatorDetails): string {
  return details.serviceTier ? 'Your saved settings haven’t changed.' : 'Tether starts this simulator the same way from now on.';
}

/** `restart_device`'s arguments for the restart button. */
export function slimRestartArguments(details: SimulatorDetails): Record<string, unknown> {
  return details.serviceTier ? {} : { slim: !details.slim };
}

// MARK: Shared cache

/** The Shared Cache row's value, or null when the Info tab shows no such row. */
export function sharedCacheValue(details: SimulatorDetails | null): string | null {
  switch (details?.sharedCache) {
    case 'missing': return 'Missing';
    case 'restart_needed': return 'Restart Needed';
    default: return null;
  }
}

export const SHARED_CACHE_TITLE = 'Shared Cache';
export const SHARED_CACHE_BUILD = 'Build Cache';
export const SHARED_CACHE_RESTART = 'Restart Simulator';
export const SHARED_CACHE_BUILDING = 'Building… This takes a few minutes.';

export function sharedCacheExplanation(details: SimulatorDetails): string {
  const what = 'The shared cache joins the system libraries into one file that every process of the simulator maps once.';
  if (details.sharedCache === 'restart_needed') {
    return `${what} It was built after this simulator started, so the simulator uses it once it restarts.`;
  }
  return `${what} This runtime has none, so each process loads its own copy of the libraries: the simulator uses several times the memory and starts more slowly. `
    + 'Building it takes a few minutes and about 4 GB, once per runtime for this version of macOS; a macOS update can mean building it again. '
    + 'Running simulators use it after a restart.';
}

/**
 * `build_shared_cache`'s arguments from the page: none. The host builds the runtime of the
 * device the call is for; a browser may not name one (`REMOTE_TOOLS` in tools/remote.rs).
 */
export function sharedCacheBuildArguments(): Record<string, unknown> {
  return {};
}

/** "iOS 26.3" for `com.apple.CoreSimulator.SimRuntime.iOS-26-3`, or null for another form. */
export function runtimeName(runtime: string | undefined): string | null {
  const match = runtime?.match(/SimRuntime\.([A-Za-z]+)-(\d+(?:-\d+)*)$/);
  return match ? `${match[1]} ${match[2].replace(/-/g, '.')}` : null;
}

/** The question before a build, naming the runtime. */
export function sharedCacheQuestion(details: SimulatorDetails): string {
  const name = runtimeName(details.runtime);
  return name ? `Build the shared cache of ${name}?` : 'Build the shared cache of this runtime?';
}

export const SHARED_CACHE_QUESTION_MESSAGE =
  'The Mac builds it in the background: it takes a few minutes and about 4 GB of disk space. Simulators of this runtime use it after a restart.';

/** How often the Info tab reads a simulator's details again: sooner while a build runs. */
export const SIMULATOR_DETAILS_REFRESH_MS = 5000;
export const SIMULATOR_DETAILS_BUILDING_REFRESH_MS = 2500;

export function sharedCacheFailure(message: string): string {
  return `The cache wasn’t built: ${message}`;
}

export function sharedCacheCommands(details: SimulatorDetails): string {
  const runtime = details.runtime ?? '<runtime>';
  return `In Terminal: xcrun simctl runtime dyld_shared_cache update ${runtime} builds it, and the same with remove deletes it.`;
}
