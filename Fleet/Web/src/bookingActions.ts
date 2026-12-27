import { HubRefusal, hubRequest, segment } from './hubRequest.ts';
import { validBookingID, type Preparation } from './newBooking.ts';

export interface Hold {
  id: string;
  kind: 'booking' | 'token' | 'flow' | 'person';
  state: 'held' | 'waiting' | 'ending';
  host: string | null;
  host_name: string | null;
  device: string | null;
  device_name: string | null;
  holder: string | null;
  token: string | null;
  person: string | null;
  run: string | null;
  booking: string | null;
  label: string | null;
  agent_label: string | null;
  since: number;
  until: number | null;
}

export interface Release {
  id: string;
  settled: boolean;
  items: (Hold & { result: 'released' | 'cleaning' | 'unreachable' | 'refused'; message?: string })[];
}

export interface Booking {
  handover?: 'open' | 'attached' | null;
  booking: string;
  token: string | null;
  tokenName: string | null;
  memberName: string | null;
  run: string | null;
  mac: string | null;
  macName: string | null;
  device: string | null;
  model: string | null;
  platform: string | null;
  label: string | null;
  agentLabel?: string;
  meta?: Record<string, string>;
  status: string;
  created: number;
  priority: number;
  code?: string | null;
  position?: number | null;
  waitingSeconds?: number;
  heldSeconds?: number;
  leftSeconds?: number | null;
}

export interface Orders {
  held: { total: number; items: Booking[] };
  waiting: { total: number; items: Booking[] };
}

interface Connection {
  token: { id: string; name: string };
  status: string;
  sessionId: string | null;
  device: { name: string | null; host: string | null; platform: string | null; model: string | null } | null;
  expiresAt: number | null;
  agentLabel?: string;
}

export interface MyBooking extends Connection, Preparation {
  browserScreen?: boolean; revision?: string | null; retention?: 'none';
  handover?: 'open' | 'attached' | null;
  kind: 'booking';
  requestId: string;
  label: string | null;
  runId: string | null;
  reason: string | null;
  code: string | null;
  queuePosition: number | null;
  leaseSeconds: number | null;
  maxLeaseSeconds: number;
  attachBy: number | null;
}

export interface MyBookings {
  items: MyBooking[];
  direct: (Connection & { kind: 'direct'; startedAt: number })[];
}

export function sessionViews(admin: boolean, viewer: boolean) {
  const views = [{ value: 'list', label: 'List' }, { value: 'grid', label: 'Live Grid' }];
  if (!viewer) views.push({ value: 'mine', label: 'My bookings' });
  if (admin) views.push({ value: 'holds', label: 'Holds' }, { value: 'bookings', label: 'Bookings' });
  views.push({ value: 'history', label: 'History' });
  return views;
}

export function describeHold(row: Hold) {
  return [row.holder ?? row.token ?? row.person ?? 'Unknown holder',
    row.device_name ?? row.device ?? 'Any device', row.host_name ?? row.host ?? 'Any Mac'].join(' · ');
}

export function releaseGroups(holds: Hold[], chosen: Hold) {
  const active = holds.filter(row => row.state !== 'ending');
  const groups = [{ value: 'one', label: 'This hold', rows: [chosen] }];
  for (const key of ['token', 'run', 'host'] as const) {
    if (!chosen[key]) continue;
    const rows = active.filter(row => row[key] === chosen[key]);
    const name = key === 'host' ? chosen.host_name ?? chosen.host : chosen[key];
    if (rows.length > 1) groups.push({ value: key, label: `${key === 'host' ? 'Mac' : key === 'run' ? 'Run' : 'Token'} ${name} (${rows.length})`, rows });
  }
  if (active.length > 1) groups.push({ value: 'all', label: `All holds and requests (${active.length})`, rows: active });
  return groups;
}

// Pin even a whole Mac or run to the holds the administrator actually reviewed.
// The hub rejects the entire request if one of these IDs has gone away.
export function releaseReviewed(rows: Hold[], reason: string) {
  if (!rows.length || rows.some(row => !row.id || row.state === 'ending')) throw new Error('Refresh the holds before releasing them.');
  return hubRequest<Release>('/api/v1/admin/holds/release', { body: {
    holds: rows.map(row => row.id), ...(rows.length > 1 && { yes: true }),
    ...(reason.trim() && { reason: reason.trim() }),
  } });
}

export function canRenew(row: MyBooking) {
  return row.status === 'attached' && (row.leaseSeconds ?? 0) < row.maxLeaseSeconds;
}

export function runBookings(items: MyBooking[], selected: MyBooking) {
  if (!selected.runId || !selected.token.id) return [];
  return items.filter(item => item.token.id === selected.token.id && item.runId === selected.runId);
}

export function closeBookingRun(row: MyBooking) {
  if (row.kind !== 'booking' || !row.token.id || !row.runId) throw Error('Choose a booking with a run.');
  return hubRequest<{ status: 'closed'; matched: number }>(
    '/api/account/bookings/' + segment(row.requestId) + '/close-run',
    { body: { tokenId: row.token.id, confirmRunId: row.runId } });
}

// Cancellation can remove the row before the hub records the closure.
export function closeRunRecovery(row: MyBooking, error: unknown) {
  if (!(error instanceof HubRefusal) || error.status !== 503) return;
  const command = row.runId && validBookingID(row.runId)
    ? 'tether-fleet bookings close-run ' + row.runId : undefined;
  return { message: error.message, command };
}

export function changeBooking(row: MyBooking, change: 'cancel' | 'renew', total?: number) {
  if (row.kind !== 'booking' || !row.token.id) throw new Error('Choose a booking with a device token.');
  if (change === 'renew' && (!canRenew(row) || !total || !Number.isInteger(total)
      || total <= (row.leaseSeconds ?? 0) || total > row.maxLeaseSeconds)) {
    throw new Error('Choose a longer total within the booking limit.');
  }
  return hubRequest<{ status: string; reason?: string; expiresAt?: number }>(
    `/api/account/bookings/${segment(row.requestId)}/${change}`,
    { body: { tokenId: row.token.id, ...(change === 'renew' && { leaseSeconds: total }) } });
}

// A booking can move between lists during review. Only the same request by
// the same owner can be confirmed, even if its name has been reused.
export function reviewedBooking(row: Booking | MyBooking, lists?: Orders | MyBookings) {
  if (!lists) return;
  if ('requestId' in row) {
    if (!('items' in lists)) return;
    return lists.items.find(item => item.requestId === row.requestId && item.token.id === row.token.id);
  }
  if (!('waiting' in lists)) return;
  const same = (item: Booking) => item.booking === row.booking && item.token === row.token && item.created === row.created;
  return lists.waiting.items.find(same) ?? lists.held.items.find(same);
}

type HandoverRequest = Pick<Booking, 'token' | 'booking' | 'status' | 'handover'> |
  Pick<MyBooking, 'token' | 'requestId' | 'status' | 'handover'>;

export function canHandOver(row: HandoverRequest) {
  const token = 'requestId' in row ? row.token.id : row.token;
  return !!token && row.handover !== 'attached' && ['pending', 'preparing', 'reserved'].includes(row.status);
}

export async function handOver(row: HandoverRequest, action: 'issue' | 'revoke') {
  const issuing = action === 'issue';
  const tokenId = 'requestId' in row ? row.token.id : row.token;
  if (!tokenId || (issuing ? !canHandOver(row) : !row.handover)) {
    throw Error('The booking has changed. Review its status first.');
  }
  const booking = 'requestId' in row ? '/api/account/bookings/' + segment(row.requestId)
    : '/api/operations/bookings/' + segment(row.booking);
  const path = booking + '/handover' + (issuing ? '' : '/revoke');
  const result = await hubRequest<{ status: string; secret?: string }>(path, { body: { tokenId } });
  if (issuing && !result.secret) throw Error('No secret was returned. Check the handover before continuing.');
  return { status: result.status, secret: issuing ? result.secret : undefined };
}
