import { formatBytes } from '../../../Packages/TetherWebShared/formatBytes.ts';

export interface Condition {
  hub: { running: boolean; version: string; started_at: number; settings_reload?: { at: number; result: string } };
  hosts: { connected: boolean }[];
  booking_states: { held: number; waiting: number; ending: number };
  alerts?: { destinations: number; undelivered: number | null };
  eventHistory?: { failing: boolean };
  storage: Record<string, number | null>;
}
export interface Access {
  origin: string | null; https: boolean;
  certificate: {
    origin?: string; names?: string[]; issued?: number; expires?: number; renewal?: string;
    renew_soon?: boolean; problem: string | null;
  } | null;
  served: { expires?: number; problem: string | null } | null;
  tunnel: { state: string; since: number; connected: boolean } | null;
}
export function uptime(start: number, now: number) {
  if (!Number.isFinite(start) || start > now) return 'Unknown';
  const minutes = Math.floor((now - start) / 60);
  if (minutes < 1) return 'Less than a minute';
  return [minutes >= 1440 && Math.floor(minutes / 1440) + 'd', minutes >= 60 && Math.floor(minutes / 60) % 24 + 'h',
    minutes % 60 + 'm'].filter(Boolean).join(' ');
}

export function alertSummary(alerts: Condition['alerts']) {
  if (!alerts) return 'No alert destinations';
  const destinations = alerts.destinations + (alerts.destinations === 1 ? ' destination' : ' destinations');
  return destinations + ' · ' + (alerts.undelivered == null ? 'Delivery count unavailable' : alerts.undelivered + ' undelivered');
}

export function storageRows(storage: Condition['storage']) {
  return Object.entries({ used_bytes: 'Fleet total', free_bytes: 'Free disk space', database_bytes: 'Database',
    builds_bytes: 'Builds', recordings_bytes: 'Recordings', run_videos_bytes: 'Run videos' }).map(([key, label]) => {
    const count = storage[key];
    return { label, amount: count == null ? 'Unknown' : formatBytes(count) };
  });
}

export function certificateWarnings(access: Access) {
  const { certificate, served } = access;
  return [...new Set([certificate?.problem, served?.problem,
    certificate?.renew_soon && 'Renewal due. If this warning persists, check renewal on the hub computer.',
    certificate?.expires && served?.expires && certificate.expires !== served.expires &&
      'The active certificate has a different expiry from the configured one.',
  ].filter((item): item is string => !!item))];
}
