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
  /** Absent when the host can't tell. */
  sharedCache?: SharedCacheStatus;
  runtime?: string;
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
    runtime: typeof json.runtime === 'string' ? json.runtime : undefined,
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
    return `${summary} until this simulator shuts down.`;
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

export function sharedCacheFailure(message: string): string {
  return `The cache wasn’t built: ${message}`;
}

export function sharedCacheCommands(details: SimulatorDetails): string {
  const runtime = details.runtime ?? '<runtime>';
  return `In Terminal: xcrun simctl runtime dyld_shared_cache update ${runtime} builds it, and the same with remove deletes it.`;
}
