// The page under a fleet hub when it cannot show a device: the way back to the fleet's Devices,
// what it says when the person is signed out or a link no longer leads anywhere, how a session
// the person ended themselves reads, and when the inspector starts open.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';
import {
  DEVICES_LINK,
  FLEET_CHOOSE_DEVICE,
  FLEET_NO_DEVICES,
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
import { arrangeDeviceSections } from '../../Web/src/lib/devices.ts';
import { CONNECT_DEVICE } from '../../Web/src/lib/selection.ts';
import type { Device } from '../../Web/src/types.ts';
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
  // A retry, were one scheduled, would land on this clock.
  context.mock.timers.enable({ apis: ['setTimeout'] });
  connection.start();
  for (let turn = 0; turn < 100 && connection.state.name !== 'signedOut'; turn++) {
    await new Promise(resolve => setImmediate(resolve));
  }
  assert.equal(connection.state.name, 'signedOut');
  assert.match(connection.state.message, /signed out/i);
  assert.doesNotMatch(connection.state.message, /failed to fetch|HTTP 401/i);
  context.mock.timers.tick(1_500);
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
  assert.equal(page.endedHere.getSnapshot().has('B'), true, 'a lost connection does not clear it');
  listeners.get('established')?.({});
  assert.equal(page.endedHere.getSnapshot().has('B'), true, 'nor does the connection coming back');
  assert.equal(page.book.getSnapshot().kept, false, 'but who holds the devices is not known until the host says so again');
  listeners.get('deviceSessions')?.({ sessions: [{ deviceId: 'B', holder: { kind: 'you' }, sinceMs: Date.now() }] });
  assert.equal(page.endedHere.getSnapshot().has('B'), false, 'a session of their own again clears it');
});

test('the page remembers that its host keeps sessions through a lost connection, and not into another one', () => {
  const makeLink = () => {
    const listeners = new Map<string, (event: unknown) => void>();
    return {
      listeners,
      link: {
        isConnected: true, protocolVersion: 14,
        on(type: string, handler: (event: unknown) => void) { listeners.set(type, handler); return () => { listeners.delete(type); }; },
        send() { return true; },
        async request() { return { type: 'done' }; },
      },
    };
  };
  const page = new PageSessions();
  const first = makeLink();
  const detach = page.attach(first.link, () => {});
  assert.equal(page.keepsSessions, false, 'a host that has not said who holds its devices keeps none');
  first.listeners.get('established')?.({});
  first.listeners.get('deviceSessions')?.({ sessions: [] });
  assert.equal(page.keepsSessions, true);
  first.listeners.get('disconnected')?.({});
  assert.equal(page.book.getSnapshot().kept, false, 'the book empties with the connection');
  assert.equal(page.keepsSessions, true, 'what the host does stays known while the connection is away');
  first.listeners.get('established')?.({});
  assert.equal(page.keepsSessions, true, 'and when it is back, before the host reports again');
  detach();
  assert.equal(page.keepsSessions, false);
  page.attach(makeLink().link, () => {});
  assert.equal(page.keepsSessions, false, 'another connection starts from nothing');
});

test('a stream that ended is remembered, left out of what the page shows, and carried over a lost connection on a host that keeps sessions', () => {
  const listeners = new Map<string, (event: unknown) => void>();
  const link = {
    isConnected: true, protocolVersion: 14,
    on(type: string, handler: (event: unknown) => void) { listeners.set(type, handler); return () => { listeners.delete(type); }; },
    send() { return true; },
    async request() { return { type: 'done' }; },
  };
  const page = new PageSessions();
  const detach = page.attach(link, () => {});
  // A host that keeps no sessions: the lost connection is the reason, and nothing is carried over.
  page.streamEnded('d0', 'x');
  listeners.get('disconnected')?.({});
  assert.equal(page.takeCarriedEnd('d0'), undefined);

  listeners.get('deviceSessions')?.({ sessions: [] });
  page.streamEnded('d1', 'A fleet administrator ended your session.');
  page.streamEnded('d1', 'A fleet administrator ended your session.');
  assert.deepEqual([...page.endedStreams.getSnapshot()], [['d0', 'x'], ['d1', 'A fleet administrator ended your session.']]);
  page.streamEnded('d0', null);
  page.streamEnded('d9', null);
  assert.deepEqual([...page.endedStreams.getSnapshot().keys()], ['d1'], 'starting the stream again forgets it');
  listeners.get('disconnected')?.({});
  listeners.get('established')?.({});
  assert.equal(page.endedStreams.getSnapshot().get('d1'), 'A fleet administrator ended your session.', 'the drop does not undo it');
  assert.equal(page.takeCarriedEnd('d1'), 'A fleet administrator ended your session.', 'the mirror made again takes it');
  assert.equal(page.takeCarriedEnd('d1'), undefined, 'once');
  assert.equal(page.takeCarriedEnd('d0'), undefined);

  // Another connection starts from nothing.
  page.streamEnded('d2', 'y');
  listeners.get('disconnected')?.({});
  detach();
  assert.equal(page.endedStreams.getSnapshot().size, 0);
  assert.equal(page.takeCarriedEnd('d2'), undefined);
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

const device = (id: string, kind: Device['kind']) => ({ id, name: id, kind, platform: 'ios', state: 'shutdown', canBoot: true }) as Device;

test('a fleet’s sidebar lists no empty Devices section, which the Mac’s own page keeps to say how to connect one', () => {
  const simulators = [device('sim-a', 'simulator'), device('sim-b', 'simulator')];
  assert.deepEqual(arrangeDeviceSections(simulators).map(section => section.id), ['physical', 'simulator']);
  assert.deepEqual(arrangeDeviceSections(simulators, { plugsInDevices: false }).map(section => section.id), ['simulator']);
  // A connected device is listed in both, and nothing changes while the person filters.
  const mixed = [device('phone', 'physical'), ...simulators];
  for (const fleet of [false, true]) {
    assert.deepEqual(arrangeDeviceSections(mixed, { fleet }).map(section => section.id), ['physical', 'simulator']);
    assert.deepEqual(arrangeDeviceSections(simulators, { fleet, query: 'sim-a' }).map(section => section.id), ['simulator']);
  }
  // Choosing Devices on a Mac with none: the Mac lists the empty section, a fleet says nothing matches.
  assert.deepEqual(arrangeDeviceSections(simulators, { group: 'physical' }).map(section => section.id), ['physical']);
  assert.deepEqual(arrangeDeviceSections(simulators, { group: 'physical', plugsInDevices: false }), []);
});

test('under a fleet, no device chosen asks to choose one, never to connect one', () => {
  assert.equal(FLEET_CHOOSE_DEVICE.title, 'Choose a Device');
  assert.equal(FLEET_NO_DEVICES.title, 'No Devices');
  for (const message of [FLEET_CHOOSE_DEVICE, FLEET_NO_DEVICES]) {
    assert.doesNotMatch(`${message.title} ${message.text}`, /connect|plug|trust|\+ button/i);
  }
  // The Mac's own page keeps asking.
  assert.equal(CONNECT_DEVICE.title, 'Connect a Device');
});
