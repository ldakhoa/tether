import { formatBytes } from '../../../Packages/TetherWebShared/formatBytes.ts';

export const levels = ['error', 'warn', 'info', 'debug'];
export const periods = ['10m', '1h', '6h', '1d', '7d'];

export function logCommand(level: string, period: string, lines: string) {
  if (!levels.includes(level) || !periods.includes(period) || !/^(?:[1-9]\d{0,2}|1000)$/.test(lines)) return null;
  return 'tether-fleet admin logs --level ' + level + ' --since ' + period + ' --lines ' + lines;
}

// A local example for the operator's admission program. Never copy a real
// booking, member, token or device into the file.
export function admissionSample(job: string, trial: boolean, waiting: string, token: string, member: string) {
  if (!['', 'nightly', 'release'].includes(job)) return { error: 'Choose a sample job.' };
  if (![waiting, token, member].every(value => /^(0|[1-9]\d{0,3})$/.test(value))) {
    return { error: 'Enter whole counts from 0 to 9999.' };
  }
  if (Number(member) < Number(token)) return { error: 'Member holds must include all holds by this token.' };
  const session = 'A'.repeat(43);
  const filename = ['admission', job || 'none', trial ? 'trial' : 'ci', waiting, token, member].join('-') + '.json';
  const command = 'tether-hub admission test --request ' + filename;
  return { filename, command, text: JSON.stringify({
    version: 1, request: '1790000000-00000000-0000-4000-8000-00000000a001', kind: 'booking',
    token: { id: 'B'.repeat(22), label: trial ? 'Trial' : 'CI' }, member: 'm_0123456789',
    requirements: { sessionId: session, revision: 'C'.repeat(43), leaseSeconds: 300, waitSeconds: 60 },
    candidates: [{ session, mac: 'Test Mac', platform: 'iOS', model: 'iPhone 17', tags: [] }],
    device: session, waiting: Number(waiting), holding: { token: Number(token), member: Number(member) },
    metadata: job ? { job } : {},
  }, null, 2) + '\n' };
}

export interface Delivery {
  email_delivery: boolean;
  approved: string[];
}

export function deliveryStatus(info: Delivery) {
  const count = info.approved.length;
  const mail = info.email_delivery ? 'Mail relay configured' : 'Mail relay not configured';
  const hooks = count ? count + ' approved review destination' + (count === 1 ? '' : 's') : 'No approved review destinations';
  return { mail, hooks };
}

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
  if (!alerts) return 'No summary available. Check the Alerts tab.';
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

export function certificateWarnings(access: Access, now = Date.now() / 1000) {
  const { certificate, served } = access;
  const warnings = new Set([certificate?.problem, served?.problem].filter((text): text is string => !!text));
  const configured = certificate?.expires;
  const active = served?.expires;
  if (active != null && active <= now) warnings.add('The active certificate has expired.');
  if (active != null && configured != null && active !== configured) {
    warnings.add('The active certificate has a different expiry from the configured one.');
  }
  const expired = configured != null && configured <= now;
  if (expired && active !== configured) warnings.add('The configured certificate has expired.');
  if (certificate && (expired || certificate.renew_soon)) {
    if (certificate.renewal === 'by_hand') {
      warnings.add('Renew the certificate manually, then run tether hub access replace on the hub computer.');
    } else if (certificate.renewal === 'paused') {
      warnings.add('Renewals are paused. Check the replacement on the hub computer before resuming.');
    } else if (expired) {
      warnings.add('Check renewal on the hub computer now.');
    } else {
      warnings.add('Renewal due. Check renewal on the hub computer.');
    }
  }
  return [...warnings];
}
