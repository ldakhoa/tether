// The device's sound in the page: the speaker's states and words, which device the page asks to
// hear and when it says so, and when each packet plays.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  LATE_MS,
  ListenSender,
  MOST_LEAD_MS,
  PageSound,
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
import type {
  DeviceSoundMessage,
  ListenMessage,
  SoundLink,
  SoundPacketMessage,
  SoundPlayback,
  SoundStatus,
  SpeakerInput,
} from '../../Web/src/lib/sound.ts';
import { PageSessions } from '../../Web/src/lib/pageSessions.ts';
import { SessionBook } from '../../Web/src/lib/sessions.ts';
import type { DeviceSessionMessage, SessionEndedMessage } from '../../Web/src/lib/sessions.ts';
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

// MARK: - Sound session lifecycle & synchronous eligibility

const ID_A = '00000000-0000-0000-0000-00000000A001';
const ID_B = '00000000-0000-0000-0000-00000000A002';
const deviceA = { id: ID_A, name: 'Test Pixel A', state: 'booted' as const };
const deviceB = { id: ID_B, name: 'Test Pixel B', state: 'booted' as const };
const available: SoundStatus = { kind: 'available' };

function makePacket(deviceId: string, sequence = 1): SoundPacketMessage {
  return { deviceId, sequence, captureTimeUs: sequence * 20_000, frames: 960, data: new Uint8Array(4) };
}

class FakePlayer implements SoundPlayback {
  unlocked = false;
  hidden = false;
  stops = 0;
  closes = 0;
  unlockCalls = 0;
  played: SoundPacketMessage[] = [];
  deferUnlock = false;
  #onUnlocked: () => void;

  constructor(onUnlocked: () => void) {
    this.#onUnlocked = onUnlocked;
  }

  unlock(): void {
    this.unlockCalls += 1;
    if (this.deferUnlock) {
      this.#onUnlocked();
      return;
    }
    this.unlocked = true;
    this.#onUnlocked();
  }

  finishUnlock(): void {
    this.unlocked = true;
    this.#onUnlocked();
  }

  setHidden(hidden: boolean): void {
    this.hidden = hidden;
    if (hidden) this.stop();
  }

  play(packet: SoundPacketMessage): void {
    this.played.push(packet);
  }

  stop(): void {
    this.stops += 1;
  }

  close(): void {
    this.stop();
    this.closes += 1;
  }
}

interface SoundHarnessOptions {
  protocolVersion?: number;
  fleetHub?: boolean;
  wanted?: boolean;
  unlocked?: boolean;
  deferUnlock?: boolean;
  /** Models Swift's ordered message handling where a targeted listen on a free device would acquire a hold. */
  hostAcquiresFreeOnListen?: boolean;
}

function createSoundHarness(options: SoundHarnessOptions = {}) {
  const listeners = new Map<string, Set<(event: unknown) => void>>();
  const winListeners = new Map<string, Set<() => void>>();
  const docListeners = new Map<string, Set<() => void>>();
  const wire: Array<Record<string, unknown>> = [];
  const pendingRequests: Array<{ message: Record<string, unknown>; resolve: (result: unknown) => void }> = [];
  const storageValues = new Map<string, string>(options.wanted ? [[SOUND_STORAGE_KEY, 'on']] : []);
  const storage = {
    getItem: (key: string) => storageValues.get(key) ?? null,
    setItem: (key: string, value: string) => { storageValues.set(key, value); },
  };
  const hostHolders = new Map<string, 'you' | 'agent' | 'person'>();
  const sessions = new PageSessions();

  const protocolVersion = options.protocolVersion ?? 15;
  const link: SoundLink & {
    isConnected: boolean;
    protocolVersion: number;
    config?: { fleetHub?: boolean };
    request(build: (requestId: number) => object): Promise<unknown>;
  } = {
    isConnected: false,
    protocolVersion: 0,
    ...(options.fleetHub ? { config: { fleetHub: true } } : {}),
    on(event: string, listener: (detail: unknown) => void) {
      let set = listeners.get(event);
      if (!set) {
        set = new Set();
        listeners.set(event, set);
      }
      set.add(listener);
      return () => { set.delete(listener); };
    },
    send(message: unknown) {
      if (!link.isConnected) return false;
      const record = message as Record<string, unknown>;
      wire.push(record);
      if (options.hostAcquiresFreeOnListen && record.type === 'listen' && typeof record.deviceId === 'string') {
        if (!hostHolders.has(record.deviceId)) hostHolders.set(record.deviceId, 'you');
      }
      return true;
    },
    request(build: (requestId: number) => object) {
      const message = build(pendingRequests.length + 1) as Record<string, unknown>;
      wire.push(message);
      if (message.type === 'endSession' && typeof message.deviceId === 'string') {
        hostHolders.delete(message.deviceId);
      }
      return new Promise((resolve) => {
        pendingRequests.push({ message, resolve });
      });
    },
    hostTimeToPageMs: () => undefined,
  };

  let player!: FakePlayer;
  const fakeDoc = {
    hidden: false,
    addEventListener(type: string, fn: () => void) {
      let set = docListeners.get(type);
      if (!set) { set = new Set(); docListeners.set(type, set); }
      set.add(fn);
    },
    removeEventListener(type: string, fn: () => void) { docListeners.get(type)?.delete(fn); },
  };
  const fakeWin = {
    addEventListener(type: string, fn: () => void) {
      let set = winListeners.get(type);
      if (!set) { set = new Set(); winListeners.set(type, set); }
      set.add(fn);
    },
    removeEventListener(type: string, fn: () => void) { winListeners.get(type)?.delete(fn); },
  };

  const sound = new PageSound({
    sessions,
    storage,
    document: fakeDoc as unknown as Pick<Document, 'hidden' | 'addEventListener' | 'removeEventListener'>,
    window: fakeWin as unknown as Pick<Window, 'addEventListener' | 'removeEventListener'>,
    createPlayer: (onUnlocked) => {
      player = new FakePlayer(onUnlocked);
      player.deferUnlock = Boolean(options.deferUnlock);
      return player;
    },
  });

  // Match App.tsx registration order: pageSessions attaches before pageSound.
  const detachSessions = sessions.attach(link as Parameters<PageSessions['attach']>[0], () => {});
  const detachSound = sound.attach(link);

  const emit = (type: string, detail: unknown = {}) => {
    if (type === 'established') {
      link.isConnected = true;
      link.protocolVersion = protocolVersion;
    } else if (type === 'disconnected') {
      link.isConnected = false;
      link.protocolVersion = 0;
    }
    for (const handler of [...(listeners.get(type) ?? [])]) handler(detail);
  };
  const triggerWindow = (type: 'pointerdown' | 'keydown') => {
    for (const handler of [...(winListeners.get(type) ?? [])]) handler();
  };
  const emitSessions = (...rows: DeviceSessionMessage[]) => {
    hostHolders.clear();
    for (const row of rows) hostHolders.set(row.deviceId, row.holder.kind);
    emit('deviceSessions', { sessions: rows });
  };
  const emitSound = (devices: DeviceSoundMessage['devices'], enabled = true) => {
    emit('deviceSound', { enabled, devices });
  };
  const listens = (): ListenMessage[] => wire.filter((m) => m.type === 'listen') as ListenMessage[];

  if (options.unlocked) player.finishUnlock();

  return {
    sessions,
    sound,
    player,
    link,
    wire,
    listens,
    pendingRequests,
    hostHolders,
    storageValues,
    emit,
    emitSessions,
    emitSound,
    triggerWindow,
    detach: () => { detachSound(); detachSessions(); },
  };
}

test('listenTarget and speakerControl enforce synchronous eligibility and reject waiting holds', () => {
  const book = new SessionBook();
  book.apply([{ deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 100, waitingMsLeft: 60_000 }], 1_000, 15);
  assert.equal(
    listenTarget({ device: deviceB, report: report(playing), sessions: book.getSnapshot(), wanted: true, unlocked: true }),
    null,
    'a waiting personal hold must not passively request sound',
  );
  book.apply([{ deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 100 }], 1_000, 15);
  assert.equal(
    listenTarget({ device: deviceB, report: report(playing), sessions: book.getSnapshot(), wanted: true, unlocked: true, eligible: false }),
    null,
    'explicit synchronous ineligibility blocks listening even with stale book and sound report',
  );
  assert.equal(
    listenTarget({
      device: deviceB,
      report: report({ kind: 'permissionMissing', reason: 'Allow sound.' }),
      sessions: book.getSnapshot(),
      retryPermission: true,
      wanted: true,
      unlocked: true,
      eligible: false,
    }),
    null,
    'permission retry also requires synchronous eligibility',
  );
  const control = speakerControl(input({ device: deviceB, wanted: true, unlocked: true, report: soundReport({ enabled: true, devices: [{ deviceId: ID_B, status: playing }] }), eligible: false }));
  assert.equal(control?.state, 'starting', 'stale playing report must not claim active playback while ineligible');
  assert.equal(control?.pressed, true, 'the browser preference stays on');
});

test('delayed successful End stops playback immediately and never re-acquires B across layout transitions', async () => {
  const h = createSoundHarness({ wanted: true, unlocked: true, hostAcquiresFreeOnListen: true });
  try {
    h.emit('established');
    h.emit('devices', { devices: [deviceA, deviceB] });
    h.emitSessions(
      { deviceId: ID_A, holder: { kind: 'you' }, sinceMs: 10 },
      { deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 20 },
    );
    h.emitSound([
      { deviceId: ID_A, status: available },
      { deviceId: ID_B, status: playing },
    ]);
    h.sound.setDevice(deviceB);
    assert.deepEqual(h.listens().at(-1), { type: 'listen', deviceId: ID_B });

    h.emit('soundPacket', makePacket(ID_B, 1));
    assert.equal(h.player.played.length, 1);

    const stopsBeforeEnd = h.player.stops;
    const wireBeforeEnd = h.wire.length;

    // Press End Session on B while server replies and events are delayed.
    const ending = h.sessions.endSession(ID_B);
    assert.equal(h.player.stops, stopsBeforeEnd + 1, 'End Session stops existing playback immediately');
    assert.equal(h.sound.target.getSnapshot(), null);
    assert.equal(h.hostHolders.has(ID_B), false, 'host freed B in order');

    // Untargeted listen goes on the wire BEFORE endSession(B).
    const afterEndStart = h.wire.slice(wireBeforeEnd);
    assert.deepEqual(afterEndStart, [
      { type: 'listen' },
      { type: 'endSession', requestId: 1, deviceId: ID_B },
    ]);

    // Late packets for B while End is in flight are dropped.
    h.emit('soundPacket', makePacket(ID_B, 2));
    assert.equal(h.player.played.length, 1);

    // Single -> Grid -> Single (remembered B returns while server events are still delayed).
    h.sound.setDevice(null);
    h.sound.setDevice(deviceB);

    // Canvas -> Grid -> Canvas (B still selected) and Canvas deselection -> reselection.
    h.sound.setDevice(null);
    h.sound.setDevice(deviceB);

    // Switching to another controlled device A plays A without touching B.
    h.sound.setDevice(deviceA);
    assert.deepEqual(h.wire.at(-1), { type: 'listen', deviceId: ID_A });
    h.emitSound([
      { deviceId: ID_A, status: playing },
      { deviceId: ID_B, status: playing },
    ]);
    h.emit('soundPacket', makePacket(ID_A, 3));
    assert.equal(h.player.played.length, 2);
    assert.equal(h.player.played.at(-1)?.deviceId, ID_A);

    // Returning to B while End is still pending stops A and never listens to B.
    h.sound.setDevice(deviceB);
    assert.deepEqual(h.wire.at(-1), { type: 'listen' });

    // Host resolves End with `done` BEFORE sending updated `deviceSessions` (book still has stale `you`).
    h.pendingRequests[0].resolve({ type: 'done' });
    await ending;
    h.sound.setDevice(null);
    h.sound.setDevice(deviceB);

    // Verify ZERO targeted listen(B) was sent after endSession(B) and B stayed free on the host.
    const endIndex = h.wire.findIndex((m) => m.type === 'endSession');
    const bListensAfterEnd = h.wire.slice(endIndex + 1).filter((m) => m.type === 'listen' && m.deviceId === ID_B);
    assert.deepEqual(bListensAfterEnd, []);
    assert.equal(h.hostHolders.has(ID_B), false, 'B remains free after delayed End settles');
    assert.equal(h.hostHolders.get(ID_A), 'you', 'controlled device A remains held');

    // Now delayed server events arrive (B free, B sound available): still no passive acquisition.
    h.emitSessions({ deviceId: ID_A, holder: { kind: 'you' }, sinceMs: 10 });
    h.emitSound([
      { deviceId: ID_A, status: available },
      { deviceId: ID_B, status: available },
    ]);
    assert.equal(h.hostHolders.has(ID_B), false);
    assert.equal(h.storageValues.get(SOUND_STORAGE_KEY), 'on', 'browser sound preference is preserved');

    // Explicit Use Again / Open on B restores listening once host grants the new hold.
    h.sessions.open(ID_B);
    h.emitSessions(
      { deviceId: ID_A, holder: { kind: 'you' }, sinceMs: 10 },
      { deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 30 },
    );
    assert.deepEqual(h.wire.at(-1), { type: 'listen', deviceId: ID_B });
  } finally {
    h.detach();
  }
});

test('delayed refused End stays silent in flight and recovers listening only when the hold survives', async () => {
  const h = createSoundHarness({ wanted: true, unlocked: true });
  try {
    h.emit('established');
    h.emit('devices', { devices: [deviceA, deviceB] });
    h.emitSessions(
      { deviceId: ID_A, holder: { kind: 'you' }, sinceMs: 10 },
      { deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 20 },
    );
    h.emitSound([
      { deviceId: ID_A, status: available },
      { deviceId: ID_B, status: playing },
    ]);
    h.sound.setDevice(deviceB);
    assert.deepEqual(h.listens().at(-1), { type: 'listen', deviceId: ID_B });

    // Refused End while B remains selected: silent across Grid -> Single in flight, recovers on refusal.
    const firstEnd = h.sessions.endSession(ID_B);
    assert.deepEqual(h.listens().at(-1), { type: 'listen' });
    h.sound.setDevice(null);
    h.sound.setDevice(deviceB);
    assert.deepEqual(h.listens().at(-1), { type: 'listen' }, 'no listen(B) while End is in flight');
    h.emitSound([{ deviceId: ID_A, status: available }, { deviceId: ID_B, status: available }]);
    assert.deepEqual(h.listens().at(-1), { type: 'listen' });

    h.pendingRequests[0].resolve({ type: 'failed', code: 'busy', message: 'Could not end session.' });
    await firstEnd;
    assert.deepEqual(h.listens().at(-1), { type: 'listen', deviceId: ID_B }, 'refused End recovers own listening');

    // Refused End while in Grid, returning to Single after refusal also recovers cleanly.
    const secondEnd = h.sessions.endSession(ID_B);
    h.sound.setDevice(null);
    h.pendingRequests[1].resolve({ type: 'failed', code: 'busy', message: 'Could not end session.' });
    await secondEnd;
    assert.deepEqual(h.listens().at(-1), { type: 'listen' }, 'stays silent while still in Grid');
    h.sound.setDevice(deviceB);
    assert.deepEqual(h.listens().at(-1), { type: 'listen', deviceId: ID_B }, 'recovers on return to Single');

    // Refused End after host already released B must NOT reclaim free B.
    const thirdEnd = h.sessions.endSession(ID_B);
    const listensBeforeRefusal = h.listens().length;
    h.emitSessions({ deviceId: ID_A, holder: { kind: 'you' }, sinceMs: 10 });
    h.pendingRequests[2].resolve({ type: 'failed', code: 'busy', message: 'No active session.' });
    await thirdEnd;
    assert.equal(h.listens().length, listensBeforeRefusal, 'released B is not reclaimed after failed End');
  } finally {
    h.detach();
  }
});

test('synchronous eligibility blocks listen on delayed audio unlock, page gestures, and speaker clicks during End', async () => {
  const h = createSoundHarness({ wanted: true, unlocked: false, deferUnlock: true, hostAcquiresFreeOnListen: true });
  try {
    h.emit('established');
    h.emit('devices', { devices: [deviceA, deviceB] });
    h.emitSessions(
      { deviceId: ID_A, holder: { kind: 'you' }, sinceMs: 10 },
      { deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 20 },
    );
    h.emitSound([
      { deviceId: ID_A, status: available },
      { deviceId: ID_B, status: available },
    ]);
    h.sound.setDevice(deviceB);

    // User pointerdown initiates async AudioContext.resume() just before click starts End Session.
    h.triggerWindow('pointerdown');
    assert.equal(h.player.unlockCalls, 1);
    assert.equal(h.sound.unlocked.getSnapshot(), false);

    const ending = h.sessions.endSession(ID_B);
    // Async unlock finishes while End Session is in flight.
    h.player.finishUnlock();
    assert.equal(h.sound.unlocked.getSnapshot(), true);
    assert.equal(
      h.listens().some((m) => m.deviceId === ID_B),
      false,
      'delayed unlock during End must not send targeted listen(B)',
    );
    assert.equal(h.hostHolders.has(ID_B), false, 'free B must not be acquired on delayed unlock');

    // Clicking the speaker (Turn Sound Off -> Turn Sound On) during End preserves preference without acquiring B.
    const offControl = speakerControl(input({ device: deviceB, wanted: false, unlocked: true, eligible: false }))!;
    h.sound.click(offControl, () => {});
    assert.equal(h.storageValues.get(SOUND_STORAGE_KEY), 'on');
    assert.equal(h.listens().some((m) => m.deviceId === ID_B), false);

    // Switching to already-held A starts A immediately because browser audio is now unlocked.
    h.sound.setDevice(deviceA);
    assert.deepEqual(h.listens().at(-1), { type: 'listen', deviceId: ID_A });

    h.pendingRequests[0].resolve({ type: 'done' });
    await ending;
    assert.equal(h.hostHolders.has(ID_B), false);
  } finally {
    h.detach();
  }
});

test('losing control via sessionEnded before deviceSessions, endedStreams, or takingOver stops playback without passive acquisition', async () => {
  const h = createSoundHarness({ wanted: true, unlocked: true, hostAcquiresFreeOnListen: true });
  try {
    h.emit('established');
    h.emit('devices', { devices: [deviceB] });
    h.emitSessions({ deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 100 });
    h.emitSound([{ deviceId: ID_B, status: playing }]);
    h.sound.setDevice(deviceB);
    h.emit('soundPacket', makePacket(ID_B, 1));
    assert.equal(h.player.played.length, 1);

    // 1. sessionEnded arrives BEFORE deviceSessions removes the stale `you` entry.
    const stopsBefore = h.player.stops;
    const endedEvent: SessionEndedMessage = {
      deviceId: ID_B,
      deviceName: deviceB.name,
      reason: { kind: 'expired' },
      atMs: 200,
    };
    h.emit('sessionEnded', endedEvent);
    assert.equal(h.player.stops, stopsBefore + 1, 'sessionEnded stops playback immediately');
    assert.deepEqual(h.listens().at(-1), { type: 'listen' });
    h.emit('soundPacket', makePacket(ID_B, 2));
    assert.equal(h.player.played.length, 1, 'late packet after sessionEnded is dropped');

    // Retarget before deviceSessions arrives must not send listen(B).
    const countAfterEnded = h.listens().length;
    h.sound.setDevice(null);
    h.sound.setDevice(deviceB);
    assert.equal(h.listens().length, countAfterEnded);

    // 2. Host reports agent takeover offer; Take Control keeps sound silent until confirmed.
    h.emitSessions({ deviceId: ID_B, holder: { kind: 'agent' }, sinceMs: 201, takeoverId: 'offer-1' });
    h.emitSound([{ deviceId: ID_B, status: available }]);
    h.sessions.askTakeOver(deviceB, h.sessions.book.session(ID_B));
    const question = h.sessions.question.getSnapshot();
    assert.ok(question);
    const taking = h.sessions.takeOver(question);
    // Host reports new `you` hold before takeOverExact reply completes.
    h.emitSessions({ deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 202 });
    assert.equal(h.listens().length, countAfterEnded, 'in-flight takeover does not listen before confirmation');
    h.pendingRequests[0].resolve({ type: 'done' });
    await taking;
    assert.deepEqual(h.listens().at(-1), { type: 'listen', deviceId: ID_B }, 'confirmed Take Control starts listening');

    // 3. endedStreams blocks passive listening until explicit open clears it.
    h.sessions.streamEnded(ID_B, 'Stream ended.');
    assert.deepEqual(h.listens().at(-1), { type: 'listen' });
    h.sound.setDevice(null);
    h.sound.setDevice(deviceB);
    assert.deepEqual(h.listens().at(-1), { type: 'listen' });
    h.sessions.open(ID_B);
    assert.deepEqual(h.listens().at(-1), { type: 'listen', deviceId: ID_B });
  } finally {
    h.detach();
  }
});

test('reconnect and direct mode obey synchronous eligibility in every message order', () => {
  // 1. Direct mode: works whether `devices` arrives before or after `deviceSound`, including reconnect.
  const direct = createSoundHarness({ wanted: true, unlocked: true, fleetHub: false });
  try {
    direct.emit('established');
    direct.sound.setDevice(deviceA);
    // deviceSound arrives BEFORE devices: waits until devices confirms deviceA is listed.
    direct.emitSound([{ deviceId: ID_A, status: available }]);
    assert.deepEqual(direct.listens(), [{ type: 'listen' }]);
    direct.emit('devices', { devices: [deviceA] });
    assert.deepEqual(direct.listens().at(-1), { type: 'listen', deviceId: ID_A });

    // Disconnect stops playback and clears state; reconnect with devices-then-deviceSound resumes.
    const stopsBeforeDrop = direct.player.stops;
    direct.link.isConnected = false;
    direct.emit('disconnected');
    assert.ok(direct.player.stops > stopsBeforeDrop);
    assert.equal(direct.sound.target.getSnapshot(), null);

    direct.link.isConnected = true;
    direct.emit('established');
    direct.emit('devices', { devices: [deviceA] });
    direct.emitSound([{ deviceId: ID_A, status: available }]);
    assert.deepEqual(direct.listens().at(-1), { type: 'listen', deviceId: ID_A });
  } finally {
    direct.detach();
  }

  // 2. Fleet / managed mode: never falls back to direct mode before deviceSessions or on waiting/free reconnect.
  const managed = createSoundHarness({ wanted: true, unlocked: true, fleetHub: true, hostAcquiresFreeOnListen: true });
  try {
    managed.emit('established');
    managed.sound.setDevice(deviceB);
    managed.emit('devices', { devices: [deviceB] });
    managed.emitSound([{ deviceId: ID_B, status: available }]);
    assert.deepEqual(managed.listens(), [{ type: 'listen' }], 'fleet hub waits for deviceSessions before listening');
    assert.equal(managed.hostHolders.has(ID_B), false);

    // Waiting hold on reconnect stays silent until active hold is confirmed.
    managed.emitSessions({ deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 50, waitingMsLeft: 45_000 });
    assert.deepEqual(managed.listens(), [{ type: 'listen' }]);

    // Active hold confirms -> listens cleanly.
    managed.emitSessions({ deviceId: ID_B, holder: { kind: 'you' }, sinceMs: 50 });
    assert.deepEqual(managed.listens().at(-1), { type: 'listen', deviceId: ID_B });

    // Reconnect where B became free while disconnected -> stays silent and leaves B free.
    managed.link.isConnected = false;
    managed.emit('disconnected');
    managed.link.isConnected = true;
    managed.emit('established');
    const listensAtReconnect = managed.listens().length;
    managed.emit('devices', { devices: [deviceB] });
    managed.emitSound([{ deviceId: ID_B, status: available }]);
    managed.emitSessions();
    assert.equal(managed.listens().length, listensAtReconnect, 'free B on reconnect is never passively acquired');
    assert.equal(managed.hostHolders.has(ID_B), false);
  } finally {
    managed.detach();
  }
});

test('Speaker.tsx wires PageSound to pageSessions and passes synchronous eligibility to speakerControl', () => {
  const speakerSource = readFileSync(new URL('../../Web/src/components/Speaker.tsx', import.meta.url), 'utf8');
  assert.match(speakerSource, /new PageSound\(\{[\s\S]*sessions:\s*pageSessions/);
  assert.match(speakerSource, /useSyncExternalStore\(pageSound\.target\.subscribe,\s*pageSound\.target\.getSnapshot\)/);
  assert.match(speakerSource, /useSyncExternalStore\(pageSound\.eligible\.subscribe,\s*pageSound\.eligible\.getSnapshot\)/);
  assert.match(speakerSource, /pageSound\.isEligible\(id\)/);
  assert.match(speakerSource, /speakerControl\(\{[\s\S]*eligible[\s\S]*\}\)/);
});
