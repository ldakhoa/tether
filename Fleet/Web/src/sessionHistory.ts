import { segment } from './hubRequest.ts';

export interface HistoryItem {
  id: string;
  state: 'live' | 'ended';
  kind: 'agent' | 'person';
  host_id: string;
  host: string | null;
  device_id: string | null;
  device: string | null;
  model: string | null;
  platform: string | null;
  started: number;
  ended?: number;
  reason?: string;
  label?: string;
  agentLabel?: string;
  owner?: string | null;
  run_id: string | null;
  ends_in_seconds?: number;
}

export function historyPath(state: 'live' | 'ended', cursor: string) {
  return '/api/account/sessions?' + new URLSearchParams({ state, limit: '50', ...(cursor && { cursor }) });
}

export function deviceWatchPath(host: string, device: string) {
  return '/api/watch/device/' + segment(host) + '/' + segment(device);
}

export function watchState(text: string) {
  const info = JSON.parse(text);
  if (info.state === 'waiting' || info.state === 'ended') return { state: info.state as 'waiting' | 'ended', id: '' };
  if (info.state !== 'live' || typeof info.grid !== 'string' ||
    !/^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/.test(info.grid)) throw Error('Unknown watch message.');
  return { state: 'live' as const, id: info.grid as string };
}

export function sessionEnd(reason: string) {
  const reasons = new Map([
    ['ended', 'Ended normally'], ['lease-expired', 'Lease expired'], ['cancelled', 'Cancelled'],
    ['revoked', 'Access revoked'], ['unavailable', 'Device unavailable'], ['unconfirmed', 'Cleanup unconfirmed'],
    ['device-absent', 'Device no longer on the Mac'], ['mac-lost', 'Lost contact with the Mac'],
    ['ended-by-administrator', 'Ended by an administrator'],
  ]);
  return reasons.get(reason) ?? reason;
}
