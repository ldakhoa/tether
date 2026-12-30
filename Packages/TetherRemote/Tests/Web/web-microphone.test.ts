import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';
import { PageSessions } from '../../Web/src/lib/pageSessions.ts';
import { BrowserMicrophone } from '../../Web/src/lib/microphone.ts';

const processor = readFileSync(new URL('../../Web/src/lib/microphone.worklet.js', import.meta.url), 'utf8');

for (const sampleRate of [16000, 44100, 48000, 96000]) {
  test(`microphone converts ${sampleRate} Hz to bounded little-endian mono packets`, () => {
    const packets = [];
    let worklet;
    vm.runInNewContext(processor, {
      sampleRate, currentTime: 0,
      AudioWorkletProcessor: class { port = { postMessage: ({ data }) => packets.push(new DataView(data)) }; },
      registerProcessor: (name, Processor) => { assert.equal(name, 'tether-microphone'); worklet = new Processor(); },
    });
    const input = new Float32Array(sampleRate / 50);
    const send = (value) => {
      input.fill(value);
      for (let offset = 0; offset < input.length; offset += 128) {
        assert.equal(worklet.process([[input.subarray(offset, offset + 128)]]), true);
      }
    };
    send(1.5);
    send(-1.5);
    send(0.5);
    send(-0.5);
    assert.equal(packets.length, 3);
    worklet.port.onmessage();
    send(0);
    assert.equal(packets.length, 4);
    assert.deepEqual(packets.map((packet) => packet.byteLength), [1920, 1920, 1920, 1920]);
    assert.deepEqual(packets.map((packet) => packet.getInt16(1918, true)), [32767, -32768, 16384, 0]);
  });
}

function setup(context) {
  const microphone = new BrowserMicrophone();
  const messages = [];
  const nodes = [];
  const warnings = [];
  const tracks = [];
  const contexts = [];
  const events = new Map();
  const emit = (name, detail = {}) => events.get(name)?.(detail);
  const connection = {
    protocolVersion: 12, isConnected: true,
    send: (message) => { messages.push(message); return true; },
    sendMicrophonePacket: (microphoneId, data) => { messages.push({ microphoneId, data }); return true; },
    on(name, handle) { events.set(name, handle); return () => events.delete(name); },
  };
  const media = () => {
    const track = { readyState: 'live', stop() { this.readyState = 'ended'; } };
    tracks.push(track);
    return { getTracks: () => [track], getAudioTracks: () => [track] };
  };
  const page = Object.assign(new EventTarget(), { hidden: false });
  const devices = { getUserMedia: async () => media() };
  const globals = {
    document: page, window: new EventTarget(), navigator: { mediaDevices: devices }, isSecureContext: true,
    AudioContext: class {
      constructor() { contexts.push(this); }
      state = 'running';
      currentTime = 10;
      audioWorklet = { addModule: async () => {} };
      async resume() {}
      async close() { this.state = 'closed'; }
      createMediaStreamSource() { return { connect: (node) => { node.connected = true; }, disconnect() {} }; }
    },
    AudioWorkletNode: class {
      constructor() { nodes.push(this); }
      connected = false;
      port = { close() {}, postMessage() {} };
      disconnect() { this.connected = false; }
    },
  };
  context.after(() => detach());
  for (const [key, value] of Object.entries(globals)) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
    context.after(() => {
      if (previous) Object.defineProperty(globalThis, key, previous);
      else delete globalThis[key];
    });
  }
  const detach = microphone.attach(connection, (text) => warnings.push(text));
  const offer = () => emit('microphoneAvailable', { streamId: 7, available: true });
  const ack = (microphoneId = 1) => emit('microphoneState', { microphoneId, active: true, reason: '' });
  return { microphone, messages, nodes, warnings, tracks, contexts, emit, connection, media, page, devices, offer, ack, detach };
}

test('needs a secure page and an explicit click for an offered v12 stream', async (context) => {
  const fixture = setup(context);
  const { microphone, connection, tracks, offer, warnings } = fixture;
  await microphone.toggle(7);
  connection.protocolVersion = 11;
  offer();
  await microphone.toggle(7);
  connection.protocolVersion = 12;
  offer();
  await microphone.toggle(8);
  globalThis.isSecureContext = false;
  await microphone.toggle(7);
  assert.equal(tracks.length, 0);
  assert.match(warnings[0], /HTTPS/);
});

test('does not forward audio until exact acknowledgement and drops queued or stale frames', async (context) => {
  const { microphone, offer, nodes, messages, ack, tracks } = setup(context);
  offer();
  await microphone.toggle(7);
  const packet = { data: { time: 10, data: new ArrayBuffer(1920) } };
  const callback = nodes[0].port.onmessage;
  callback(packet);
  ack(2);
  assert.equal(nodes[0].connected, false);
  ack();
  assert.equal(nodes[0].connected, true);
  callback({ data: { ...packet.data, time: 9 } });
  assert.equal(messages.length, 1);
  callback(packet);
  assert.deepEqual(messages[1], { microphoneId: 1, data: new Uint8Array(1920) });
  await microphone.toggle(7);
  assert.equal(tracks[0].readyState, 'ended');
  assert.equal(messages[2].active, false);
  await microphone.toggle(7);
  ack();
  assert.equal(microphone.status.getSnapshot(), 'waiting');
  ack(2);
  callback(packet);
  assert.equal(messages.length, 4);
});

test('a permission prompt resolving after cancellation releases every track', async (context) => {
  const { devices, offer, media, tracks, microphone, messages, contexts } = setup(context);
  const pending = Promise.withResolvers();
  devices.getUserMedia = () => pending.promise;
  offer();
  const start = microphone.toggle(7);
  await microphone.toggle(7);
  pending.resolve(media());
  await start;
  assert.equal(tracks[0].readyState, 'ended');
  assert.equal(contexts[0].state, 'closed');
  assert.equal(messages.length, 0);
});

for (const state of ['prompt', 'live']) {
  test(`same-millisecond replacement retires microphone sharing during ${state}`, async context => {
    const { microphone, connection, devices, tracks, media, messages, nodes, ack, offer } = setup(context);
    const sessions = new PageSessions();
    const events = new Map();
    context.after(sessions.attach({
      ...connection,
      on(name, handle) { events.set(name, handle); return () => events.delete(name); },
    }, assert.fail));
    events.get('established')();
    events.get('devices')({ devices: [{ id: 'phone', name: 'Phone' }] });
    const grant = { deviceId: 'phone', holder: { kind: 'you' }, sinceMs: 10 };
    const report = (...sessions) => events.get('deviceSessions')({ sessions });
    report(grant);
    const original = sessions.controlKey('phone');
    assert.ok(original);
    context.after(sessions.followControl('phone', original, () => microphone.stop()));
    const permission = Promise.withResolvers();
    if (state === 'prompt') devices.getUserMedia = () => permission.promise;
    offer();
    const start = microphone.toggle(7);
    if (state === 'live') { await start; ack(); }
    report({ ...grant });
    assert.equal(microphone.status.getSnapshot(), state === 'live' ? 'live' : 'waiting');
    const queued = nodes[0]?.port.onmessage;
    report();
    report(grant);
    assert.notEqual(sessions.controlKey('phone'), original);
    assert.equal(microphone.status.getSnapshot(), 'off');
    if (state === 'prompt') permission.resolve(media());
    await start;
    queued?.({ data: { time: 10, data: new ArrayBuffer(1920) } });
    assert.equal(tracks[0].readyState, 'ended');
    assert.deepEqual(messages.map(message => message.active), state === 'live' ? [true, false] : []);
  });
}

test('permission refusal does not open the device microphone', async (context) => {
  const { devices, offer, microphone, warnings, contexts, messages } = setup(context);
  devices.getUserMedia = async () => { throw new DOMException('private detail', 'NotAllowedError'); };
  offer();
  await microphone.toggle(7);
  assert.equal(microphone.status.getSnapshot(), 'off');
  assert.match(warnings[0], /denied/);
  assert.equal(contexts[0].state, 'closed');
  assert.equal(messages.length, 0);
});

for (const action of ['hidden', 'pagehide', 'revoked', 'streamStopped', 'streamEnded', 'disconnected', 'muted', 'ended', 'failed', 'detach']) {
  test(`capture stops and never resumes automatically: ${action}`, async (context) => {
    const { page, offer, microphone, contexts, emit, ack, tracks, detach } = setup(context);
    offer();
    await microphone.toggle(7);
    ack();
    assert.equal(microphone.status.getSnapshot(), 'live');
    if (action === 'hidden') {
      page.hidden = true;
      page.dispatchEvent(new Event('visibilitychange'));
    } else if (action === 'pagehide') window.dispatchEvent(new Event('pagehide'));
    else if (action === 'revoked') emit('microphoneAvailable', { streamId: 7, available: false });
    else if (action === 'ended') tracks[0].onended();
    else if (action === 'muted') tracks[0].onmute();
    else if (action === 'failed') emit('microphoneState', { microphoneId: 1, active: false, reason: 'Unavailable' });
    else if (action === 'detach') detach();
    else emit(action, { streamId: 7 });
    assert.equal(tracks[0].readyState, 'ended');
    assert.equal(contexts[0].state, 'closed');
    emit('established');
    offer();
    ack();
    assert.equal(microphone.status.getSnapshot(), 'off');
    assert.equal(tracks.length, 1);
  });
}
