import { hubRequest } from './hubRequest.ts';

export interface EventQuery {
  host: string;
  event: string;
  since: string;
  lines: string;
  after?: string;
}
export type HubEvent = { sequence: number; at: number; event: string } & Record<string, unknown>;
export interface EventPage {
  entries: HubEvent[];
  cursor: string;
  more: boolean;
  truncated: boolean;
}

export function eventPath(query: EventQuery, format: 'json' | 'csv' | 'stream' = 'json') {
  const params = new URLSearchParams({ lines: query.lines });
  if (query.after) params.set('after', query.after);
  else if (query.since.trim()) params.set('since', query.since.trim());
  if (query.event.trim()) params.set('event', query.event.trim());
  if (query.host.trim()) params.set('host', query.host.trim());
  if (format === 'csv') params.set('format', 'csv');
  return '/api/operations/events' + (format === 'stream' ? '/stream' : '') + '?' + params;
}

export function appendEvent(entries: HubEvent[], entry: HubEvent, limit: number) {
  if (!Number.isSafeInteger(entry?.sequence) || !Number.isFinite(entry.at) || typeof entry.event !== 'string') {
    throw new Error('The hub returned an unreadable event.');
  }
  const last = entries.at(-1);
  if (last && entry.sequence <= last.sequence) return entries;
  return [...entries, entry].slice(-limit);
}

export interface FleetToken {
  id: string;
  label: string;
  kind: string;
  person: string;
  person_name: string;
  host: string | null;
  created: number | null;
  last_used: number | null;
  expires: number | null;
}

export function tokenMatches(tokens: FleetToken[], words: string, person: string, unused: string, now: number) {
  const query = words.trim().toLowerCase();
  return tokens.filter(token => {
    if (person && token.person !== person) return false;
    if (unused === 'unknown' && token.last_used != null) return false;
    if (unused && unused !== 'unknown' &&
        (token.last_used == null || token.last_used > now - Number(unused) * 86400)) return false;
    return [token.label, token.person_name, token.host, token.kind, token.id].join(' ').toLowerCase().includes(query);
  });
}

export async function revokeReviewed(tokens: FleetToken[]) {
  if (!tokens.length || tokens.some(token => !token.id)) throw new Error('Choose a token first.');
  if (tokens.length > 1 && tokens.some(token => token.host || token.kind === 'mac')) {
    throw new Error('Review and revoke Mac tokens individually.');
  }
  const { revoked } = await hubRequest<{ revoked: Pick<FleetToken, 'id'>[] }>('/api/v1/admin/tokens/revoke', {
    body: { tokens: tokens.map(token => token.id), ...(tokens.length > 1 && { yes: true }) },
  });
  return revoked.map(token => token.id);
}
