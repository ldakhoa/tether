export const periods = { '24h': '24 hours', '7d': '7 days', '30d': '30 days', '90d': '90 days', '400d': '400 days' };
export const groups = { mac: 'Mac', member: 'Member', token: 'Token', model: 'Model' };
export type Group = keyof typeof groups;
export const metrics = {
  bookings: 'Bookings', device_ms: 'Device time', refusals: 'Refusals',
  queue_ms: 'Queue time', connect_ms: 'Time to ready',
};
export type Metric = keyof typeof metrics;
export type Percentile = 'p50' | 'p90';
interface Timing { samples: number; p50: number | null; p90: number | null }
export interface Totals {
  key: string | null;
  name?: string | null;
  bookings: number;
  device_ms: number;
  refusals: number;
  queue_ms: Timing;
  connect_ms: Timing;
}
export interface Usage {
  by: Group;
  since: number;
  minimumSamples: number;
  total: Totals;
  groups: Totals[];
  refusalReasons: Record<string, number>;
}

export function usagePath(since: string, by: Group, csv = false) {
  return '/api/operations/usage?' + new URLSearchParams({ since, by, ...(csv && { format: 'csv' }) });
}

export function usageView(total: Totals, metric: Metric) {
  if (total.bookings) return 'chart';
  if (!total.refusals) return 'empty';
  return metric === 'refusals' ? 'chart' : 'refusals';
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
    const value = typeof item === 'number' ? item : item[percentile];
    return { key: row.key, label: row.name || row.key || 'Unspecified', value,
      text: metric.endsWith('_ms') ? displayTime(value) : String(value),
      samples: typeof item === 'number' ? null : item.samples };
  }).sort((a, b) => (b.value ?? -1) - (a.value ?? -1) || a.label.localeCompare(b.label));
  const highest = Math.max(1, rows[0]?.value ?? 0);
  return rows.map(row => ({ ...row, percent: (row.value ?? 0) * 100 / highest }));
}
