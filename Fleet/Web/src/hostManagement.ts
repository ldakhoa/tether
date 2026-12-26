import { hubRequest, segment } from './hubRequest.ts';
import type { AgentHost } from './macOperations.ts';

export const hostsRoute = '/api/v1/admin/hosts';
export const invitesRoute = '/api/v1/admin/invites';

export interface ManagedHost extends AgentHost {
  tether_version: string | null;
  takes_updates: boolean | null;
  newest_version: string | null;
  updating?: { version: string; stage: string } | null;
  update_failed?: { version: string; message: string; down?: boolean; stage?: string } | null;
  retires_at: number | null;
  kept_because: string | null;
  last_seen: number | null;
}

export interface JoinInstructions {
  host: { name: string; id: string };
  token: string;
  command: string;
  grants: string;
  join: { command: string; linux_command: string; expires_in: number };
}

export function addHost(name: string, confirm: string) {
  if (!name.trim() || name.trim() !== confirm) throw Error('Type the name exactly.');
  return hubRequest<JoinInstructions>(hostsRoute, { body: { name: name.trim(), confirm } });
}

export function removeHost(host: Pick<ManagedHost, 'id' | 'name'>, confirm: string) {
  if (!confirm || confirm !== host.name) throw Error('Type the name exactly.');
  return hubRequest('/api/hosts/' + segment(host.id) + '/remove', { body: { confirm } });
}

export interface UpdateRow {
  id: string;
  name: string;
  result: string;
  runs?: string | null;
  stage?: string;
  reason?: string;
  message?: string;
  workers?: { id: string; name: string }[];
  shared_installation?: boolean;
  down?: boolean;
}

export function updateReason(row: UpdateRow) {
  if (row.message) return row.message;
  switch (row.reason) {
    case 'updated_by_its_machine': return 'Run tether update on the machine or enable hub_updates in its workers file.';
    case 'no_supervisor': return 'Start the worker supervisor on that machine first.';
    case 'no_service': return 'The update needs Tether running as a service.';
    case 'too_old': return 'Update Tether on this Mac first.';
    case 'busy': return 'The Mac is busy. Try again after its current work finishes.';
    case 'hub_here': return 'Update the hub on its own computer.';
    default: return row.reason;
  }
}

export interface HostUpdate {
  id: string;
  version: string;
  settled: boolean;
  hosts: UpdateRow[];
}

type Preview = { dry_run: true; version: string; hosts: UpdateRow[] };

export async function planUpdate(selected: string[], version: string, now: boolean) {
  if (!selected.length) throw Error('Choose at least one Mac.');
  const hosts = [...new Set(selected)];
  const plan = await hubRequest<Preview>(hostsRoute + '/update', {
    body: { hosts, ...(version.trim() && { version: version.trim() }), now, dry_run: true },
  });
  if (plan.dry_run !== true || !plan.version || !plan.hosts?.length) throw Error('The hub did not return a preview.');
  return { ...plan, now, selected: hosts };
}

export function startUpdate(plan: Awaited<ReturnType<typeof planUpdate>>) {
  // Even when every Mac was selected, do not include Macs that joined after the review.
  if (!plan.hosts.some(row => row.result === 'update')) throw Error('No Mac is ready to update.');
  return hubRequest<HostUpdate>(hostsRoute + '/update', {
    body: { hosts: plan.selected, version: plan.version, now: plan.now },
  });
}

export function removeInvite(id: string) {
  return hubRequest(invitesRoute + '/' + segment(id), { method: 'DELETE' });
}
