import { segment } from './hubRequest.ts';
import type { Receipt } from './newBooking.ts';

export function screenPath(id: string, token: string, row: Receipt) {
  if (!row.browserScreen || row.status !== 'reserved' || row.handover || row.retention === 'none'
    || !row.sessionId || !row.revision) return;
  const query = new URLSearchParams({ sessionId: row.sessionId, revision: row.revision });
  return '/api/account/bookings/' + segment(id) + '/' + segment(token) + '/screen?' + query;
}
