// The run_goal switch of `tether serve`: two tools only a paired browser's list has, since agents
// may not change the setting. The host answers with the switch, whether it can change (not with
// --demo, and why), the setting's title and description from Tether's core, and whether each
// agent's own program is ready to run a goal's model.
import type { RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

export const GET_RUN_GOAL = 'get_run_goal_settings';
export const SET_RUN_GOAL = 'set_run_goal_settings';

export interface RunGoalSource {
  key: string;
  title: string;
  ready: boolean;
  problem?: string;
}

export interface RunGoalStatus {
  enabled: boolean;
  changeable: boolean;
  reason?: string;
  title: string;
  description: string;
  sources: RunGoalSource[];
}

export function offersRunGoal(names: ReadonlySet<string>): boolean {
  return names.has(GET_RUN_GOAL) && names.has(SET_RUN_GOAL);
}

const text = (value: unknown): value is string => typeof value === 'string';

/** Reads the host's answer, keeping only the fields the page shows. */
export function runGoalStatus(reply: RemoteResult): RunGoalStatus {
  const raw = parseJSON<Record<string, unknown> | null>(reply, 'goals setting');
  const sources = raw?.sources;
  if (!raw || typeof raw !== 'object' || typeof raw.enabled !== 'boolean' || typeof raw.changeable !== 'boolean'
    || !text(raw.title) || !text(raw.description) || (raw.reason != null && !text(raw.reason))
    || !Array.isArray(sources)) {
    throw new Error('Tether sent a goals setting the page cannot read.');
  }
  return {
    enabled: raw.enabled,
    changeable: raw.changeable,
    ...(text(raw.reason) ? { reason: raw.reason } : {}),
    title: raw.title,
    description: raw.description,
    sources: sources.map((item: unknown) => {
      const source = item as Record<string, unknown> | null;
      if (!source || !text(source.key) || !text(source.title) || typeof source.ready !== 'boolean'
        || (source.problem != null && !text(source.problem))) {
        throw new Error('Tether sent a goals setting the page cannot read.');
      }
      return {
        key: source.key, title: source.title, ready: source.ready,
        ...(text(source.problem) ? { problem: source.problem } : {}),
      };
    }),
  };
}

/** The arguments that turn it on or off, naming what the page showed so a stale tab changes nothing. */
export function runGoalChange(current: RunGoalStatus, enabled: boolean) {
  return { enabled, expected: current.enabled };
}

/** The core writes a missing program as a clause; on its own line it is a sentence. */
export function problemSentence(problem: string): string {
  const sentence = problem.charAt(0).toUpperCase() + problem.slice(1);
  return sentence.endsWith('.') ? sentence : sentence + '.';
}
