export const periods = { '24h': '24 hours', '7d': '7 days', '30d': '30 days', '90d': '90 days', '400d': '400 days' };
export const groups = {
  mac: 'Mac', member: 'Member', token: 'Token', model: 'Model',
  pool: 'Requested pool', platform: 'Platform', outcome: 'Outcome',
};
export type Group = keyof typeof groups;
export const timings = {
  queue_ms: 'Queue time', connect_ms: 'Time to connect', attach_ms: 'Time to attach',
  ready_ms: 'Time to ready', boot_reply_ms: 'Boot reply', first_reply_ms: 'First reply after attach',
  request_reply_ms: 'Request to first reply', first_frame_ms: 'First frame after attach',
};
export const metrics = {
  requests: 'Requests', bookings: 'Bookings', device_ms: 'Device time', refusals: 'Refusals',
  expired: 'Expired', missing_frames: 'No recorded frame', ...timings,
};
export type Metric = keyof typeof metrics;
const reply = 'The first reply can be an error. Check command results to identify the first success.';
const frame = 'Some bookings never request a frame. Only recorded frames contribute to the timing.';
export const metricNotes: Partial<Record<Metric, string>> = {
  device_ms: 'Measured until the booking ends. Later cleanup is excluded.',
  ready_ms: 'Time from client attachment to the ready response. The worker’s earlier warm state is unknown.',
  boot_reply_ms: 'Time from the boot command to its reply, including errors. This cannot distinguish warm and cold starts.',
  first_reply_ms: 'Measured from client attachment. ' + reply,
  request_reply_ms: 'Measured from queue entry, including preparation and the wait for attachment. ' + reply,
  first_frame_ms: frame,
  missing_frames: frame,
};
export type Percentile = 'p50' | 'p90';
interface Timing { samples: number; p50: number | null; p90: number | null }
export interface Totals extends Record<keyof typeof timings, Timing> {
  key: string | null;
  name?: string | null;
  requests: number;
  bookings: number;
  device_ms: number;
  refusals: number;
  expired: number;
  missing_frames: number;
}
export interface Usage {
  by: Group;
  since: number;
  minimumSamples: number;
  total: Totals;
  groups: Totals[];
  refusalReasons: Record<string, number>;
  unattributedRefusals: number;
}

export function usagePath(since: string, by: Group, csv = false) {
  return '/api/operations/usage?' + new URLSearchParams({ since, by, ...(csv && { format: 'csv' }) });
}

export function usageView(total: Totals, metric: Metric, by: Group = 'token') {
  if (total.bookings) return 'chart';
  if (total.requests) {
    return ['requests', 'refusals', 'expired'].includes(metric) ? 'chart' : 'ungranted';
  }
  if (!total.refusals) return 'empty';
  return metric === 'refusals' && by === 'token' ? 'chart' : 'refusals';
}

export function displayTime(ms: number | null) {
  if (ms == null) return 'Too few samples';
  if (ms < 1000) return ms + ' ms';
  if (ms < 60000) return (ms / 1000).toFixed(1) + ' s';
  if (ms < 3600000) return (ms / 60000).toFixed(1) + ' min';
  return (ms / 3600000).toFixed(1) + ' h';
}

export function chartRows(groups: Totals[], metric: Metric, percentile: Percentile) {
  const rows = groups.map(row => {
    const item = row[metric];
    const value = typeof item === 'number' ? item : item?.[percentile] ?? null;
    return { key: row.key, label: row.name || row.key || 'Unspecified', value,
      text: item == null ? 'Unavailable' : metric.endsWith('_ms') ? displayTime(value) : String(value),
      samples: typeof item === 'number' ? null : item?.samples ?? null };
  }).sort((a, b) => (b.value ?? -1) - (a.value ?? -1) || a.label.localeCompare(b.label));
  const highest = Math.max(1, rows[0]?.value ?? 0);
  return rows.map(row => ({ ...row, percent: (row.value ?? 0) * 100 / highest }));
}
