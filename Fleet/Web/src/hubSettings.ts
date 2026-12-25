import { hubRequest } from './hubRequest.ts';
import { settingName, settingValue } from './settingDisplay.ts';

type Edges = Pick<DOMRect, 'left' | 'right'>;

/** Move just the tab strip, leaving the rest of the Settings page in place. */
export function hubTabScroll(strip: Edges, tab: Edges) {
  const space = Math.max(0, Math.min(16, (strip.right - strip.left - (tab.right - tab.left)) / 2));
  if (tab.left < strip.left + space) return tab.left - strip.left - space;
  if (tab.right > strip.right - space) return tab.right - strip.right + space;
  return 0;
}

/** A touch browser can send a tap just outside the thumb to the thumb itself.
 * Center it on that tap, keeping an actual drag anchored where it started. */
export function hubThumbTap(x: number, thumb: Edges, trackWidth: number) {
  const width = thumb.right - thumb.left;
  if (width <= 0 || (x >= thumb.left && x <= thumb.right)) return 0;
  return (x - thumb.left - width / 2) * trackWidth / width;
}

export interface Setting {
  key: string;
  value: string;
  source: 'default' | 'file' | 'variable' | 'option';
  applies: 'live' | 'restart';
  restart_needed: boolean;
  editable: boolean | 'local_only' | 'restart' | 'pinned';
  about?: string;
  choices?: string[];
  kind?: string;
  default?: string;
  least?: number;
  most?: number;
  refused?: string;
}

export interface HubSettings {
  version: string;
  settings: Setting[];
  file_refused: boolean;
  fault?: string;
  at_the_hub: { ability: string; command: string; why: string }[];
}

export const settingsRoute = '/api/v1/admin/settings';

export function webAdministration(data: HubSettings) {
  return data.settings.some(row => row.key === 'web-administration' && row.value === 'on');
}

export function canChange(data: HubSettings, row: Setting) {
  return webAdministration(data) && !data.file_refused && row.editable === true;
}

const limits = new Set(['TETHER_MAX_BUILD_BYTES', 'TETHER_MAX_COMMENT_BYTES', 'TETHER_MAX_RECORDING_BYTES', 'TETHER_BUILD_TTL_DAYS']);

export function startupLimit(row: Setting) {
  if (row.applies !== 'restart' || row.editable !== 'local_only') return;
  if (!limits.has(row.key)) return;
  const label = settingName(row);
  const days = row.key === 'TETHER_BUILD_TTL_DAYS';
  const hint = days ? 'Only newly scheduled deletions use this delay. Unscheduled builds are kept.'
    : row.key === 'TETHER_MAX_RECORDING_BYTES' ? 'The browser saves a little below the upload limit, or sooner if recording-limit is lower.'
    : 'Larger uploads may require more disk space.';
  return { label, days, hint };
}

// Preview a startup variable locally. Only a reviewed numeric setting can produce an assignment.
export function previewLimit(row: Setting, text: string) {
  const limit = startupLimit(row);
  if (!limit || !text.trim()) return;
  const match = /^([1-9]\d{0,19})(?: *(MiB|GiB))?$/i.exec(text.trim());
  if (limit.days && (!match || match[2] || BigInt(match[1]) > 36500n)) {
    return { error: 'Enter a whole number from 1 to 36500 days.' };
  }
  if (!match) return { error: 'Enter a positive whole number of bytes or a size like 600 MiB or 2 GiB.' };
  const unit = match[2]?.toLowerCase();
  const amount = BigInt(match[1]) * (unit === 'gib' ? 1073741824n : unit === 'mib' ? 1048576n : 1n);
  if (amount > 18446744073709551615n) return { error: 'This size exceeds the hub’s maximum byte count.' };
  return { assignment: row.key + '=' + amount };
}

export function settingMatches(row: Setting, words: string) {
  const text = [settingName(row), settingValue(row), row.key, row.value, row.source, row.about, row.applies].join(' ').toLowerCase();
  return words.trim().toLowerCase().split(/\s+/).every(part => text.includes(part));
}

export type Draft = Record<string, string | null>;
type Patch = { version: string; set: Draft };
interface Plan extends Patch {
  retention?: { name: string; impact: string }[];
  changes: { key: string; from: string | null; to: string | null }[];
}

interface AbsentMac {
  name: string;
  connected: boolean;
  agent_draining: boolean;
  last_seen: number | null;
  kept_because: string | null;
}

// A host may have a pending booking even when its current retention setting is off.
// Only the hub can decide whether to retire it when the time comes.
async function retentionPreview(days: number) {
  const { hosts } = await hubRequest<{ hosts: AbsentMac[] }>('/api/v1/admin/hosts');
  if (!Array.isArray(hosts)) throw Error('The hub did not list the Macs. Check again before saving.');
  const now = Date.now() / 1000;
  return hosts.filter(host => !host.connected).map(host => {
    const due = host.last_seen == null ? null : host.last_seen + days * 86400;
    const impact = host.agent_draining || host.kept_because === 'paused' ? 'Kept while paused'
      : host.kept_because === 'in_use' ? 'Kept for a booking'
      : host.kept_because === 'unconfirmed_hold' ? 'Kept until a hold is accounted for'
      : due == null ? 'No last connection. Check the join date on the hub.'
      : due <= now ? 'Could leave within a minute'
      : 'Could leave after ' + new Date(due * 1000).toLocaleString();
    return { name: host.name, impact };
  });
}

export async function checkSettings(data: HubSettings, draft: Draft): Promise<Plan> {
  const set = Object.fromEntries(Object.entries(draft).map(([key, value]) => {
    const row = data.settings.find(row => row.key === key);
    if (!row || !canChange(data, row)) throw Error(key + ' can no longer be changed here.');
    return [key, value === null ? null : value.trim()];
  }));
  if (!Object.keys(set).length) throw Error('Choose a setting to change.');
  const version = data.version;
  const reply = await hubRequest<Pick<Plan, 'version' | 'changes'> & { dry_run: boolean }>(settingsRoute, {
    method: 'PATCH', body: { version, set, dry_run: true },
  });
  if (reply.dry_run !== true || reply.version !== version || !Array.isArray(reply.changes) ||
    reply.changes.some(change => !Object.hasOwn(set, change.key) || change.to !== set[change.key])) {
    throw Error('The preview changed. Check the settings again.');
  }
  const change = reply.changes.find(item => item.key === 'host-retention');
  const plan: Plan = { version, set, changes: reply.changes };
  if (change && change.to && change.to !== 'off') {
    const days = /^(\d+)d$/.exec(change.to);
    if (!days) throw Error('Check the number of days for host-retention.');
    plan.retention = await retentionPreview(Number(days[1]));
  }
  return plan;
}

export function applySettings(plan: Plan) {
  if (!plan.changes.length) throw Error('There are no changes to apply.');
  return hubRequest<HubSettings>(settingsRoute, {
    method: 'PATCH', body: { version: plan.version, set: plan.set, yes: true },
  });
}
