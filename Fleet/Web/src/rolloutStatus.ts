// The simulation exports just these public facts. Never display an installer checkpoint,
// release metadata, an error from JSON.parse, or free text from a file.
const format = 'tether-rollout-simulation-v1';
export const reportLimit = 64 * 1024;

export const stateLabel = {
  disabled: 'Disabled', running: 'Running', paused: 'Paused', stopped: 'Stopped', complete: 'Complete',
};
export const roleLabel = { worker: 'Worker', hub_and_workers: 'Hub and workers' };
export const phaseLabel = {
  pending: 'Pending', staging: 'Staging', verified_artifact: 'Artifact verified', draining: 'Draining',
  switching: 'Switching versions', restarting: 'Restarting', observing: 'Checking health',
  verified: 'Verified', stopped: 'Stopped', restored: 'Restored', quarantined: 'Quarantined',
};
export const migrationLabel = {
  none: 'None', pending: 'Pending', applied: 'Applied', restored: 'Restored', failed: 'Failed',
};
export const rollbackLabel = {
  unavailable: 'Unavailable', eligible: 'Eligible', returned: 'Returned to prior version', failed: 'Failed',
};
export const incidents = {
  service: ['Service unavailable', 'Check that a compatible service is installed and permitted to update.'],
  unverified: ['Signature unverified', 'Obtain an approved signed release. A checksum alone is insufficient.'],
  artifact: ['Artifact check failed', 'Compare the staged package with the approved release.'],
  compatibility: ['Incompatible state', 'Check the state format and ensure a safe return to the prior version.'],
  downgrade: ['Downgrade approval required', 'An operator must explicitly approve the downgrade to this target version.'],
  busy: ['Machine in use', 'Wait for current work to finish and check spare capacity.'],
  changed: ['Installation changed', 'Confirm the installed build and review the plan again.'],
  operator_stop: ['Stopped by an operator', 'Leave the service stopped until its operator requests a start.'],
  disconnected: ['Connection lost', 'Confirm the running version and service health after reconnecting.'],
  migration: ['Migration failed', 'Check the saved state and schema before considering recovery.'],
  health: ['Health check failed', 'Check the service and confirm it can finish useful work.'],
  timeout: ['Time ran out', 'Confirm what finished and review the maintenance window.'],
  uncertain: ['Update outcome unknown', 'Inspect the installed version and state before repeating any step.'],
  rollback: ['Rollback failed', 'Keep the installation isolated and recover from a verified backup.'],
};

export type Machine = {
  slot: number;
  role: keyof typeof roleLabel;
  prior: string;
  observed: string | null;
  phase: keyof typeof phaseLabel;
  healthSeconds: number;
  downgradeApproved: boolean;
  operatorStopped: boolean;
  migration: keyof typeof migrationLabel;
  rollback: keyof typeof rollbackLabel;
  incident: keyof typeof incidents | null;
};

export type Rollout = {
  format: typeof format;
  target: string;
  state: keyof typeof stateLabel;
  recoveryPending: boolean;
  pilot: number | null;
  machines: Machine[];
};

function record(value: unknown, fields: string[]): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value)
    && Object.keys(value).length === fields.length && fields.every(key => Object.hasOwn(value, key));
}

function known(labels: object, value: unknown) {
  return typeof value === 'string' && Object.hasOwn(labels, value);
}

function version(value: unknown): value is string {
  return typeof value === 'string' && /^(?:0|[1-9]\d{0,5})(?:\.(?:0|[1-9]\d{0,5})){2}$/.test(value);
}

function downgrade(prior: string, target: string) {
  const from = prior.split('.').map(Number);
  const to = target.split('.').map(Number);
  const index = from.findIndex((part, i) => part !== to[i]);
  return index >= 0 && from[index] > to[index];
}

function machine(row: unknown, slot: number, target: string, pilot: number | null): row is Machine {
  return record(row, ['slot', 'role', 'prior', 'observed', 'phase', 'healthSeconds', 'downgradeApproved',
    'operatorStopped', 'migration', 'rollback', 'incident'])
    && row.slot === slot && known(roleLabel, row.role) && version(row.prior)
    && (row.observed === null || version(row.observed)) && known(phaseLabel, row.phase)
    && (row.phase !== 'verified' || (pilot !== null && row.observed === target
      && row.incident === null && row.migration === 'applied' && row.rollback === 'eligible'
      && (!downgrade(row.prior, target) || row.downgradeApproved === true)
      && (slot !== pilot || row.healthSeconds === 600)))
    && (row.phase !== 'restored' || (row.observed === row.prior && row.rollback === 'returned'))
    && typeof row.operatorStopped === 'boolean' && (!row.operatorStopped || row.observed === null)
    && typeof row.healthSeconds === 'number' && Number.isInteger(row.healthSeconds)
    && row.healthSeconds >= 0 && row.healthSeconds <= 600 && typeof row.downgradeApproved === 'boolean'
    && known(migrationLabel, row.migration) && known(rollbackLabel, row.rollback)
    && (row.incident === null || known(incidents, row.incident));
}

function valid(value: unknown): value is Rollout {
  if (!record(value, ['format', 'target', 'state', 'recoveryPending', 'pilot', 'machines'])) return false;
  const { target, pilot, machines, state, recoveryPending } = value;
  return value.format === format && version(target) && known(stateLabel, state)
    && typeof recoveryPending === 'boolean' && (!recoveryPending || state === 'stopped')
    && Array.isArray(machines) && machines.length > 0 && machines.length <= 64
    && (pilot === null || (typeof pilot === 'number' && Number.isInteger(pilot) && pilot >= 1 && pilot <= machines.length))
    && machines.every((row, i) => machine(row, i + 1, target, pilot))
    && (state !== 'complete' || machines.every(row => row.phase === 'verified'))
    && (state !== 'stopped' || machines.some(row => row.incident !== null));
}

/** Only the CLI's closed projection can be a report. No partial results on invalid input. */
export function readRollout(text: string): Rollout | null {
  if (text.length > reportLimit || new TextEncoder().encode(text).length > reportLimit) return null;
  try {
    const value: unknown = JSON.parse(text);
    // The CLI writes plain words without spaces or escapes, and decimal integers.
    // Re-encoding in input order also detects duplicate keys JSON.parse silently dropped.
    return valid(value) && JSON.stringify(value) === text.replace(/[ \n\r\t]/g, '') ? value : null;
  } catch {
    return null;
  }
}
