import { hubRequest, segment } from './hubRequest.ts';

export interface AgentHost {
  id: string;
  name: string;
  connected: boolean;
  agent_draining: boolean;
  agent_slots: number | null;
}

export function agentStatus(host: AgentHost) {
  const slots = host.agent_slots;
  const access = host.agent_draining ? slots === 0 ? 'Drained' : 'Paused' : 'Accepting agents';
  if (!host.connected || slots === null) return host.agent_draining ? 'Paused · Mac offline' : 'Mac offline';
  return access + ' · ' + slots + (slots === 1 ? ' agent slot in use' : ' agent slots in use');
}

export function pauseAgents(id: string, pause: boolean) {
  return hubRequest<{ ok: boolean; draining: boolean }>(
    '/api/hosts/' + segment(id) + (pause ? '/drain' : '/resume'), { method: 'POST' });
}

export interface Issue {
  kind: string;
  severity: 'problem' | 'warning';
  host_id: string | null;
  label: string | null;
  device_id: string | null;
  device: string | null;
  file: string | null;
  pool: string | null;
  slot: number | null;
  baseline: string | null;
  count: number | null;
  reason: string | null;
  since: number | null;
  action: { kind: 'guide'; anchor: string } | { kind: 'resume' };
}

const descriptions: Record<string, string> = {
  'mac.offline': 'Mac offline', 'mac.refused': 'Mac connection refused',
  'cleanup.unconfirmed': 'Device cleanup unconfirmed', 'memory.pressure': 'Low memory',
  'disk.low': 'Low disk space', 'device.lost': 'Device disconnected',
  'pool.below-target': 'Worker pool below target', 'device.foreign': 'Unmanaged device',
  'booking.waiting': 'Booking still waiting', 'certificate.due': 'Certificate due for renewal',
  'settings.refused': 'Settings refused', 'history.failing': 'History unavailable',
  'host.refused': 'Mac refused a resource', 'device.unavailable': 'Device unavailable',
  'mac.drained': 'Bookings waiting on a paused Mac', 'alert.failed': 'Alert delivery failed',
  'simulator.sandbox-failed': 'Simulator unavailable after a failed sandbox check',
};

const sandboxReasons = new Map([
  ['sandbox_library_missing', 'The sandbox library is missing. Reinstall Tether on this Mac.'],
  ['sandbox_no_compiler', 'This Mac cannot compile the sandbox profile. Check for a Tether update.'],
  ['sandbox_too_many_ports', 'Reduce the sandbox port list to 1,024 ports or fewer.'],
  ['sandbox_unusable_folder', 'Check that the simulator has stopped. Check the worker folders and saved device preferences for links, damage or incorrect permissions.'],
  ['sandbox_process_outside', 'A simulator process ran outside the sandbox. Check for a Tether update.'],
  ['sandbox_no_process', 'The worker found no simulator processes to check. Check for a Tether update.'],
  ['sandbox_test_not_run', 'The worker could not run the sandbox test. Check for a Tether update.'],
  ['sandbox_test_reached', 'The sandbox test reached a resource the Mac should have blocked. Check for a Tether update.'],
  ['sandbox_test_failed', 'The simulator could not use its own files during the sandbox test. Check for a Tether update.'],
]);

export function issueReason({ kind, reason }: Pick<Issue, 'kind' | 'reason'>) {
  if (kind !== 'simulator.sandbox-failed' || !reason) return reason;
  return sandboxReasons.get(reason) ?? reason;
}

export function issueTitle({ kind, count }: Issue) {
  const title = Object.hasOwn(descriptions, kind) ? descriptions[kind] : kind;
  if (count == null) return title;
  if (kind === 'certificate.due' && count <= 0) return 'Certificate expired';
  const unit = kind === 'disk.low' ? ' GiB free' : kind === 'certificate.due' ? ' days left'
    : kind === 'pool.below-target' ? ' missing' : '';
  return title + ' · ' + count + unit;
}

export function guideLink(action: Issue['action']) {
  if (action.kind === 'guide' && /^fleet-[a-z0-9-]+\.md#[a-z0-9-]+$/.test(action.anchor)) {
    return 'https://github.com/ldakhoa/tether/blob/main/docs/' + action.anchor;
  }
}

export interface TaggedDevice {
  host: string;
  host_name: string;
  device: string;
  session: string;
  name: string | null;
  kind: string | null;
  platform: string | null;
  state: 'listed' | 'away' | 'unseen';
  mac_tags: string[] | null;
  hub_tags: string[];
  applies: boolean;
}

export function parseTags(input: string) {
  const tags = input.trim() ? input.split(',').map(word => word.trim()) : [];
  if (tags.length > 16) return { error: 'Enter at most 16 tags.' };
  if (tags.some(tag => tag === 'none' || !/^[a-z0-9][a-z0-9._-]{0,31}$/.test(tag))) {
    return { error: 'Use 1–32 lowercase letters, digits, dots, underscores or hyphens. Start with a letter or digit. “none” is reserved.' };
  }
  if (new Set(tags).size !== tags.length) return { error: 'Enter each tag only once.' };
  return { tags };
}

export async function saveTags(device: TaggedDevice, input: string) {
  const { tags, error } = parseTags(input);
  if (!tags) throw new Error(error);
  const path = '/api/v1/admin/devices/' + segment(device.session) + '/tags';
  const now = await hubRequest<TaggedDevice>(path);
  if (now.session !== device.session || now.name !== device.name || now.kind !== device.kind ||
      now.applies !== device.applies || !now.hub_tags || now.hub_tags.join(',') !== device.hub_tags.join(',')) {
    throw new Error('The device or its tags changed. Review the current list before saving.');
  }
  return hubRequest<TaggedDevice>(path, { method: 'PUT', body: { tags } });
}
