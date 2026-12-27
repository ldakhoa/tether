import assert from 'node:assert/strict';
import test from 'node:test';
import { screenPath } from '../Web/src/emulatorScreen.ts';
import { openBooking, takeBooking } from '../../Packages/TetherWebShared/bookingPage.ts';

test('open only a reserved screen with both identifiers and no handover', () => {
  const row = { status: 'reserved', sessionId: 'one', revision: 'r2', browserScreen: true };
  const url = screenPath('booking', 'mine', row);
  assert.equal(url, '/api/account/bookings/booking/mine/screen?sessionId=one&revision=r2');
  for (const extra of [{ status: 'attached' }, { browserScreen: false }, { sessionId: null },
    { revision: null }, { handover: 'open' }, { retention: 'none' as const }]) {
    assert.equal(screenPath('booking', 'mine', { ...row, ...extra }), undefined);
  }
});

test('only the same tab can consume a booking from the dashboard, exactly once', () => {
  const store = new Map<string, string>();
  const storage = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => store.set(k, v),
    removeItem: (k: string) => store.delete(k),
  } as unknown as Storage;
  const path = screenPath('booking-id', 'own_id', {
    status: 'reserved', browserScreen: true, sessionId: 'device', revision: 'r2',
  })!;
  assert.equal(openBooking(storage, path, 'nonce'), '/booked/#nonce');
  assert.equal(takeBooking(storage, '#foreign'), null);
  assert.equal(takeBooking(storage, '#nonce'), path);
  assert.equal(takeBooking(storage, '#nonce'), null);
  for (const other of ['//example.org/screen', '/h/mac/ws', path.replace('/own_id/', '/../'), path + '&extra=1']) {
    openBooking(storage, other, 'again');
    assert.equal(takeBooking(storage, '#again'), null);
  }
});
