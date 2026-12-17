// The device's sound in the page: the speaker's states and words, which device the page asks to
// hear and when it says so, and when each packet plays.

import assert from 'node:assert/strict';
import test from 'node:test';
import {
  LATE_MS,
  ListenSender,
  MOST_LEAD_MS,
  SOUND_STORAGE_KEY,
  SPEAKER_WORDS,
  SoundSchedule,
  TARGET_LEAD_MS,
  listenTarget,
  readSoundPreference,
  soundReport,
  speakerAction,
  speakerControl,
  writeSoundPreference,
} from '../../Web/src/lib/sound.ts';
import type { SoundStatus, SpeakerInput } from '../../Web/src/lib/sound.ts';
import { SessionBook } from '../../Web/src/lib/sessions.ts';
import { SoundPlayer } from '../../Web/src/lib/soundPlayer.ts';

const ID = '00000000-0000-0000-0000-00000000A001';
const device = { id: ID, name: 'Test Pixel', state: 'booted' as const };

function report(status?: SoundStatus, enabled = true) {
  return soundReport({ enabled, devices: status ? [{ deviceId: ID, status }] : [] });
}

const playing: SoundStatus = { kind: 'playing', codec: 'opus', sampleRate: 48_000, channels: 2 };

function input(overrides: Partial<SpeakerInput> = {}): SpeakerInput {
  return {
    device,
    version: 11,
    report: report({ kind: 'available' }),
    wanted: false,
    unlocked: false,
    decoder: true,
    several: false,
    ...overrides,
  };
}

test('the speaker says each state in words, with what a click does', () => {
  const cases: [Partial<SpeakerInput>, string, string, string][] = [
    [{}, 'off', 'Turn Sound On', SPEAKER_WORDS.off('Test Pixel')],
    [{ wanted: true }, 'needsClick', 'Start Sound', SPEAKER_WORDS.needsClick],
    [{ wanted: true, unlocked: true }, 'starting', 'Turn Sound Off', SPEAKER_WORDS.starting('Test Pixel')],
    [{ wanted: true, unlocked: true, report: report(playing) }, 'on', 'Turn Sound Off', SPEAKER_WORDS.on('Test Pixel')],
    [{ version: 10 }, 'oldHost', 'Sound Unavailable', SPEAKER_WORDS.oldHost],
    [{ report: report(undefined, false) }, 'hostOff', 'Sound Unavailable', SPEAKER_WORDS.hostOff],
    [
      { report: report({ kind: 'unavailable', reason: 'Tether does not capture the sound of a real device.' }) },
      'unavailable', 'Sound Unavailable', 'Tether does not capture the sound of a real device.',
    ],
    [{ report: report({ kind: 'heldByOther' }) }, 'heldByOther', 'Sound Unavailable', 'Only the person using Test Pixel hears it.'],
    [
      { report: report({ kind: 'permissionMissing', reason: 'Allow it in System Settings.' }) },
      'permissionMissing', 'Try Sound Again', 'Allow it in System Settings.',
    ],
    [{ decoder: false }, 'noDecoder', 'Sound Unavailable', SPEAKER_WORDS.noDecoder],
  ];
  for (const [overrides, state, label, description] of cases) {
    const control = speakerControl(input(overrides));
    assert.ok(control, state);
    assert.equal(control.state, state);
    assert.equal(control.label, label, state);
    assert.equal(control.description, description, state);
    assert.ok(control.description.endsWith('.'), state);
    assert.equal(control.unavailable !== null, label === 'Sound Unavailable', state);
  }
  assert.equal(speakerAction(speakerControl(input())!), 'turnOn');
  assert.equal(speakerAction(speakerControl(input({ wanted: true }))!), 'start');
  assert.equal(speakerAction(speakerControl(input({ wanted: true, unlocked: true }))!), 'turnOff');
  assert.equal(speakerAction(speakerControl(input({ report: report({ kind: 'permissionMissing', reason: 'x.' }) }))!), 'retry');
  assert.equal(speakerAction(speakerControl(input({ report: report({ kind: 'heldByOther' }) }))!), 'explain');
});

test('the speaker shows only for a running device on a connected host', () => {
  assert.equal(speakerControl(input({ device: null })), null);
  assert.equal(speakerControl(input({ device: { ...device, state: 'shutdown' } })), null);
  assert.equal(speakerControl(input({ version: 0 })), null);
  // Until the host has said anything, the button follows the person's choice.
  assert.equal(speakerControl(input({ report: null }))?.state, 'off');
});

test('with several devices shown the speaker says only the selected one plays', () => {
  const control = speakerControl(input({ wanted: true, unlocked: true, report: report(playing), several: true }));
  assert.equal(control?.description, `${SPEAKER_WORDS.on('Test Pixel')} ${SPEAKER_WORDS.onlySelected}`);
});

test('the page asks to hear a device only once sound is on and the browser lets it play', () => {
  const base = { device, report: report({ kind: 'available' }), wanted: true, unlocked: true };
  assert.equal(listenTarget(base), ID);
  assert.equal(listenTarget({ ...base, wanted: false }), null);
  // Waiting for a click: the host's simulator is not silenced for sound nobody can hear yet.
  assert.equal(listenTarget({ ...base, unlocked: false }), null);
  assert.equal(listenTarget({ ...base, device: { ...device, state: 'shutdown' } }), null);
  assert.equal(listenTarget({ ...base, report: report(undefined, false) }), null);
  assert.equal(listenTarget({ ...base, report: report({ kind: 'heldByOther' }) }), null);
  assert.equal(listenTarget({ ...base, report: report({ kind: 'unavailable', reason: 'x' }) }), null);
  assert.equal(listenTarget({ ...base, report: report({ kind: 'permissionMissing', reason: 'x' }) }), null);
  assert.equal(listenTarget({ ...base, report: null }), null);
  assert.equal(listenTarget({ ...base, report: report() }), null);
  assert.equal(listenTarget({ ...base, report: report(playing) }), ID);
});

test('listen is sent once per change, again after a reconnection, and never to an older host', () => {
  const sent: object[] = [];
  let version = 10;
  const sender = new ListenSender((message) => { sent.push(message); return true; }, () => version);
  sender.established();
  sender.set(ID);
  assert.deepEqual(sent, [], 'a version 10 host hears nothing of sound');

  version = 11;
  sender.established();
  assert.deepEqual(sent, [{ type: 'listen' }]);
  sender.set(ID);
  sender.set(ID);
  assert.equal(sent.length, 2);
  assert.deepEqual(sent.at(-1), { type: 'listen', deviceId: ID });
  sender.set(null);
  assert.deepEqual(sent.at(-1), { type: 'listen' });
  sender.set(null);
  assert.equal(sent.length, 3);
  sender.set(ID);
  sender.established();
  assert.deepEqual(sent.at(-1), { type: 'listen' });
  assert.equal(sender.target, null);
});

test('a lost hold silences the device without reclaiming it from stale sound reports', () => {
  const book = new SessionBook();
  const target = () => listenTarget({ device, report: report(playing), sessions: book.getSnapshot(), wanted: true, unlocked: true });
  book.apply([{ deviceId: ID, holder: { kind: 'you' }, sinceMs: 1 }], 1);
  assert.equal(target(), ID);
  book.apply([], 2);
  assert.equal(target(), null);
  book.apply([{ deviceId: ID, holder: { kind: 'agent' }, sinceMs: 3 }], 3);
  assert.equal(target(), null);
  book.apply([{ deviceId: ID, holder: { kind: 'you' }, sinceMs: 4 }], 4);
  assert.equal(target(), ID);
});

test('a permission retry still requires an unlocked browser and the current hold', () => {
  const book = new SessionBook();
  const retry = { device, report: report({ kind: 'permissionMissing', reason: 'Allow sound.' }), wanted: true, unlocked: true, retryPermission: true };
  assert.equal(listenTarget(retry), ID);
  assert.equal(listenTarget({ ...retry, unlocked: false }), null);
  book.apply([], 0);
  assert.equal(listenTarget({ ...retry, sessions: book.getSnapshot() }), null);
});

test('a capture lost across a restart is requested once, even if the page missed shutdown', () => {
  const sent: object[] = [];
  const sender = new ListenSender((message) => { sent.push(message); return true; }, () => 11);
  const ready = report({ kind: 'available' });
  sender.set(ID);
  sender.reported(report(playing), ready);
  sender.set(ID);
  sender.reported(ready, ready);
  sender.set(ID);
  assert.deepEqual(sent, [{ type: 'listen', deviceId: ID }, { type: 'listen', deviceId: ID }]);
});

test('a decoder finishing after stop cannot play or close its replacement', () => {
  const outputs: AudioDecoderInit[] = [];
  let closed = 0;
  let scheduled = 0;
  const original = { AudioDecoder: globalThis.AudioDecoder, AudioContext: globalThis.AudioContext, EncodedAudioChunk: globalThis.EncodedAudioChunk };
  Object.assign(globalThis, {
    AudioDecoder: class {
      state = 'configured';
      constructor(callbacks: AudioDecoderInit) { outputs.push(callbacks); }
      configure() {}
      decode() {}
      close() { this.state = 'closed'; }
    },
    EncodedAudioChunk: class {},
    AudioContext: class {
      state = 'running';
      addEventListener() {}
      createBuffer() { scheduled++; throw new Error('unexpected output'); }
      async close() {}
    },
  });
  const player = new SoundPlayer(() => {});
  try {
    const packet = { deviceId: ID, sequence: 1, captureTimeUs: 10, frames: 960, data: new Uint8Array(1) };
    player.unlock();
    player.play(packet, 0);
    player.stop();
    player.play(packet, 0);
    outputs[0].output({ timestamp: 10, close: () => { closed++; } } as AudioData);
    outputs[0].error(new DOMException('stale decoder'));
    player.play(packet, 0);
    assert.equal(outputs.length, 2);
    assert.equal(closed, 1);
    assert.equal(scheduled, 0);
  } finally {
    player.close();
    Object.assign(globalThis, original);
  }
});

test('a fresh connection is told to report sound even before anything is wanted', () => {
  const sent: object[] = [];
  const sender = new ListenSender((message) => { sent.push(message); return true; }, () => 11);
  sender.established();
  assert.deepEqual(sent, [{ type: 'listen' }]);
});

test('a listen the connection could not send is sent at the next change', () => {
  const sent: object[] = [];
  let open = false;
  const sender = new ListenSender((message) => { if (open) sent.push(message); return open; }, () => 11);
  sender.set(ID);
  open = true;
  sender.set(ID);
  assert.deepEqual(sent, [{ type: 'listen', deviceId: ID }]);
});

test('the choice is remembered by the browser, off until made', () => {
  const values = new Map<string, string>();
  const store = { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); } };
  assert.equal(readSoundPreference(store), false);
  writeSoundPreference(true, store);
  assert.equal(values.get(SOUND_STORAGE_KEY), 'on');
  assert.equal(readSoundPreference(store), true);
  writeSoundPreference(false, store);
  assert.equal(readSoundPreference(store), false);
  const broken = { getItem: () => { throw new Error('denied'); }, setItem: () => { throw new Error('denied'); } };
  assert.equal(readSoundPreference(broken), false);
  writeSoundPreference(true, broken);
});

const PACKET = 0.02;

test('packets play one after another, the first a short buffer ahead', () => {
  const schedule = new SoundSchedule();
  const first = schedule.place(PACKET, 10, 5, 0);
  assert.equal(first, 10 + TARGET_LEAD_MS / 1000);
  const second = schedule.place(PACKET, 10.02, 5, 20);
  assert.ok(Math.abs(second! - (first! + PACKET)) < 1e-9);
  assert.ok(Math.abs(schedule.leadMs(10.02) - (TARGET_LEAD_MS + 20)) < 1e-6);
  assert.deepEqual(schedule.counts, { played: 2, late: 0, skipped: 0, restarts: 0 });
});

test('a packet that took too long on its way is dropped, the rest keep their place', () => {
  const schedule = new SoundSchedule();
  let now = 0;
  for (let index = 0; index < 5; index += 1, now += PACKET) {
    assert.notEqual(schedule.place(PACKET, now, 4, now * 1000), null);
  }
  // A stall: the packets captured meanwhile come together, late.
  assert.equal(schedule.place(PACKET, now, 4 + LATE_MS + 50, now * 1000), null);
  assert.equal(schedule.place(PACKET, now, 4 + LATE_MS + 30, now * 1000), null);
  assert.notEqual(schedule.place(PACKET, now, 4 + LATE_MS - 10, now * 1000), null);
  assert.equal(schedule.counts.late, 2);
});

test('when too much waits, packets are dropped until the sound has caught up', () => {
  const schedule = new SoundSchedule();
  // A burst: twenty packets arrive at once.
  const placed = Array.from({ length: 20 }, () => schedule.place(PACKET, 0));
  const kept = placed.filter((at) => at !== null).length;
  assert.equal(kept, Math.floor((MOST_LEAD_MS - TARGET_LEAD_MS) / 20) + 1);
  assert.ok(schedule.leadMs(0) <= MOST_LEAD_MS + 20);
  assert.equal(schedule.counts.skipped, 20 - kept);
});

test('a slow audio clock never lets the delay grow past the most it may', () => {
  const schedule = new SoundSchedule();
  let most = 0;
  // Packets come every 20 ms of host time, while the page's audio clock moves only 19 ms.
  for (let index = 0; index < 2_000; index += 1) {
    const now = index * 0.019;
    schedule.place(PACKET, now);
    most = Math.max(most, schedule.leadMs(now));
  }
  assert.ok(most <= MOST_LEAD_MS + 20, `waited ${most} ms`);
  assert.ok(schedule.counts.skipped > 0);
});

test('when nothing is left to play the buffer starts again', () => {
  const schedule = new SoundSchedule();
  schedule.place(PACKET, 0);
  const after = schedule.place(PACKET, 1);
  assert.equal(after, 1 + TARGET_LEAD_MS / 1000);
  assert.equal(schedule.counts.restarts, 1);
  schedule.reset();
  assert.equal(schedule.leadMs(1), 0);
  assert.equal(schedule.place(PACKET, 2), 2 + TARGET_LEAD_MS / 1000);
  assert.equal(schedule.counts.restarts, 1, 'a reset is not counted as running empty');
});

test('a lasting slower route costs a second of sound, not more', () => {
  const schedule = new SoundSchedule();
  schedule.place(PACKET, 0, 2, 0);
  // From now on every packet takes 150 ms longer than the first.
  let dropped = 0;
  let pageMs = 0;
  let now = 0;
  for (let index = 0; index < 1_000; index += 1) {
    pageMs += 20;
    now += PACKET;
    if (schedule.place(PACKET, now, 152, pageMs) === null) dropped += 1;
    else break;
  }
  assert.ok(dropped >= 45 && dropped <= 50, `dropped ${dropped}`);
  assert.notEqual(schedule.place(PACKET, now + PACKET, 153, pageMs + 20), null, 'the new route is the usual one');
});
