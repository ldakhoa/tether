// Checks the browser client's WebAssembly build and its TypeScript modules under Node, without a
// browser or a host. Build first, then run from the repository root:
//
//   Scripts/build-remote-core.sh
//   node Packages/TetherRemote/Tests/Web/web-client.test.ts
//
// It loads the generated module from Web/src/pkg and checks key and code
// handling, the first bytes a pairing client writes, the messages the page sends, geometry, the
// decoder configuration and the key table. Needs Node 22.18 or later; prints one line per check
// and exits non-zero on a failure.

import assert from 'node:assert/strict';
import { webcrypto } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import * as hid from '../../Web/src/lib/hid.ts';
import * as devices from '../../Web/src/lib/devices.ts';
import * as frame from '../../Web/src/lib/frame.ts';
import * as foldable3d from '../../Web/src/lib/foldable3d.ts';
import * as credentialsModule from '../../Web/src/lib/credentials.ts';
import * as transport from '../../Web/src/lib/transport.ts';
// Loaded only to catch mistakes that stop a module from loading at all in the page.
import * as mirrorModule from '../../Web/src/lib/mirror.ts';
import * as inputModule from '../../Web/src/lib/input.ts';

const here = dirname(fileURLToPath(import.meta.url));
const web = join(here, '../../Web/src');

globalThis.crypto ??= webcrypto as unknown as Crypto;

let glue: any;
try {
  glue = await import('../../Web/src/pkg/tether_remote_wasm.js');
  glue.initSync({ module: readFileSync(join(web, 'pkg/tether_remote_wasm_bg.wasm')) });
} catch (error) {
  console.error('The WebAssembly build could not be loaded. Run Scripts/build-remote-core.sh first.');
  console.error(error instanceof Error ? `${error.name}: ${error.message}` : String(error));
  process.exit(1);
}
const protocol = glue;

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

/** A new identity, as the page makes it the first time. */
function identity() {
  const { clientId, privateKey, publicKey } = protocol.generateIdentity();
  return { clientId, privateKey, publicKey };
}

check('makes identities with fresh 32-byte keys', () => {
  const first = identity();
  const second = identity();
  assert.equal(typeof first.clientId, 'string');
  assert.ok(first.clientId.length > 0);
  assert.ok(first.privateKey instanceof Uint8Array);
  assert.equal(first.privateKey.length, 32);
  assert.equal(first.publicKey.length, 32);
  assert.notEqual(first.clientId, second.clientId);
  assert.notDeepEqual(first.publicKey, second.publicKey);
  assert.match(protocol.fingerprint(first.publicKey), /^[0-9A-Z]{4}(-[0-9A-Z]{4})+$/);
});

check('reads typed pairing codes', () => {
  assert.equal(protocol.normalizeCode(' 123 456 '), '123456');
  assert.equal(protocol.normalizeCode('123-456'), '123456');
  assert.equal(protocol.protocolVersion(), 18);
});

/**
 * Checks that `bytes` are exactly one client-hello frame (kind 1, a big-endian length, then
 * the body) whose body starts with the magic and the version range.
 */
function assertClientHello(bytes) {
  assert.ok(bytes instanceof Uint8Array);
  assert.equal(bytes[0], 1, 'a client hello frame');
  const length = new DataView(bytes.buffer, bytes.byteOffset).getUint32(1);
  assert.equal(bytes.length, 5 + length, 'one whole frame');
  const body = bytes.subarray(5);
  assert.deepEqual([...body.subarray(0, 4)], [...Buffer.from('TTHR')]);
  // Big-endian minimum and maximum versions: older hosts still pair without newer features.
  assert.deepEqual([...body.subarray(4, 8)], [0, 1, 0, 18]);
}

check('a pairing client opens with the Tether hello', () => {
  const me = identity();
  const client = protocol.Client.pair(me.clientId, 'Test Browser', me.privateKey, me.publicKey, '123456');
  assertClientHello(client.takeOutgoing());
  assert.equal(client.takeOutgoing().length, 0, 'nothing more until the host answers');
  assert.equal(client.isEstablished, false);
  assert.equal(client.isClosed, false);
  assert.equal(client.roundTripMs(), undefined);
  assert.equal(client.statistics(1, 0), undefined);
  // Frames thrown away for a stream it does not know change nothing and ask for nothing.
  client.framesDiscarded(1, 3, 4096);
  assert.equal(client.takeOutgoing().length, 0);
  client.free();
});

check('a reconnecting client opens with the Tether hello too', () => {
  const me = identity();
  const host = identity();
  const client = protocol.Client.connect(me.clientId, 'Test Browser', me.privateKey, me.publicKey,
    'host-id', 'Test Mac', host.publicKey);
  assertClientHello(client.takeOutgoing());
  client.free();
});

check('refuses bytes that are not Tether', () => {
  const me = identity();
  const client = protocol.Client.pair(me.clientId, 'Test Browser', me.privateKey, me.publicKey, '123456');
  client.takeOutgoing();
  let events;
  try {
    events = client.receive(new Uint8Array(Buffer.from('HTTP/1.1 400 Bad Request\r\n\r\n')), 1);
  } catch (error) {
    assert.ok(error instanceof Error);
    client.free();
    return;
  }
  // Or it reports the refusal as an event; either way the session does not come up.
  assert.equal(client.isEstablished, false);
  assert.ok(Array.isArray(events));
  client.free();
});

check('accepts every message the page sends, and refuses malformed ones', () => {
  const me = identity();
  const client = protocol.Client.pair(me.clientId, 'Test Browser', me.privateKey, me.publicKey, '123456');
  client.takeOutgoing();
  const deviceId = '00000000-0000-0000-0000-00000000A001';
  // Each shape the modules in Web/src/js build. Before the session is up, a well-formed message
  // fails only because there is no session; a malformed one fails while being read.
  const messages = [
    { type: 'subscribeDevices' },
    { type: 'boot', requestId: 1, deviceId },
    { type: 'shutdown', requestId: 9, deviceId },
    { type: 'startStream', requestId: 2, deviceId, maxFps: 60, maxLongSide: 0, codecs: ['h264'] },
    { type: 'stopStream', streamId: 1 },
    { type: 'requestKeyframe', streamId: 1 },
    { type: 'touches', deviceId, touches: [{ finger: 0, phase: 'began', x: 0.5, y: 0.25 }] },
    { type: 'button', deviceId, button: 'home' },
    { type: 'button', deviceId, button: 'lock' },
    { type: 'text', deviceId, text: 'Hello' },
    { type: 'key', deviceId, usage: 0x04, modifiers: 1 },
    { type: 'setOrientation', requestId: 3, deviceId, orientation: 'landscapeLeft' },
    { type: 'screenshot', requestId: 4, deviceId },
    { type: 'listTools', requestId: 5 },
    { type: 'mediaUploadChunk', requestId: 10, deviceId, fileExtension: 'png', offset: 0,
      totalBytes: 3, data: new Uint8Array([0, 128, 255]) },
    { type: 'appUploadChunk', requestId: 11, deviceId, fileName: 'Sample.apk', offset: 0,
      totalBytes: 3, data: new Uint8Array([80, 75, 3]) },
    { type: 'cancelAppUpload', deviceId },
    { type: 'takeOverExact', requestId: 12, deviceId, takeoverId: 'D49108EF-FEA6-4373-B131-ACC54B45E469' },
    { type: 'resumeSession', requestId: 0, deviceId, sessionId: 'D49108EF-FEA6-4373-B131-ACC54B45E469' },
    { type: 'callTool', requestId: 6, deviceId, tool: 'describe_ui', argumentsJson: '{"format":"json"}' },
    { type: 'setPosture', requestId: 7, deviceId, target: { type: 'posture', posture: 'halfOpen' } },
    { type: 'setPosture', requestId: 8, deviceId, target: { type: 'hingeAngle', degrees: 137.5 } },
    { type: 'foldableTouches', streamId: 1, displayRevision: 2,
      touches: [{ finger: 0, phase: 'began', x: 0.5, y: 0.25 }] },
    { type: 'configureFoldableModel', streamId: 1, enabled: true, viewWidth: 900, viewHeight: 700,
      pixelsPerPoint: 2, appearance: 'dark' },
    { type: 'foldableModelAck', streamId: 1, sequence: 12 },
    { type: 'videoAck', streamId: 1, sequence: 12 },
    { type: 'listen' },
    { type: 'listen', deviceId },
    { type: 'microphone', streamId: 1, microphoneId: 4, active: true },
    { type: 'microphonePacket', microphoneId: 4, data: new Uint8Array(1920) },
    { type: 'microphone', streamId: 1, microphoneId: 4, active: false },
    { type: 'goodbye', reason: 'clientLeaving' },
  ];
  const readError = (message) => {
    try {
      client.send(message);
      return null;
    } catch (error) {
      return String(error.message);
    }
  };
  const wellFormed = readError({ type: 'subscribeDevices' });
  assert.ok(wellFormed, 'sending before the session is up fails');
  for (const message of messages) {
    assert.equal(readError(message), wellFormed, `${message.type} is read as a message`);
  }
  for (const malformed of [
    { type: 'tap' },
    { type: 'takeOverExact', requestId: 12, deviceId },
    { type: 'mediaUploadChunk', requestId: 10, deviceId, fileExtension: 'png', offset: 0,
      totalBytes: 3, data: { bytes: [1, 2, 3] } },
    { type: 'appUploadChunk', requestId: 11, deviceId, offset: 0, totalBytes: 3, data: new Uint8Array([80]) },
    { type: 'cancelAppUpload' },
    { type: 'button', deviceId, button: 'power' },
    { type: 'key', deviceId },
    { type: 'touches', deviceId, touches: [{ finger: 0, phase: 'down', x: 0, y: 0 }] },
    { type: 'setPosture', requestId: 9, deviceId, target: { type: 'posture', posture: 'closedShut' } },
    { type: 'foldableTouches', streamId: 1, touches: [] },
    { type: 'configureFoldableModel', streamId: 1, enabled: true, appearance: 'sepia' },
    { type: 'foldableModelAck', streamId: 1 },
    { type: 'callTool', requestId: 7, deviceId, tool: 'list_apps' },
    { type: 'callTool', requestId: 8, deviceId, tool: 'list_apps', argumentsJson: { format: 'json' } },
  ]) {
    assert.notEqual(readError(malformed), wellFormed, `${JSON.stringify(malformed)} is refused`);
  }
  client.free();
});

check('places the picture as the Swift client does', () => {
  // A 100x200 device in a 300x300 view: the picture is 150x300 at x 75.
  assert.deepEqual(protocol.pictureFrame(100, 200, 'portrait', 300, 300),
    { x: 75, y: 0, width: 150, height: 300 });
  // Turned to landscape, the same device fills the width.
  assert.deepEqual(protocol.pictureFrame(100, 200, 'landscapeLeft', 300, 300),
    { x: 0, y: 75, width: 300, height: 150 });
  assert.deepEqual(protocol.uprightSize(100, 200, 'landscapeRight'), { width: 200, height: 100 });
  assert.deepEqual(protocol.viewToNative(150, 150, 300, 300, 100, 200, 'portrait', false),
    { x: 0.5, y: 0.5 });
  assert.equal(protocol.viewToNative(10, 150, 300, 300, 100, 200, 'portrait', false), undefined);
  assert.deepEqual(protocol.viewToNative(10, 150, 300, 300, 100, 200, 'portrait', true),
    { x: 0, y: 0.5 });
  assert.throws(() => protocol.pictureFrame(100, 200, 'sideways', 300, 300));
});

check('turns orientations a quarter at a time', () => {
  const order = ['portrait', 'landscapeLeft', 'portraitUpsideDown', 'landscapeRight'];
  for (const orientation of order) {
    assert.equal(protocol.rotatedRight(protocol.rotatedLeft(orientation)), orientation);
    let turned = orientation;
    for (let index = 0; index < 4; index += 1) turned = protocol.rotatedLeft(turned);
    assert.equal(turned, orientation);
  }
  assert.equal(protocol.quarterTurns('portrait'), 0);
  assert.equal(new Set(order.map((orientation) => protocol.quarterTurns(orientation))).size, 4);
});

check('configures the video decoder from the parameter sets', () => {
  // A Constrained High SPS (profile 100, constraints 0x0C, level 3.1) and a PPS.
  const sps = new Uint8Array([0x67, 0x64, 0x0C, 0x1F, 0xAC, 0xB4, 0x02, 0x80, 0x2D, 0xD0]);
  const pps = new Uint8Array([0x68, 0xEE, 0x3C, 0xB0]);
  const config = protocol.decoderConfig([sps, pps]);
  assert.equal(config.codec, 'avc1.640C1F');
  assert.ok(config.description instanceof Uint8Array);
  assert.deepEqual([...config.description.subarray(0, 8)], [1, 0x64, 0x0C, 0x1F, 0xFF, 0xE1, 0, 10]);
  // With Annex B start codes, as some encoders write them.
  const prefixed = new Uint8Array([0, 0, 0, 1, ...sps]);
  assert.equal(protocol.decoderConfig([prefixed, pps]).codec, 'avc1.640C1F');
  assert.equal(protocol.decoderConfig([pps]), undefined);
  // This SPS has no VUI, so no colour description.
  assert.equal(config.colorSpace, undefined);
});

check('the decoder configuration carries the colour description in the SPS', () => {
  // Writes an SPS's bits, with emulation-prevention bytes, after its four header bytes.
  const sps = (header: number[], write: (bits: number[], ue: (value: number) => void) => void) => {
    const bits: number[] = [];
    const put = (value: number, count: number) => { for (let i = count - 1; i >= 0; i--) bits.push((value >> i) & 1); };
    const ue = (value: number) => { const code = value + 1; const length = code.toString(2).length; put(0, length - 1); put(code, length); };
    write(bits, ue);
    bits.push(1);
    while (bits.length % 8) bits.push(0);
    const out = [...header];
    let zeros = 0;
    for (let i = 0; i < bits.length; i += 8) {
      const byte = bits.slice(i, i + 8).reduce((value, bit) => (value << 1) | bit, 0);
      if (zeros >= 2 && byte <= 3) { out.push(3); zeros = 0; }
      zeros = byte === 0 ? zeros + 1 : 0;
      out.push(byte);
    }
    return new Uint8Array(out);
  };
  // A Constrained High 1280x720 SPS with a VUI whose colour description is `primaries`, with
  // the BT.709 transfer function and matrix, as the host's encoder writes them.
  const high = (primaries: number) => sps([0x67, 0x64, 0x0C, 0x1F], (bits, ue) => {
    const put = (value: number, count: number) => { for (let i = count - 1; i >= 0; i--) bits.push((value >> i) & 1); };
    ue(0); ue(1); ue(0); ue(0); put(0, 2); ue(0); ue(2); ue(1); put(0, 1); ue(79); ue(44); put(1, 1); put(1, 1); put(0, 1);
    put(1, 1); put(0, 2); put(1, 1); put(5, 3); put(0, 1); put(1, 1); put(primaries, 8); put(1, 8); put(1, 8); put(0, 1);
  });
  const pps = new Uint8Array([0x68, 0xEE, 0x3C, 0xB0]);
  assert.deepEqual(protocol.decoderConfig([high(12), pps]).colorSpace, {
    primaries: 'smpte432', transfer: 'bt709', matrix: 'bt709', fullRange: false,
  });
  assert.deepEqual(protocol.decoderConfig([high(1), pps]).colorSpace, {
    primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false,
  });
  // Primaries WebCodecs has no name for are left to the browser.
  assert.deepEqual(protocol.decoderConfig([high(22), pps]).colorSpace, {
    transfer: 'bt709', matrix: 'bt709', fullRange: false,
  });
});

check('maps physical keys to HID usages', () => {
  assert.equal(hid.usageForCode('KeyA'), 0x04);
  assert.equal(hid.usageForCode('KeyZ'), 0x1D);
  assert.equal(hid.usageForCode('Digit1'), 0x1E);
  assert.equal(hid.usageForCode('Digit0'), 0x27);
  assert.equal(hid.usageForCode('Enter'), 0x28);
  assert.equal(hid.usageForCode('F1'), 0x3A);
  assert.equal(hid.usageForCode('F12'), 0x45);
  assert.equal(hid.usageForCode('F13'), 0x68);
  assert.equal(hid.usageForCode('Numpad1'), 0x59);
  assert.equal(hid.usageForCode('Numpad0'), 0x62);
  assert.equal(hid.usageForCode('ArrowUp'), 0x52);
  assert.equal(hid.usageForCode('MetaRight'), 0xE7);
  assert.equal(hid.usageForCode('Unidentified'), undefined);
  assert.ok(hid.isModifierUsage(0xE1));
  assert.ok(!hid.isModifierUsage(0x28));
  assert.equal(hid.modifierBits({ shiftKey: true, ctrlKey: false, altKey: true, metaKey: true }), 13);
});

check('the picture and input modules load', () => {
  assert.equal(typeof mirrorModule.Mirror, 'function');
  assert.equal(typeof inputModule.InputController, 'function');
});

check('asks for the picture at the size it is shown, in device pixels', () => {
  const { wantedLongSide, MAX_LONG_SIDE, MIN_LONG_SIDE } = mirrorModule;
  // An iPhone's screen 760 CSS pixels tall on a Retina display: 1520 pixels, not its own 2622.
  assert.equal(wantedLongSide(760, 2), 1520);
  assert.equal(wantedLongSide(760.2, 1), 761);
  assert.equal(wantedLongSide(760, 0), 760, 'an unknown pixel ratio counts as 1');
  assert.equal(wantedLongSide(2000, 2), MAX_LONG_SIDE);
  // The largest iPhone (2868 pixels long) and the Duo's inner screen (2853) shown at full size on a
  // Retina display get their native size, not a scaled-down one.
  assert.equal(wantedLongSide(1434, 2), 2868);
  assert.equal(wantedLongSide(1427, 2), 2854);
  assert.equal(wantedLongSide(40, 1), MIN_LONG_SIDE);
});

check('starts the stream again only when the shown size changes a lot', () => {
  const { resizedLongSide } = mirrorModule;
  // Within the band: kept.
  assert.equal(resizedLongSide({ wanted: 1600, requested: 1520, encoded: 1520 }), null);
  assert.equal(resizedLongSide({ wanted: 1300, requested: 1520, encoded: 1520 }), null);
  // The window grew: a sharper picture.
  assert.equal(resizedLongSide({ wanted: 2000, requested: 1520, encoded: 1520 }), 2000);
  // The stream already has all the device has (2000 asked, its own 1334 given): nothing sharper.
  assert.equal(resizedLongSide({ wanted: 2560, requested: 2000, encoded: 1334 }), null);
  // The host rounds to even sizes; a picture a pixel short still got what it asked for.
  assert.equal(resizedLongSide({ wanted: 2000, requested: 1521, encoded: 1520 }), 2000);
  // The first stream, asked for at the stage's size, is fitted to the screen once laid out.
  assert.equal(resizedLongSide({ wanted: 1202, requested: 1552, encoded: 1552 }), 1202);
  // The window shrank (or moved to a 1× display): fewer pixels to encode.
  assert.equal(resizedLongSide({ wanted: 760, requested: 1520, encoded: 1520 }), 760);
  assert.equal(resizedLongSide({ wanted: 760, requested: 2000, encoded: 1334 }), 760);
  // Nothing laid out yet.
  assert.equal(resizedLongSide({ wanted: 0, requested: 1520, encoded: 1520 }), null);
  assert.equal(resizedLongSide({ wanted: 1520, requested: 1520, encoded: 0 }), null);
});

check('asks for exactly the size shown once it has settled', () => {
  const { resizedLongSide } = mirrorModule;
  const settled = (wanted: number, requested: number, encoded: number) =>
    resizedLongSide({ wanted, requested, encoded, settled: true });
  // Inside the band that is kept while the size may still change.
  assert.equal(settled(1600, 1520, 1520), 1600);
  assert.equal(settled(1500, 1520, 1520), 1500);
  // The host made an odd size even, up or down: that is what was asked for.
  assert.equal(settled(1521, 1521, 1522), null);
  assert.equal(settled(1521, 1521, 1520), null);
  assert.equal(settled(1521, 1520, 1520), null);
  // All of the device's pixels are there already: only fewer of them can be asked for.
  assert.equal(settled(2560, 2000, 1334), null);
  assert.equal(settled(1300, 2000, 1334), 1300);
  assert.equal(settled(1400, 0, 1334), null);
  // A host that answers with another size than it was asked for is not asked the same again.
  assert.equal(settled(1500, 1500, 1520), null);
  assert.equal(settled(0, 1520, 1520), null);
});

check('sizes a foldable\'s stream for its larger screen once both have been shown', () => {
  const { foldableLongSide } = mirrorModule;
  // Connected folded: the stream was fitted to the cover screen (1456). The inner screen, shown
  // after the first unfold, wants 1652: less than the usual margin above, asked for all the same.
  assert.equal(foldableLongSide({ wanted: 1652, requested: 1456, encoded: 1456, sizedForBoth: false, screenShown: true }), 1652);
  // ...but not before the inner screen has drawn its first picture of the unfold: a new stream
  // then would make it wait for a first picture again.
  assert.equal(foldableLongSide({ wanted: 1652, requested: 1456, encoded: 1456, sizedForBoth: false, screenShown: false }), 'later');
  // Nothing to catch up on: no reason to wait either.
  assert.equal(foldableLongSide({ wanted: 1652, requested: 1652, encoded: 1654, sizedForBoth: false, screenShown: false }), null);
  // Asked for knowing both screens: the usual margins apply again.
  assert.equal(foldableLongSide({ wanted: 1700, requested: 1652, encoded: 1652, sizedForBoth: true, screenShown: true }), null);
  assert.equal(foldableLongSide({ wanted: 2000, requested: 1652, encoded: 1652, sizedForBoth: true, screenShown: true }), 2000);
  // Connected open: the stream already fits the larger screen.
  assert.equal(foldableLongSide({ wanted: 1652, requested: 1652, encoded: 1654, sizedForBoth: false, screenShown: true }), null);
  // A pixel or two of rounding by the host is no reason for a new stream.
  assert.equal(foldableLongSide({ wanted: 1458, requested: 1456, encoded: 1456, sizedForBoth: false, screenShown: true }), null);
  // The device gave all it has: nothing sharper to ask for.
  assert.equal(foldableLongSide({ wanted: 2400, requested: 2000, encoded: 1334, sizedForBoth: false, screenShown: true }), null);
  // Shown much smaller: fewer pixels, as for any device.
  assert.equal(foldableLongSide({ wanted: 760, requested: 1652, encoded: 1652, sizedForBoth: false, screenShown: true }), 760);
});

check('describes devices', () => {
  const device = {
    id: 'a', name: 'Test iPhone', kind: 'simulator', platform: 'ios', osVersion: '26.0',
    modelName: 'iPhone 17 Pro', state: 'shutdown', canBoot: true,
  };
  assert.equal(devices.describePlatform(device), 'iOS 26.0 Simulator');
  assert.equal(devices.describeDevice(device), 'iPhone 17 Pro · iOS 26.0 Simulator');
  assert.equal(devices.describeState(device), 'Shut Down');
  assert.equal(devices.describeDevice({ ...device, modelName: 'Test iPhone' }), 'iOS 26.0 Simulator');
  assert.equal(devices.describeSystem(device), 'iOS 26.0');
  assert.equal(devices.describeSubtitle(device), 'Simulator');
  assert.equal(devices.describeSubtitle({ ...device, kind: 'physical' }), 'iPhone 17 Pro');
  assert.equal(devices.describeSubtitle({ ...device, kind: 'emulator', platform: 'android' }),
    'Android Emulator');
});

check('groups devices into the sidebar’s sections, running ones first', () => {
  const device = (id, name, kind, state, extra = {}) => ({
    id, name, kind, state, platform: 'ios', osVersion: '26.0', modelName: name, canBoot: true, ...extra,
  });
  const list = [
    device('a', 'iPhone 9', 'simulator', 'shutdown'),
    device('b', 'iPhone 10', 'simulator', 'shutdown'),
    device('c', 'iPhone 17', 'simulator', 'booted'),
    device('d', 'Pixel', 'emulator', 'shutdown', { platform: 'android' }),
    device('e', 'Test iPhone', 'physical', 'unavailable', { unavailabilityReason: 'Locked' }),
    device('f', 'Old iPhone', 'simulator', 'unavailable'),
  ];
  const sections = devices.arrangeDeviceSections(list, { order: 'name' });
  assert.deepEqual(sections.map((section) => section.title),
    ['Devices', 'Simulators', 'Android Emulators', 'Unavailable']);
  // Devices stays, empty, so the page can say none is connected.
  assert.deepEqual(sections[0].devices, []);
  assert.deepEqual(sections[1].devices.map((entry) => entry.id), ['c', 'a', 'b']);
  assert.deepEqual(sections[3].devices.map((entry) => entry.id), ['f', 'e']);
  assert.equal(devices.deviceStatus(list[2], 'c'), 'live');
  assert.equal(devices.deviceStatus(list[2], null), null);
  assert.equal(devices.deviceStatus(list[4]), 'needsAttention');
  assert.equal(devices.deviceStatus(list[5]), 'failed');
  assert.equal(devices.deviceStatus({ ...list[0], state: 'booting' }), 'connecting');
});

check('draws the body the Mac draws for each kind of device', () => {
  const phone = (modelName, platform = 'ios') => ({ platform, modelName });
  assert.equal(frame.frameFamily(phone('iPhone 17'), 402, 874), 'phoneWithIsland');
  assert.equal(frame.frameFamily(phone('iPhone 14 Pro'), 393, 852), 'phoneWithIsland');
  assert.equal(frame.frameFamily(phone('iPhone 13 mini'), 375, 812), 'phoneWithNotch');
  assert.equal(frame.frameFamily(phone('iPhone SE (3rd generation)'), 375, 667), 'phoneWithHomeButton');
  // A 16:9 screen has a Home button below it, whatever the name.
  assert.equal(frame.frameFamily(phone('Test iPhone'), 375, 667), 'phoneWithHomeButton');
  assert.equal(frame.frameFamily(phone('iPad Air 11-inch (M4)', 'ipadOs'), 820, 1180), 'tablet');
  assert.equal(frame.frameFamily(phone('iPad (9th generation)', 'ipadOs'), 810, 1080), 'tabletWithHomeButton');
  assert.equal(frame.frameFamily(phone('Apple Watch Ultra 3', 'watchOs'), 205, 251), 'watchWithActionButton');
  assert.equal(frame.frameFamily(phone('Pixel 9', 'android'), 412, 915), 'androidPhone');
  assert.equal(frame.frameFamily(phone('Pixel Tablet', 'android'), 800, 1280), 'androidTablet');
  assert.equal(frame.frameFamily(phone('Pixel 9 Pro Fold', 'android'), 426, 883, true), 'androidFoldableCover');
  assert.equal(frame.frameFamily(phone('Pixel 9 Pro Fold', 'android'), 852, 883, true), 'androidFoldableInner');
  assert.equal(frame.frameFamily(phone('Galaxy Z Flip 6', 'android'), 360, 380, true), 'androidFlipCover');
  assert.equal(frame.frameFamily(phone('Galaxy Z Flip 6', 'android'), 412, 996, true), 'androidFlipInner');
  assert.equal(frame.isAppleFoldable({ platform: 'ios', modelName: 'iPhone Duo', modelIdentifier: 'iPhone19,4' }), true);
  assert.equal(frame.isAppleFoldable({ platform: 'android', modelName: 'Pixel 9 Pro Fold' }), false);
  assert.equal(frame.isAppleFoldable({ platform: 'ios', modelName: 'iPhone 17 Pro' }), false);
  const island = frame.frameShape('phoneWithIsland', 402, 874);
  assert.deepEqual(island.insets, { top: 17, right: 17, bottom: 17, left: 17 });
  assert.equal(island.cutout.kind, 'island');
  const pixel = frame.frameShape('androidPhone', 412, 915);
  assert.equal(pixel.cutout?.kind, 'punch-hole');
  // A larger screen scales the body with it.
  assert.equal(frame.frameShape('phoneWithIsland', 804, 1748).screenRadius, 110);
});

check('a zoom stops on its way where each pixel of the device is one of the display\'s', () => {
  const { pixelExactScale, zoomInScale, zoomOutScale, ZOOM_MAX, ZOOM_MIN } = frame;
  assert.equal(pixelExactScale(3, 2), 1.5);
  assert.equal(pixelExactScale(2, 2), 1);
  assert.equal(pixelExactScale(3, 1), ZOOM_MAX);
  assert.equal(pixelExactScale(3, 0), 3, 'an unknown pixel ratio counts as 1');
  assert.equal(pixelExactScale(null, 2), null);
  assert.equal(pixelExactScale(NaN, 2), null);
  // 1.25 → 1.5 → 1.875, where a plain step would go from 1.25 to 1.5625, and the same way back.
  assert.equal(zoomInScale(1.25, 1.5), 1.5);
  assert.equal(zoomInScale(1.5, 1.5), 1.875);
  assert.equal(zoomOutScale(1.875, 1.5), 1.5);
  assert.equal(zoomOutScale(1.5, 1.5), 1.2);
  // A step that would end within a hundredth of it stops there; one that starts there leaves it.
  assert.equal(zoomInScale(1.199, 1.5), 1.5);
  assert.equal(zoomOutScale(1.876, 1.5), 1.5);
  assert.equal(zoomInScale(1.495, 1.5), 1.495 * 1.25);
  assert.equal(zoomOutScale(1.505, 1.5), 1.505 / 1.25);
  // Out of reach of this step, or not known: a plain one.
  assert.equal(zoomInScale(1, 1.5), 1.25);
  assert.equal(zoomInScale(1, null), 1.25);
  assert.equal(zoomInScale(ZOOM_MAX, ZOOM_MAX), null);
  assert.equal(zoomInScale(2.9, ZOOM_MAX), ZOOM_MAX);
  assert.equal(zoomOutScale(ZOOM_MIN, ZOOM_MIN), null);
});

check('a picture that is its screen to a pixel or two is drawn at its own size', () => {
  const { picturePlace } = frame;
  // 188.3 by 409.4 CSS pixels at a pixel ratio of 2 is 376.6 by 818.8; the host sent 376 by 818.
  const screen = { x: 20.35, y: 12.2, width: 188.3, height: 409.4 };
  assert.deepEqual(picturePlace(screen, { width: 376, height: 818 }, 2), { x: 20.5, y: 12.5, width: 188, height: 409 });
  assert.deepEqual(picturePlace(screen, { width: 378, height: 820 }, 2), { x: 20, y: 12, width: 189, height: 410 });
  // On whole pixels of the display at every pixel ratio, however the browser is zoomed.
  for (const ratio of [1, 1.1, 1.5, 2, 2.2, 3]) {
    const place = picturePlace({ x: 7.77, y: 3.33, width: 300.4 / ratio, height: 651.7 / ratio }, { width: 300, height: 652 }, ratio);
    assert.equal(Math.round(place.width * ratio * 1e6) / 1e6, 300);
    assert.equal(Math.round(place.height * ratio * 1e6) / 1e6, 652);
    for (const at of [place.x, place.y]) assert.ok(Math.abs(at * ratio - Math.round(at * ratio)) < 1e-9);
  }
  // Another size, in either direction, is scaled to the screen: while a zoom runs, on the canvas.
  assert.equal(picturePlace(screen, { width: 376, height: 822 }, 2), screen);
  assert.equal(picturePlace(screen, { width: 372, height: 818 }, 2), screen);
  assert.equal(picturePlace(screen, { width: 376, height: 818 }, 1), screen);
  // Nothing drawn yet.
  assert.equal(picturePlace(screen, { width: 0, height: 0 }, 2), screen);
});

check('steps zoom scales and supports custom zoomScale in frameLayout', () => {
  assert.equal(frame.zoomInScale(1), 1.25);
  assert.equal(frame.zoomOutScale(1), 0.8);
  assert.equal(frame.zoomInScale(frame.ZOOM_MAX), null);
  assert.equal(frame.zoomOutScale(frame.ZOOM_MIN), null);
  const shape = frame.frameShape('phoneWithIsland', 402, 874);
  const fit = frame.frameLayout(shape, 402, 874, 0, 900, 700, 16);
  assert.ok(fit.fitScale > 0 && Math.abs(fit.scale - fit.fitScale) < 1e-9);
  const actual = frame.frameLayout(shape, 402, 874, 0, 900, 700, 16, 1);
  assert.equal(actual.scale, 1);
  assert.equal(actual.fitScale, fit.fitScale);
  assert.equal(actual.screen.width, 402);
  assert.equal(actual.screen.height, 874);
  // Taller than the stage: top margin is clamped to room so the user can scroll from the top.
  assert.equal(actual.body.y, 16);
});

check('places the screen inside the body, and taps on it map to the device exactly', () => {
  const shape = frame.frameShape('phoneWithHomeButton', 375, 667);
  for (const orientation of ['portrait', 'landscapeLeft', 'portraitUpsideDown', 'landscapeRight']) {
    const turns = protocol.quarterTurns(orientation);
    const layout = frame.frameLayout(shape, 375, 667, turns, 900, 700, 16);
    const { body, screen } = layout;
    // Inside the view with the margin, centred.
    assert.ok(body.x >= 16 - 1e-9 && body.y >= 16 - 1e-9);
    assert.ok(body.x + body.width <= 900 - 16 + 1e-9 && body.y + body.height <= 700 - 16 + 1e-9);
    assert.ok(Math.abs(body.x + body.width / 2 - 450) < 1e-9);
    assert.ok(Math.abs(body.y + body.height / 2 - 350) < 1e-9);
    // The screen keeps the upright picture's shape, inside the body.
    const upright = protocol.uprightSize(375, 667, orientation);
    assert.ok(Math.abs(screen.width / screen.height - upright.width / upright.height) < 1e-9);
    assert.ok(screen.x > body.x && screen.x + screen.width < body.x + body.width);
    // The Home-button bezels run along the picture's long side.
    const sideways = turns % 2 === 1;
    assert.equal(screen.x - body.x > screen.y - body.y, sideways);
    // The screen's centre is the device's centre, and its top left corner the native corner
    // the picture turns there.
    const centre = protocol.viewToNative(screen.width / 2, screen.height / 2, screen.width,
      screen.height, 375, 667, orientation, false);
    assert.ok(Math.abs(centre.x - 0.5) < 1e-6 && Math.abs(centre.y - 0.5) < 1e-6);
  }
  // The island sits at the top of a portrait screen and turns with the picture.
  const island = frame.frameShape('phoneWithIsland', 402, 874);
  const portrait = frame.frameLayout(island, 402, 874, 0, 600, 1000, 16);
  assert.ok(Math.abs(portrait.cutout.x + portrait.cutout.width / 2
    - (portrait.screen.x + portrait.screen.width / 2)) < 1e-9);
  assert.ok(portrait.cutout.y > portrait.screen.y && portrait.cutout.y < portrait.screen.y + 20);
  const turned = frame.frameLayout(island, 402, 874, 1, 1000, 600, 16);
  // A quarter turn clockwise takes the screen's top edge to the right.
  assert.ok(turned.cutout.x + turned.cutout.width / 2 > turned.screen.x + turned.screen.width * 0.9);
  assert.equal(frame.frameLayout(island, 0, 874, 0, 600, 1000), null);
});

check('draws the Duo spine on the cover and the crease on the lit inner screen', () => {
  const duo = { platform: 'ios', modelName: 'iPhone Duo' };
  const cover = frame.shapeForDevice(duo, 466, 678);
  const inner = frame.shapeForDevice(duo, 669, 951);
  assert.equal(cover.family, 'foldableCover');
  assert.deepEqual(cover.screenCorners, [8, 59, 59, 8]);
  assert.equal(inner.family, 'foldableInner');
  assert.equal(frame.frameFamily(null, 669, 951, true), inner.family);
  const closed = frame.frameLayout(cover, 466, 678, 1, 1100, 800);
  assert.equal(closed.hingeKind, 'spine');
  assert.deepEqual(closed.screenCorners, [8, 8, 59, 59].map((radius) => radius * closed.scale));
  assert.ok(closed.hinge.y < closed.screen.y);
  assert.equal(frame.withinScreen(1, 1, closed.screen, closed.screenCorners), false);
  const opened = frame.frameLayout(inner, 669, 951, 1, 1100, 800);
  assert.equal(opened.hingeKind, 'crease');
  assert.equal(opened.creaseAxis, 'horizontal');
  assert.ok(opened.hinge.width < opened.hinge.height);
  assert.ok(Math.abs(opened.hinge.x + opened.hinge.width / 2 - 550) < 1e-9);
  assert.equal(frame.hingeBend(opened.body, 1, 180), null);

  // Android book foldable (Pixel 9 Pro Fold): vertical crease in portrait, spine on left in cover.
  const pixelFold = { platform: 'android', modelName: 'Pixel 9 Pro Fold' };
  const androidCover = frame.shapeForDevice(pixelFold, 426, 883, true);
  const androidInner = frame.shapeForDevice(pixelFold, 852, 883, true);
  assert.equal(androidCover.family, 'androidFoldableCover');
  assert.equal(androidInner.family, 'androidFoldableInner');
  assert.equal(frame.foldableDisplayLabel(pixelFold, 426, 883, true), 'Cover');
  assert.equal(frame.foldableDisplayLabel(pixelFold, 852, 883, true), 'Inner');
  assert.equal(frame.foldableDisplayLabel({ platform: 'android', modelName: 'Pixel 9' }, 412, 915, false), null);
  const androidOpened = frame.frameLayout(androidInner, 852, 883, 0, 1100, 800);
  assert.equal(androidOpened.hingeKind, 'crease');
  assert.equal(androidOpened.creaseAxis, 'vertical');
  assert.ok(androidOpened.hinge.width < androidOpened.hinge.height);
  assert.ok(Math.abs(androidOpened.hinge.x + androidOpened.hinge.width / 2 - 550) < 1e-9);
  // Turned 90 degrees, the vertical crease becomes horizontal.
  const androidLandscape = frame.frameLayout(androidInner, 852, 883, 1, 1100, 800);
  assert.ok(androidLandscape.hinge.width > androidLandscape.hinge.height);
});

check('the perspective of a vertical-crease Android foldable maps back to native touch coordinates', () => {
  const orientations = ['portrait', 'landscapeRight', 'portraitUpsideDown', 'landscapeLeft'];
  const shape = frame.frameShape('androidFoldableInner', 852, 883);
  for (const [turns, orientation] of orientations.entries()) {
    const layout = frame.frameLayout(shape, 852, 883, turns, 1100, 800);
    const { screen, body } = layout;
    for (const degrees of [30, 90, 135, 179]) {
      const bend = frame.hingeBend(body, turns, degrees, 'vertical');
      assert.ok(bend);
      assert.equal(bend.vertical, turns % 2 === 0);
      const transforms = frame.hingePanels(bend);
      const centre = { x: body.x + body.width / 2, y: body.y + body.height / 2 };
      for (const [fractionX, fractionY] of [[0.2, 0.25], [0.75, 0.3], [0.3, 0.8], [0.85, 0.72], [0.5, 0.5]]) {
        const flatX = screen.x + fractionX * screen.width;
        const flatY = screen.y + fractionY * screen.height;
        const x = flatX - centre.x;
        const y = flatY - centre.y;
        const half = (bend.vertical ? x : y) <= 0 ? 0 : 1;
        const [, scale, distance, axis, rotation] = transforms[half].transform.match(
          /^scale\(([^)]+)\) perspective\(([^)]+)px\) rotate([XY])\(([^)]+)rad\)$/,
        );
        const [rx, ry, depth] = axis === 'Y'
          ? [x * Math.cos(rotation), y, -x * Math.sin(rotation)]
          : [x, y * Math.cos(rotation), y * Math.sin(rotation)];
        assert.ok(depth >= 0);
        const factor = scale / (1 - depth / distance);
        const flat = frame.unbendPoint(bend, centre.x + rx * factor, centre.y + ry * factor);
        assert.ok(Math.abs(flat.x - flatX) < 1e-9 && Math.abs(flat.y - flatY) < 1e-9);
        const native = (px, py) => protocol.viewToNative(px - screen.x, py - screen.y, screen.width,
          screen.height, 852, 883, orientation, false);
        const actual = native(flat.x, flat.y);
        const expected = native(flatX, flatY);
        assert.ok(Math.abs(actual.x - expected.x) < 1e-9 && Math.abs(actual.y - expected.y) < 1e-9);
      }
    }
  }
});

check('the perspective of both halves in every orientation maps back to native touch coordinates', () => {
  const orientations = ['portrait', 'landscapeRight', 'portraitUpsideDown', 'landscapeLeft'];
  const shape = frame.frameShape('foldableInner', 669, 951);
  for (const [turns, orientation] of orientations.entries()) {
    const layout = frame.frameLayout(shape, 669, 951, turns, 1100, 800);
    const { screen, body } = layout;
    for (const degrees of [20, 90, 130, 179]) {
      const bend = frame.hingeBend(body, turns, degrees);
      const transforms = frame.hingePanels(bend);
      const centre = { x: body.x + body.width / 2, y: body.y + body.height / 2 };
      for (const [fractionX, fractionY] of [[0.21, 0.23], [0.34, 0.71], [0.63, 0.32], [0.89, 0.78], [0.5, 0.5]]) {
        const flatX = screen.x + fractionX * screen.width;
        const flatY = screen.y + fractionY * screen.height;
        const x = flatX - centre.x;
        const y = flatY - centre.y;
        // Apply the actual CSS transform, right-to-left, around the centre of the panel.
        const half = (turns % 2 ? x : y) <= 0 ? 0 : 1;
        const [, scale, distance, axis, rotation] = transforms[half].transform.match(
          /^scale\(([^)]+)\) perspective\(([^)]+)px\) rotate([XY])\(([^)]+)rad\)$/,
        );
        const [rx, ry, depth] = axis === 'Y'
          ? [x * Math.cos(rotation), y, -x * Math.sin(rotation)]
          : [x, y * Math.cos(rotation), y * Math.sin(rotation)];
        assert.ok(depth >= 0);
        const factor = scale / (1 - depth / distance);
        const flat = frame.unbendPoint(bend, centre.x + rx * factor, centre.y + ry * factor);
        assert.ok(Math.abs(flat.x - flatX) < 1e-9 && Math.abs(flat.y - flatY) < 1e-9);
        const native = (px, py) => protocol.viewToNative(px - screen.x, py - screen.y, screen.width,
          screen.height, 669, 951, orientation, false);
        const actual = native(flat.x, flat.y);
        const expected = native(flatX, flatY);
        assert.ok(Math.abs(actual.x - expected.x) < 1e-9 && Math.abs(actual.y - expected.y) < 1e-9);
      }
    }
  }
});

check('keeps the identity and paired Macs between visits', () => {
  const items = new Map();
  const storage = {
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => items.set(key, String(value)),
  };
  const { Credentials, browserName } = credentialsModule;
  const first = new Credentials(protocol.generateIdentity, storage);
  const host = identity();
  first.rememberHost({ hostId: 'host-id', hostName: 'Test Mac', hostPublicKey: host.publicKey });
  const again = new Credentials(protocol.generateIdentity, storage);
  assert.equal(again.clientId, first.clientId);
  assert.deepEqual(again.privateKey, first.privateKey);
  assert.deepEqual(again.host('host-id'),
    { hostId: 'host-id', hostName: 'Test Mac', hostPublicKey: host.publicKey });
  again.renameHost('host-id', 'Renamed Mac');
  assert.equal(new Credentials(protocol.generateIdentity, storage).host('host-id').hostName, 'Renamed Mac');
  again.forgetHost('host-id');
  assert.equal(new Credentials(protocol.generateIdentity, storage).host('host-id'), null);
  assert.equal(browserName('Mozilla/5.0 (Macintosh) AppleWebKit/605.1.15 Version/26.0 Safari/605.1.15'),
    'Safari on macOS');
  assert.equal(browserName('Mozilla/5.0 (Macintosh) Chrome/140.0 Safari/537.36 Edg/140.0'),
    'Edge on macOS');
});

check('names the browser by itself and its system, never "this Mac"', () => {
  const { browserName } = credentialsModule;
  const mac = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) '
    + 'Version/26.0 Safari/605.1.15';
  assert.equal(browserName(mac, 0), 'Safari on macOS');
  // iPadOS Safari asks for the desktop site and says Macintosh; it has a touch screen.
  assert.equal(browserName(mac, 5), 'Safari on iPadOS');
  assert.equal(browserName('Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) AppleWebKit/605.1.15 '
    + '(KHTML, like Gecko) CriOS/140.0 Mobile/15E148 Safari/604.1', 5), 'Chrome on iOS');
  assert.equal(browserName('Mozilla/5.0 (iPad; CPU OS 26_0 like Mac OS X) AppleWebKit/605.1.15 '
    + '(KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1', 5), 'Safari on iPadOS');
  assert.equal(browserName('Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) '
    + 'Chrome/140.0 Safari/537.36'), 'Chrome on Windows');
  assert.equal(browserName('Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0'),
    'Firefox on Linux');
  assert.equal(browserName('Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, like Gecko) '
    + 'Chrome/140.0 Mobile Safari/537.36'), 'Chrome on Android');
  assert.equal(browserName('Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) '
    + 'Chrome/140.0 Safari/537.36'), 'Chrome on ChromeOS');
  assert.equal(browserName('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) '
    + 'HeadlessChrome/140.0.0.0 Safari/537.36'), 'Chrome on macOS');
  // A browser it does not know is not taken for Safari just because it says "Safari/".
  assert.equal(browserName('Mozilla/5.0 (Windows NT 10.0) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36'),
    'A web browser on Windows');
  assert.equal(browserName('curl/8.0'), 'A web browser');
});

check('renames credentials stored with the old "on this Mac" wording, keeping the keys', () => {
  const { Credentials, browserName } = credentialsModule;
  const keys = identity();
  const toBase64 = (bytes) => Buffer.from(bytes).toString('base64');
  const stored = {
    clientId: keys.clientId, clientName: 'Chrome on this Mac', privateKey: toBase64(keys.privateKey),
    publicKey: toBase64(keys.publicKey), hosts: { 'host-id': { name: 'Test Mac', publicKey: toBase64(keys.publicKey) } },
  };
  const items = new Map([['tether.remote.v1', JSON.stringify(stored)]]);
  const storage = { getItem: (key) => items.get(key) ?? null, setItem: (key, value) => items.set(key, String(value)) };
  const credentials = new Credentials(protocol.generateIdentity, storage);
  assert.equal(credentials.clientId, keys.clientId);
  assert.deepEqual(credentials.privateKey, keys.privateKey);
  assert.equal(credentials.clientName, browserName());
  assert.ok(!credentials.clientName.endsWith('on this Mac'));
  assert.equal(credentials.host('host-id').hostName, 'Test Mac');
  assert.equal(JSON.parse(items.get('tether.remote.v1')).clientName, browserName());
});

check('accepts timed codes and reusable session links and clears their fragments', () => {
  const token = '012345'.repeat(7);
  let cleared = '';
  Object.assign(globalThis, {
    location: { pathname: '/', search: '?bench', hash: '' },
    history: { replaceState: (_state, _title, url) => { cleared = url; } },
  });
  try {
    for (const [input, expected] of [['123 456', '123456'], [token, token], [token.slice(1), null]]) {
      location.hash = '#pair=' + input;
      cleared = '';
      assert.equal(transport.takePairingCode(), expected);
      assert.equal(cleared, '/?bench');
    }
  } finally {
    Reflect.deleteProperty(globalThis, 'location');
    Reflect.deleteProperty(globalThis, 'history');
  }
});

check('connects to its own address at /ws, wss beside https', () => {
  const { webSocketURL, INSECURE_CONTEXT_MESSAGE } = transport;
  assert.equal(webSocketURL('http://localhost:52800/'), 'ws://localhost:52800/ws');
  // Through an SSH forward on another port of another machine, with a device in the address.
  assert.equal(webSocketURL('http://localhost:9000/?device=A#pair=123456'), 'ws://localhost:9000/ws');
  // Behind an HTTPS proxy under its own name, on the default port or another.
  assert.equal(webSocketURL('https://mac.example.ts.net/'), 'wss://mac.example.ts.net/ws');
  assert.equal(webSocketURL('https://proxy.example.com:8443/'), 'wss://proxy.example.com:8443/ws');
  assert.equal(webSocketURL('http://[::1]:52800/'), 'ws://[::1]:52800/ws');
  // Under a fleet hub, beside the page's own folder.
  assert.equal(webSocketURL('https://fleet.example.com/h/studio-mac/?device=A'),
    'wss://fleet.example.com/h/studio-mac/ws');
  assert.equal(webSocketURL('http://localhost:48640/h/studio-mac/'), 'ws://localhost:48640/h/studio-mac/ws');
  assert.match(INSECURE_CONTEXT_MESSAGE, /localhost or https/);
});

check('maps touches, buttons and inspector highlights through 3D foldable screen meshes', () => {
  // Build a 4×4 perspective-warped mesh (2×2 screen cells inside a 1-cell bezel).
  const xs = [0, 20, 220, 420, 440];
  const ys = [0, 30, 330, 630, 660];
  const points = [];
  const depths = [];
  for (const y of ys) {
    for (const x of xs) {
      // Mild perspective foreshortening + V-bend around the horizontal midline (y = 330).
      const bend = Math.abs(y - 330) / 330;
      const depth = 0.45 + 0.08 * bend;
      const scale = 0.5 / depth;
      points.push(500 + (x - 220) * scale * 0.9, 360 + (y - 330) * scale * 0.85);
      depths.push(depth);
    }
  }
  // Rounded-corner octagon outline in normalised native 0…1 coordinates.
  const outline = [0.08, 0, 0.92, 0, 1, 0.08, 1, 0.92, 0.92, 1, 0.08, 1, 0, 0.92, 0, 0.08];
  const mesh = {
    xs,
    ys,
    screenColStart: 1,
    screenColEnd: 3,
    screenRowStart: 1,
    screenRowEnd: 3,
    screenX: 20,
    screenY: 30,
    screenWidth: 400,
    screenHeight: 600,
    points,
    depths,
    outline,
    displayWidth: 400,
    displayHeight: 600,
  };

  // Forward → inverse round-trip on interior screen points.
  for (const [nx, ny] of [[0.2, 0.25], [0.5, 0.5], [0.78, 0.72], [0.15, 0.85]]) {
    const view = foldable3d.nativeToView3D(mesh, nx, ny);
    const back = foldable3d.viewToNative3D(mesh, view.x, view.y, false);
    assert.ok(back, `point (${nx}, ${ny}) maps back inside screen`);
    assert.ok(Math.abs(back.x - nx) < 1e-4 && Math.abs(back.y - ny) < 1e-4);
  }

  // Clipped corner outside rounded hull is rejected unclamped, but clamped drags stay in 0…1.
  const cornerView = foldable3d.nativeToView3D(mesh, 0.01, 0.01);
  assert.equal(foldable3d.viewToNative3D(mesh, cornerView.x, cornerView.y, false), undefined);
  const clamped = foldable3d.viewToNative3D(mesh, 0, 0, true);
  assert.ok(clamped.x >= 0 && clamped.x <= 1 && clamped.y >= 0 && clamped.y <= 1);

  // Hardware button hit-test picks nearest depth and respects slop.
  const buttons = [
    { button: 'volumeUp', outline: [100, 100, 110, 100, 110, 140, 100, 140], centreX: 105, centreY: 120, depth: 0.6 },
    { button: 'lock', outline: [100, 100, 110, 100, 110, 140, 100, 140], centreX: 105, centreY: 120, depth: 0.4 },
  ];
  assert.equal(foldable3d.hitTestButtons(buttons, 105, 120), 'lock');
  assert.equal(foldable3d.hitTestButtons(buttons, 114, 120, 6), 'lock');
  assert.equal(foldable3d.hitTestButtons(buttons, 200, 200, 6), null);

  // Accessibility tree mapping & curved highlight polygon round-trip in portrait and landscapeRight.
  const treeScreen = { width: 400, height: 600 };
  const buttonFrame = { x: 80, y: 120, width: 160, height: 60 };
  for (const turns of [0, 1, 2, 3]) {
    const poly = foldable3d.elementPolygon3D(mesh, buttonFrame, treeScreen, turns, 4);
    assert.equal(poly.length, 16);
    const avgX = poly.reduce((sum, p) => sum + p.x, 0) / poly.length;
    const avgY = poly.reduce((sum, p) => sum + p.y, 0) / poly.length;
    const treePt = foldable3d.treePointForView3D(mesh, avgX, avgY, treeScreen, turns);
    assert.ok(treePt, `centroid maps to tree for turns=${turns}`);
    assert.ok(Math.abs(treePt.x - 160) < 15 && Math.abs(treePt.y - 150) < 15);
  }

  // Geometry builder emits 3×3 vertices (9 * 4 floats) and 2×2 quads (24 indices).
  const geom = foldable3d.buildScreenGeometry(mesh);
  assert.equal(geom.vertices.length, 3 * 3 * 4);
  assert.equal(geom.indices.length, 2 * 2 * 6);
  assert.equal(geom.vertices[2], 0);
  assert.equal(geom.vertices[3], 0);
  assert.equal(geom.vertices[geom.vertices.length - 2], 1);
  assert.equal(geom.vertices[geom.vertices.length - 1], 1);
});

check('keeps the first video frame when the 3D display switch arrives later', async () => {
  // Exercise the readiness of each display without a GPU.
  const context = new Proxy({}, { get: () => () => true });
  const canvas = { getContext: () => context };
  const screen = { outline: [], displayWidth: 669, displayHeight: 951 };
  const globals = {
    document: globalThis.document,
    createImageBitmap: globalThis.createImageBitmap,
  };
  globalThis.document = { createElement: () => ({ getContext: () => context }) };
  globalThis.createImageBitmap = async () => ({ close() {} });
  try {
    const renderer = new foldable3d.Foldable3DCanvas(canvas);
    const pose = (sequence, activeDisplay, previewingOpening = false) => ({
      sequence, activeDisplay, previewingOpening, screen, shellPng: new Uint8Array(),
    });
    renderer.setVideoDisplay('cover');
    renderer.presentVideo({});
    await renderer.applyFrame(pose(1, 'cover'));
    assert.equal(renderer.hasLiveVideo, true);

    renderer.setVideoDisplay('inner');
    renderer.presentVideo({});
    await renderer.applyFrame({ ...pose(2, 'inner', true), outgoing: screen });
    assert.equal(renderer.hasLiveVideo, false, 'the preview cannot receive touches');
    await renderer.applyFrame({ ...pose(3, 'inner'), outgoing: screen });
    assert.equal(renderer.hasLiveVideo, true, 'the inner display already has its picture');

    renderer.setVideoDisplay('cover');
    await renderer.applyFrame(pose(4, 'cover'));
    assert.equal(renderer.hasLiveVideo, false, 'the previous cover picture cannot receive touches');
    renderer.presentVideo({});
    assert.equal(renderer.hasLiveVideo, true);

    const decoding = renderer.applyFrame(pose(5, 'cover'));
    renderer.clear();
    await decoding;
    assert.equal(renderer.hasFrame, false, 'decoding from an old stream cannot restore its shell');
  } finally {
    Object.assign(globalThis, globals);
  }
});

check('paints queued shells in order across separate refreshes', async () => {
  const context = new Proxy({}, { get: () => () => true });
  const canvas = { getContext: () => context };
  const globals = {
    document: globalThis.document,
    createImageBitmap: globalThis.createImageBitmap,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
  };
  const callbacks = new Map();
  let nextHandle = 0;
  globalThis.document = { createElement: () => ({ getContext: () => context }) };
  globalThis.createImageBitmap = async () => ({ close() {} });
  globalThis.requestAnimationFrame = (callback) => {
    callbacks.set(++nextHandle, callback);
    return nextHandle;
  };
  globalThis.cancelAnimationFrame = (handle) => { callbacks.delete(handle); };
  function tick(t) {
    const ready = [...callbacks];
    for (const [handle, callback] of ready) {
      if (callbacks.delete(handle)) callback(t);
    }
  }
  try {
    const renderer = new foldable3d.Foldable3DCanvas(canvas);
    const pose = (sequence) => ({
      sequence, activeDisplay: 'cover', previewingOpening: false, shellPng: new Uint8Array(),
    });
    renderer.setVideoDisplay('cover');
    await renderer.applyFrame(pose(1));
    await renderer.applyFrame(pose(2));
    await renderer.applyFrame(pose(3));
    assert.equal(renderer.currentFrame.sequence, 1);
    tick(16);
    assert.equal(renderer.currentFrame.sequence, 2);
    renderer.presentVideo({}, 16);
    assert.equal(renderer.currentFrame.sequence, 2, 'both callbacks on one refresh show the same shell');
    tick(32);
    assert.equal(renderer.currentFrame.sequence, 3);

    await renderer.applyFrame(pose(4));
    renderer.resetStream(true);
    await renderer.applyFrame({ ...pose(1), streamId: 2 });
    tick(48);
    assert.equal(renderer.currentFrame.sequence, 4, 'queued shells finish painting when the display stays the same');
    tick(64);
    assert.equal(renderer.currentFrame.streamId, 2);
    await renderer.applyFrame({ ...pose(2), streamId: 2 });
    renderer.resetStream();
    tick(80);
    assert.equal(renderer.currentFrame.sequence, 1, 'queued shells are discarded when the display changes');
    renderer.destroy();
  } finally {
    Object.assign(globalThis, globals);
  }
});

/**
 * Runs `body` with the page's globals the 3D canvas needs replaced: a WebGL context that records
 * its texture uploads, an image decoder that counts its calls, and workers that answer a shell
 * with `answer`.
 */
async function withShellWorkers(answer, body) {
  const uploads = [];
  const context = new Proxy({}, {
    get: (_, name) => (name === 'texImage2D' ? (...args) => { uploads.push(args); } : () => true),
  });
  const workers = [];
  class StubWorker {
    onmessage = null;
    onerror = null;
    terminated = false;
    received = [];
    constructor() { workers.push(this); }
    postMessage(message) {
      this.received.push(message);
      queueMicrotask(() => this.onmessage?.({ data: answer(message) }));
    }
    terminate() { this.terminated = true; }
  }
  const globals = {
    document: globalThis.document,
    createImageBitmap: globalThis.createImageBitmap,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
    Worker: globalThis.Worker,
  };
  const browserDecodes = { count: 0 };
  globalThis.document = { createElement: () => ({ getContext: () => context }) };
  globalThis.createImageBitmap = async () => {
    browserDecodes.count += 1;
    return { close() {} };
  };
  globalThis.requestAnimationFrame = () => 1;
  globalThis.cancelAnimationFrame = () => {};
  globalThis.Worker = StubWorker;
  const renderer = new foldable3d.Foldable3DCanvas({ getContext: () => context });
  try {
    await body({ renderer, uploads, workers, browserDecodes });
  } finally {
    renderer.destroy();
    Object.assign(globalThis, globals);
  }
}

check('uploads a shell its workers decoded as plain bytes', async () => {
  const answer = ({ id }) => ({ id, width: 2, height: 1, buffer: new ArrayBuffer(16), length: 8 });
  await withShellWorkers(answer, async ({ renderer, uploads, workers, browserDecodes }) => {
    assert.equal(workers.length, 0);
    const shellPng = new Uint8Array([1, 2, 3]);
    await renderer.applyFrame({ sequence: 1, activeDisplay: 'cover', previewingOpening: false, shellPng });
    assert.equal(workers.length, 2);
    assert.equal(renderer.currentFrame.sequence, 1);
    assert.equal(workers[0].received[0].png, shellPng);
    // Width, height and the bytes themselves, not a picture the upload has to read back.
    const upload = uploads.at(-1);
    assert.equal(upload.length, 9);
    assert.deepEqual([upload[3], upload[4]], [2, 1]);
    assert.ok(upload[8] instanceof Uint8Array);
    assert.equal(upload[8].length, 8);
    assert.equal(browserDecodes.count, 0);
    renderer.destroy();
    assert.deepEqual(workers.map((worker) => worker.terminated), [true, true]);
  });
});

check('decodes shells with the browser’s decoder from the first its workers refuse', async () => {
  const answer = ({ id }) => ({ id, error: 'PNG is not plain 8-bit RGBA' });
  await withShellWorkers(answer, async ({ renderer, uploads, workers, browserDecodes }) => {
    const pose = (sequence) => ({ sequence, activeDisplay: 'cover', previewingOpening: false, shellPng: new Uint8Array() });
    await renderer.applyFrame(pose(1));
    assert.equal(renderer.currentFrame.sequence, 1);
    assert.equal(browserDecodes.count, 1);
    assert.equal(uploads.at(-1).length, 6, 'the bitmap is uploaded as a picture');
    assert.deepEqual(workers.map((worker) => worker.terminated), [true, true]);
    const sent = workers.map((worker) => worker.received.length);
    await renderer.applyFrame(pose(2));
    assert.equal(browserDecodes.count, 2);
    assert.deepEqual(workers.map((worker) => worker.received.length), sent, 'the workers are not asked again');
  });
});

check('keeps the host’s order under Recent, running first, and sorts by name or OS version', () => {
  const simulator = (id, name, osVersion, state = 'shutdown') => (
    { id, name, kind: 'simulator', platform: 'ios', osVersion, state, canBoot: true }
  );
  // As a Mac sends them in its Recent order, with one that started since at the end.
  const list = [
    simulator('sim-c', 'iPhone 18 Pro', '26.3'),
    simulator('sim-a', 'iPad (A16)', '18.0'),
    { id: 'emu-1', name: 'Pixel 9 Pro Fold', kind: 'emulator', platform: 'android', osVersion: '15', state: 'shutdown', canBoot: true },
    simulator('sim-d', 'Apple Watch SE', '27.1'),
    simulator('sim-b', 'iPhone Duo', '27.0', 'booted'),
    { id: 'phys-2', name: 'Test iPhone', kind: 'physical', platform: 'ios', osVersion: '27.2', state: 'unavailable', canBoot: false },
    { id: 'phys-1', name: 'Spare iPhone', kind: 'physical', platform: 'ios', osVersion: '26.0', state: 'unavailable', canBoot: false },
  ];
  const ids = (section) => section.devices.map((d) => d.id);
  const recent = devices.arrangeDeviceSections(list);
  assert.deepEqual(recent.map((s) => s.id), ['physical', 'simulator', 'emulator', 'unavailable']);
  assert.deepEqual(ids(recent[1]), ['sim-b', 'sim-c', 'sim-a', 'sim-d']);
  assert.deepEqual(ids(recent[3]), ['phys-2', 'phys-1']);

  const byName = devices.arrangeDeviceSections(list, { order: 'name' });
  assert.deepEqual(ids(byName[1]), ['sim-b', 'sim-d', 'sim-a', 'sim-c']);
  assert.deepEqual(ids(byName[3]), ['phys-1', 'phys-2']);

  const byOs = devices.arrangeDeviceSections(list, { order: 'osVersion', group: 'simulator' });
  assert.deepEqual(byOs.map((s) => s.id), ['simulator']);
  assert.deepEqual(ids(byOs[0]), ['sim-d', 'sim-b', 'sim-c', 'sim-a']);

  const filtered = devices.arrangeDeviceSections(list, { query: 'pixel' });
  assert.deepEqual(filtered.map((s) => s.id), ['emulator']);
});

let failures = 0;
for (const { name, body } of checks) {
  try {
    await body();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.log(`FAIL ${name}\n     ${error.stack?.split('\n').join('\n     ')}`);
  }
}
console.log(`${checks.length - failures} of ${checks.length} checks passed`);
process.exit(failures ? 1 : 0);
