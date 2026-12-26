import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  attachCommand, awaitingTerminal, bookingID, bookingRole, checkedBookings, connectBy, nextRead, receiptMessage, reservation,
  reserve, submission, submitBooking, subscribeBookings, tierFeatures, usableTokens,
} from '../Web/src/newBooking.ts';

const token = { name: 'Work', id: 't', host: null, devices: true, expired: false, expires: null };

function request() {
  const form = new FormData();
  for (const [key, value] of Object.entries({
    device: ' iPhone 17 Pro ', platform: 'ios', create: 'on', leaseSeconds: '600', waitSeconds: '120',
  })) form.set(key, value);
  return form;
}

test('booking opens for the member the page was opened for, known by member_id', () => {
  const account = { member_id: 'm_one', profile: { id: 'account', role: 'developer' } };
  assert.equal(bookingRole(account, 'm_one'), 'developer');
  assert.equal(bookingRole(account, 'account'), undefined);
  assert.equal(bookingRole(account, 'm_two'), undefined);
  assert.equal(bookingRole({ ...account, profile: { id: 'account', role: 'viewer' } }, 'm_one'), undefined);
  assert.equal(bookingRole({}, 'm_one'), undefined);
  assert.equal(bookingRole(undefined, 'm_one'), undefined);
});

test('only a current device token can be selected', () => {
  assert.deepEqual(usableTokens([token, { ...token, devices: false }, { ...token, host: 'desk' },
    { ...token, expired: true }, { ...token, expires: 100 }], 100), [token]);
});

test('a reservation is virtual and downloads only with an explicit choice', () => {
  const form = request();
  form.set('kind', 'device');
  form.set('tokenId', 'another');
  assert.deepEqual(reservation(form, token), { device: 'iPhone 17 Pro', platform: 'ios', create: true,
    allowDownload: false, tokenId: 't', leaseSeconds: 600, maxLeaseSeconds: undefined, waitSeconds: 120, os: undefined, pool: undefined, label: undefined });
  form.set('allowDownload', 'on');
  assert.throws(() => reservation(form, token), /exact OS/);
  form.set('os', '26.3');
  assert.equal(reservation(form, token).allowDownload, true);
  form.delete('create');
  assert.throws(() => reservation(form, token), /creation/);
  form.delete('allowDownload');
  form.set('waitSeconds', '0');
  assert.equal(reservation(form, token).waitSeconds, 0);
  form.set('leaseSeconds', '0');
  assert.throws(() => reservation(form, token), /seconds/);
});

test('a saved device can be selected by version without a model, creation or a download', () => {
  const form = request();
  form.set('saved', 'on');
  form.set('baseline', ' store@3 ');
  form.delete('device');
  assert.throws(() => reservation(form, token), /creation/);
  form.delete('create');
  const saved = reservation(form, token);
  assert.equal(saved.baseline, 'store@3');
  assert.equal(saved.create, false);
  assert.equal(saved.allowDownload, false);
  assert.equal(Object.hasOwn(JSON.parse(JSON.stringify(saved)), 'device'), false);
  form.set('allowDownload', 'on');
  assert.throws(() => reservation(form, token), /download/);
  form.delete('allowDownload');
  for (const good of ['a', 'app-login', 'app@4294967295', 'a'.repeat(48)]) {
    form.set('baseline', good);
    assert.equal(reservation(form, token).baseline, good);
  }
  for (const bad of ['', 'app-', 'app@0', 'app@01', 'app@4294967296', 'a'.repeat(49), 'My image', '../app']) {
    form.set('baseline', bad);
    assert.throws(() => reservation(form, token), /saved/);
  }
  form.delete('saved');
  assert.throws(() => reservation(form, token), /device name/);
});

test('device requirements narrow the match without granting access or changing token', () => {
  const form = request();
  form.set('require', ' tag=nightly, form=phone ');
  form.set('capabilities', 'touch, keyboard');
  form.set('imageTag', 'google_apis');
  form.set('tier', 'lean');
  form.set('features', 'push');
  form.append('features', 'photos');
  form.set('discard', 'on');
  form.set('kind', 'device');
  const ios = reservation(form, token);
  assert.equal(ios.require, 'tag=nightly,form=phone');
  assert.equal(ios.capabilities, 'touch,keyboard');
  assert.equal(ios.imageTag, undefined);
  assert.equal(ios.retention, 'none');
  assert.equal(ios.tokenId, token.id);
  assert.equal(Object.hasOwn(ios, 'kind'), false);
  assert.deepEqual(ios.serviceTier, { name: 'lean', keep: ['push', 'photos'] });
  form.set('mode', 'except');
  assert.deepEqual(reservation(form, token).serviceTier, { name: 'lean', except: ['push', 'photos'] });
  form.set('platform', 'android');
  assert.throws(() => reservation(form, token), /Android/);
  form.delete('mode');
  assert.throws(() => reservation(form, token), /push/);
  form.set('features', 'maps');
  form.append('features', 'photos');
  form.delete('discard');
  const android = reservation(form, token);
  assert.equal(android.imageTag, 'google_apis');
  assert.equal(android.retention, undefined);
  assert.deepEqual(android.serviceTier, { name: 'lean', keep: ['maps', 'photos'] });
  form.append('features', 'maps');
  assert.throws(() => reservation(form, token), /once/);
  form.set('tier', 'stock');
  form.set('features', 'photos');
  assert.throws(() => reservation(form, token), /Lean or Slim/);
  form.delete('features');
  assert.deepEqual(reservation(form, token).serviceTier, { name: 'stock' });
});

test('feature choices match the platform and cannot override a saved tier', () => {
  const form = request();
  form.set('tier', 'slim');
  assert.deepEqual(tierFeatures(true).filter(feature => tierFeatures(false).includes(feature)),
    ['calendar', 'mail', 'maps', 'photos']);
  for (const feature of ['assistant', 'foto', '']) {
    form.set('features', feature);
    assert.throws(() => reservation(form, token), /Unsupported feature/);
  }
  form.delete('create');
  form.set('saved', 'on');
  form.set('baseline', 'login@2');
  form.set('features', 'photos');
  assert.throws(() => reservation(form, token), /saved device/);
  form.delete('features');
  assert.deepEqual(reservation(form, token).serviceTier, { name: 'slim' });
});

test('only a public booking ID goes into the attach command', () => {
  const id = bookingID(1790000000000);
  assert.match(id, /^1790000000-[a-f0-9-]{36}$/);
  assert.equal(attachCommand(id), 'tether-fleet device connect phone --booking ' + id);
  assert.equal(attachCommand(id + ' --extra'), null);
  assert.equal(attachCommand(''), null);
});

test('retrying a lost booking reply posts the same request without a token value', async t => {
  const id = bookingID(), body = reservation(request(), token);
  let count = 0;
  t.mock.method(globalThis, 'fetch', async (path, options) => {
    assert.equal(path, '/api/account/bookings/' + id);
    assert.equal(options.mode, 'same-origin');
    assert.equal(options.redirect, 'error');
    assert.equal(options.method, 'POST');
    assert.equal(options.body, JSON.stringify(body));
    if (!count++) throw new Error('Lost connection');
    return Response.json({ status: 'pending' });
  });
  await assert.rejects(reserve(id, body));
  assert.equal((await reserve(id, body)).status, 'pending');
  assert.equal(count, 2);
  assert.throws(() => reserve('../x', body));
});

test('renewals need a total at least as long as the first hold', () => {
  const form = request();
  form.set('maxLeaseSeconds', '599');
  assert.throws(() => reservation(form, token), /maximum/);
  form.set('maxLeaseSeconds', '1200');
  assert.equal(reservation(form, token).maxLeaseSeconds, 1200);
});

test('a receipt stays current while waiting and explains an expiry after it leaves the list', () => {
  for (const status of ['pending', 'preparing', 'reserved', 'attaching', 'cancelling']) {
    assert.equal(nextRead({ status }), 2000);
    assert.equal(awaitingTerminal(status), !['attaching', 'cancelling'].includes(status));
  }
  assert.equal(awaitingTerminal('attached'), false);
  assert.equal(nextRead({ status: 'attached' }), 10000);
  for (const status of ['ended', 'cancelled', 'expired', 'busy', 'revoked', 'interrupted', 'unavailable', 'unconfirmed']) {
    assert.equal(nextRead({ status }), 0);
  }
  assert.match(receiptMessage({ status: 'expired', code: 'attach_expired' }), /15 seconds/);
  assert.match(receiptMessage({ status: 'expired', code: 'queue_expired' }), /wait for a device/);
  assert.match(receiptMessage({ status: 'unavailable', code: 'install_failed' }), /install failed/);
});

test('the connection deadline disappears once a terminal takes the reservation', () => {
  const attachBy = 12345;
  const reserved = { status: 'reserved', attachBy };
  const deadline = 'Connect by ' + new Date(attachBy * 1000).toLocaleTimeString();
  assert.equal(connectBy(reserved), deadline);
  assert.ok(receiptMessage(reserved).includes(deadline));
  assert.equal(connectBy({ status: 'reserved', attachBy: null }), '');
  for (const status of ['pending', 'preparing', 'attaching', 'attached', 'cancelling', 'ended']) {
    const row = { status, attachBy };
    assert.equal(connectBy(row), '');
    assert.doesNotMatch(receiptMessage(row), /Connect by/);
  }
});

test('a finished booking keeps checking for confirmation only while release is pending', () => {
  const waiting = { status: 'ended', release: { state: 'pending' }, deviceDeleted: null };
  assert.equal(nextRead(waiting), 2000);
  assert.match(receiptMessage(waiting), /Confirming release/);
  const disposable = { ...waiting, retention: 'none' as const };
  assert.match(receiptMessage(disposable), /Confirming deletion/);
  assert.match(receiptMessage({ ...disposable, code: 'attach_expired' }), /15 seconds.*Confirming deletion/);
  assert.equal(nextRead({ ...disposable, release: null }), 0);
  for (const state of ['done', 'unconfirmed']) {
    const deviceDeleted = state === 'done' ? 'yes' as const : 'unconfirmed' as const;
    const ended = { ...disposable, release: { state }, deviceDeleted };
    assert.equal(nextRead(ended), 0);
    assert.match(receiptMessage(ended), state === 'done' ? /Device deleted/ : /Device deletion unconfirmed/);
    assert.doesNotMatch(receiptMessage(ended), /Confirming/);
  }
});

test('a terminal keeps its own place while the page reports installation, creation and cleanup', () => {
  const waiting = receiptMessage({ status: 'pending', untilMyTurn: true,
    download: { platform: 'android', version: '35', tag: 'google_apis', state: 'installing' } });
  assert.match(waiting, /Keep the waiting terminal open/);
  assert.match(waiting, /android 35 google_apis installing/);
  const stopped = receiptMessage({ status: 'ended', untilMyTurn: true,
    creation: { stage: 'failed', ms: 9001, limitMs: 120000, reason: 'low_disk' },
    baseline: { state: 'failed', reason: 'not_quiet' }, deviceDeleted: 'unconfirmed' });
  assert.doesNotMatch(stopped, /Keep the waiting terminal open|Device deleted/);
  assert.match(stopped, /Device failed low disk 10s of 120s/);
  assert.match(stopped, /Baseline failed not quiet/);
  assert.match(stopped, /Device deletion unconfirmed/);
  assert.match(receiptMessage({ status: 'ended', deviceDeleted: 'yes' }), /Device deleted/);
});

test('a different panel can follow an in-flight request once and only for the member who made it', async t => {
  let resolve!: (value: Response) => void;
  const response = new Promise<Response>(done => { resolve = done; });
  const fetch = t.mock.method(globalThis, 'fetch', () => response);
  const ask = { id: bookingID(), token, body: reservation(request(), token) };
  const sent = submitBooking('alex', ask);
  assert.equal(submission('alex')?.state, 'sending');
  checkedBookings('alex');
  await assert.rejects(submitBooking('alex', ask), /last request/);
  const updates: string[] = [];
  const leave = subscribeBookings(() => updates.push(submission('alex')!.state));
  resolve(Response.json({ status: 'pending' }));
  await sent;
  leave();
  assert.equal(fetch.mock.callCount(), 1);
  assert.deepEqual(updates, ['accepted']);
  assert.deepEqual(submission('alex'), { state: 'accepted', id: ask.id, tokenId: token.id });
  assert.equal(submission('sam'), undefined);
  checkedBookings('alex');
});

test('an old ID needs a new review, and a lost reply must be checked before starting over', async t => {
  let count = 0;
  t.mock.method(globalThis, 'fetch', async () => {
    if (++count === 2) throw Error('Response lost');
    return Response.json({ code: 'stale_id' }, { status: 400 });
  });
  const ask = { id: bookingID(), token, body: reservation(request(), token) };
  await assert.rejects(submitBooking('sam', ask), /clock.*new command/);
  assert.equal(submission('sam')?.state, 'refused');
  await assert.rejects(submitBooking('sam', ask));
  assert.equal(submission('sam')?.state, 'unknown');
  await assert.rejects(submitBooking('sam', { ...ask, id: bookingID() }), /last request/);
  await assert.rejects(submitBooking('sam', ask), /clock/);
  assert.equal(submission('sam')?.state, 'stale');
  await assert.rejects(submitBooking('sam', ask), /last request/);
  assert.equal(count, 3);
  checkedBookings('sam');
  assert.equal(submission('sam'), undefined);
});
