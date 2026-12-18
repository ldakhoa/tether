// The page under a fleet hub when it cannot show a device: the way back to the fleet's Devices,
// what it says when the person is signed out or a link no longer leads anywhere, how a session
// the person ended themselves reads, and when the inspector starts open.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';
import {
  DEVICES_LINK,
  SESSION_ENDED_LABEL,
  SHORT_WINDOW,
  SIGN_IN_LINK,
  SMALL_WINDOW,
  deviceAgainLink,
  fleetConnectionCover,
  resumeFailedCover,
  sessionEndedCover,
  signInLinkFrom,
  toolsOpenByDefault,
} from '../../Web/src/lib/fleetPage.ts';
import { PageSessions } from '../../Web/src/lib/pageSessions.ts';
import { SignedOut, loadConfig } from '../../Web/src/lib/transport.ts';

test('the inspector starts open on a roomy window and closed on a small one, unless the person chose', () => {
  assert.equal(toolsOpenByDefault(null, false), true);
  assert.equal(toolsOpenByDefault(null, true), false);
  assert.equal(toolsOpenByDefault('true', true), true);
  assert.equal(toolsOpenByDefault('false', false), false);
  assert.equal(toolsOpenByDefault('unexpected', true), false);
});

test('a fleet page always offers a way back to Devices, and a person who ended a session sees no failure', () => {
  assert.equal(DEVICES_LINK.href, '/#macs');
  assert.equal(DEVICES_LINK.label, 'Back to Devices');
  const ended = sessionEndedCover('Test iPhone');
  assert.equal(ended.title, 'Session Ended');
  assert.match(String(ended.text), /You ended your session on Test iPhone/);
  assert.doesNotMatch(`${ended.title} ${ended.text}`, /can.?t connect|failed|error/i);
  assert.equal(SESSION_ENDED_LABEL, 'Session Ended');
  assert.deepEqual(deviceAgainLink('https://fleet.example.com/h/studio-mac/', null), DEVICES_LINK);
  assert.deepEqual(deviceAgainLink('https://fleet.example.com/h/studio-mac/', 'invalid'), DEVICES_LINK);
  const again = deviceAgainLink('https://fleet.example.com/h/studio-mac/', { deviceId: 'DEVICE-A', sessionId: 'S' });
  assert.equal(again.label, 'Open Device');
  assert.match(again.href, /\/h\/studio-mac\/\?device=DEVICE-A/);
  assert.doesNotMatch(again.href, /S$/);
});

test('being signed out offers Sign In and an unknown link offers Devices; no other state is covered', () => {
  const out = fleetConnectionCover({ name: 'signedOut', message: 'Signed out.' });
  assert.equal(out?.title, 'You’re Signed Out');
  assert.deepEqual(out?.link, SIGN_IN_LINK);
  const gone = fleetConnectionCover({ name: 'unavailable', message: 'Gone.' });
  assert.equal(gone?.title, 'No Longer Available');
  assert.deepEqual(gone?.link, DEVICES_LINK);
  for (const name of ['connecting', 'connected', 'needsPairing', 'failed', 'disconnected'] as const) {
    assert.equal(fleetConnectionCover({ name, message: '' }), null, name);
  }
});

test('a 401 from the hub means signed out under a fleet address only', async context => {
  const answer = () => new Response('<html>Not signed in</html>', { status: 401, headers: { 'content-type': 'text/html' } });
  context.mock.method(globalThis, 'fetch', async () => answer());
  await assert.rejects(loadConfig('https://fleet.example.com/h/studio-mac/?device=A'), SignedOut);
  await assert.rejects(loadConfig('https://fleet.example.com/'), error => !(error instanceof SignedOut));
  await assert.rejects(loadConfig('http://localhost:52800/'), error => !(error instanceof SignedOut));
});

function stubPage(context: { after: (hook: () => void) => void }, address: string) {
  const values = { location: new URL(address), WebSocket: class { static OPEN = 1; close() {} } };
  for (const [key, value] of Object.entries(values)) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true });
    context.after(() => {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
}

function connectionFor() {
  const protocol = { protocolVersion: () => 13, Client: { connect: () => { throw new Error('no connection expected'); } } };
  const credentials = { host: () => null, renameHost() {} };
  return new Connection(protocol as never, credentials as never);
}

test('a signed-out page says so once and does not keep asking the hub', async context => {
  stubPage(context, 'https://fleet.example.com/h/studio-mac/?device=A');
  let asked = 0;
  context.mock.method(globalThis, 'fetch', async () => {
    asked += 1;
    return new Response('Not signed in', { status: 401 });
  });
  const connection = connectionFor();
  context.after(() => connection.leave());
  connection.start();
  await new Promise(resolve => setTimeout(resolve, 50));
  assert.equal(connection.state.name, 'signedOut');
  assert.match(connection.state.message, /signed out/i);
  assert.doesNotMatch(connection.state.message, /failed to fetch|HTTP 401/i);
  await new Promise(resolve => setTimeout(resolve, 1_500));
  assert.equal(asked, 1, 'no retry while signed out');
});

test('a person who ended their own session sees it until they hold the device again', async () => {
  const listeners = new Map<string, (event: unknown) => void>();
  let answer: object = { type: 'done' };
  const link = {
    isConnected: true, protocolVersion: 14,
    on(type: string, handler: (event: unknown) => void) {
      listeners.set(type, handler);
      return () => { listeners.delete(type); };
    },
    send() { return true; },
    async request() { return answer; },
  };
  const toasts: string[] = [];
  const page = new PageSessions();
  page.attach(link, message => toasts.push(message));
  listeners.get('established')?.({});

  answer = { type: 'failed', message: 'Nope.' };
  await page.endSession('A');
  assert.equal(page.endedHere.getSnapshot().has('A'), false, 'a refused end is not an ended session');
  assert.deepEqual(toasts, ['Nope.']);

  answer = { type: 'done' };
  await page.endSession('A');
  assert.equal(page.endedHere.getSnapshot().has('A'), true);
  listeners.get('deviceSessions')?.({ sessions: [] });
  assert.equal(page.endedHere.getSnapshot().has('A'), true, 'a report without the device keeps it');
  listeners.get('deviceSessions')?.({ sessions: [{ deviceId: 'A', holder: { kind: 'person', name: 'Test team' }, sinceMs: Date.now() }] });
  assert.equal(page.endedHere.getSnapshot().has('A'), true, 'someone else’s session on the device keeps it');
  listeners.get('deviceSessions')?.({ sessions: [] });
  assert.equal(page.endedHere.getSnapshot().has('A'), true, 'and so does their session ending');
  listeners.get('deviceSessions')?.({ sessions: [{ deviceId: 'A', holder: { kind: 'you' }, sinceMs: Date.now() }] });
  assert.equal(page.endedHere.getSnapshot().has('A'), false, 'a new session of their own on the device clears it');

  await page.endSession('B');
  listeners.get('disconnected')?.({});
  assert.equal(page.endedHere.getSnapshot().size, 0, 'a lost connection clears it');
});

test('only a session that is over reads as ended; a link or version that cannot be used leads to Devices', () => {
  const address = 'https://fleet.example.com/h/studio-mac/';
  const target = { deviceId: 'DEVICE-A', sessionId: 'S' };
  const ended = resumeFailedCover({ name: 'failed', message: 'This session has ended.', sessionEnded: true }, address, target);
  assert.equal(ended.title, 'Session Ended');
  assert.equal(ended.link?.label, 'Open Device');
  for (const unusable of [target, 'invalid'] as const) {
    const cover = resumeFailedCover({ name: 'failed', message: 'Update the Mac and Fleet.' }, address, unusable);
    assert.equal(cover.title, 'Can’t Open Session');
    assert.equal(cover.text, 'Update the Mac and Fleet.');
    assert.deepEqual(cover.link, DEVICES_LINK);
  }
});

test('a short window counts as a phone only on a touch screen', () => {
  assert.match(SHORT_WINDOW, /max-height: 500px\) and \(pointer: coarse\)/);
  assert.ok(SMALL_WINDOW.endsWith(SHORT_WINDOW));
});

test('a signed-out device page offers Sign In once, in the message over the device, not again beside the status', async () => {
  const { readFileSync } = await import('node:fs');
  const sidebar = readFileSync(new URL('../../Web/src/components/Sidebar.tsx', import.meta.url), 'utf8');
  assert.doesNotMatch(sidebar, /fleetConnectionCover|status-link/, 'the sidebar status carries no link of its own');
  const app = readFileSync(new URL('../../Web/src/App.tsx', import.meta.url), 'utf8');
  assert.match(app, /\{ title, text, link \} = fleetCover/, 'the message over the device carries it');
});

test('Sign In from a device page asks the hub to return to that page, and the plain link stays as it was', () => {
  const out = fleetConnectionCover({ name: 'signedOut', message: 'Signed out.' }, '/h/studio-mac/?device=A');
  assert.deepEqual(out?.link, { label: 'Sign In', href: '/account?next=%2Fh%2Fstudio-mac%2F%3Fdevice%3DA' });
  assert.deepEqual(signInLinkFrom('/h/a b/'), { label: 'Sign In', href: '/account?next=%2Fh%2Fa%20b%2F' });
  assert.deepEqual(fleetConnectionCover({ name: 'signedOut', message: '' })?.link, SIGN_IN_LINK);
});
