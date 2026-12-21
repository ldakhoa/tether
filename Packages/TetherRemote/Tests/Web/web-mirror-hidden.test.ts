import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';
import { HIDDEN_RELEASE_MS, Mirror } from '../../Web/src/lib/mirror.ts';

function withGlobals(overrides: Record<string, unknown>, run: () => Promise<void>) {
  const saved = new Map<string, PropertyDescriptor | undefined>();
  for (const [key, value] of Object.entries(overrides)) {
    saved.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    if (value === undefined) {
      delete (globalThis as Record<string, unknown>)[key];
    } else {
      Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
    }
  }
  return run().finally(() => {
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete (globalThis as Record<string, unknown>)[key];
    }
  });
}

for (const version of [5, 14, 15]) test(`Mirror gives its stream back and restores it when visible on protocol ${version}`, async (t) => {
  const sent: Array<Record<string, unknown>> = [];
  const events: Array<Record<string, unknown>> = [];
  let opened!: (socket: Socket) => void;
  const opening = new Promise<Socket>((resolve) => { opened = resolve; });
  class Socket {
    static OPEN = 1;
    readyState = Socket.OPEN;
    onmessage?: (event: { data: ArrayBuffer }) => void;
    constructor() { opened(this); }
    close() {}
  }
  const page = Object.assign(new EventTarget(), { visibilityState: 'visible' });
  const setVisibility = (state: 'visible' | 'hidden') => {
    page.visibilityState = state;
    page.dispatchEvent(new Event('visibilitychange'));
  };

  await withGlobals({
    WebSocket: Socket,
    VideoDecoder: undefined,
    EncodedVideoChunk: undefined,
    location: { protocol: 'https:', host: 'example.com' },
    window: new EventTarget(),
    document: page,
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame: () => 0,
    cancelAnimationFrame() {},
  }, async () => {
    t.mock.method(globalThis, 'fetch', async () => ({
      ok: true,
      json: async () => ({ hostId: 'test-host', versions: { min: 1, max: version } }),
    }) as unknown as Response);
    const client = {
      send: (message: Record<string, unknown>) => sent.push(message),
      receive: () => events.splice(0),
      takeOutgoing: () => new Uint8Array(),
      free() {},
      ping() {},
      sendFeedback() {},
    };
    const protocol = {
      Client: { connect: () => client },
      protocolVersion: () => version,
      quarterTurns: () => 0,
    };
    const connection = new Connection(protocol as never, {
      host: () => ({ hostId: 'test-host' }),
      renameHost() {},
    } as never);
    connection.start();
    const socket = await opening;
    const deliver = (...batch: Array<Record<string, unknown>>) => {
      events.push(...batch);
      socket.onmessage?.({ data: new ArrayBuffer(0) });
    };
    deliver({ type: 'established', version });

    const canvas = { getContext: () => null, style: {}, hidden: true, width: 0, height: 0 };
    let openedHere = true;
    const mirror = new Mirror({
      connection,
      protocol: protocol as never,
      canvas: canvas as never,
      stage: { dataset: {}, clientWidth: 300, clientHeight: 400 } as never,
      codecPreference: 'auto',
      keepsEnded: () => version >= 14,
      canRestartLegacy: id => id === 'DEV-1' && openedHere,
      onChange() {},
    });
    const startStream = async (streamId: number) => {
      const request = sent.filter((m) => m.type === 'startStream').at(-1) as { requestId: number; deviceId: string };
      assert.equal(request.deviceId, 'DEV-1');
      deliver({
        type: 'reply',
        requestId: request.requestId,
        result: {
          type: 'streamStarted',
          info: {
            streamId, deviceId: 'DEV-1', codec: 'mjpeg', orientation: 'portrait',
            width: 120, height: 240, pointWidth: 120, pointHeight: 240,
          },
        },
      });
    };
    const stops = () => sent.filter((m) => m.type === 'stopStream').map((m) => m.streamId);
    const starts = () => sent.filter((m) => m.type === 'startStream').length;

    t.mock.timers.enable({ apis: ['setTimeout'] });
    try {
      const shown = mirror.show('DEV-1');
      await startStream(10);
      await shown;
      assert.equal(starts(), 1);
      assert.equal(sent.find(m => m.type === 'startStream')?.previewOnly, undefined);

      // A short look away keeps the stream and asks for a keyframe on the way back.
      setVisibility('hidden');
      t.mock.timers.tick(HIDDEN_RELEASE_MS - 1000);
      setVisibility('visible');
      t.mock.timers.tick(HIDDEN_RELEASE_MS);
      assert.deepEqual(stops(), []);
      assert.equal(starts(), 1);
      assert.ok(sent.some((m) => m.type === 'requestKeyframe' && m.streamId === 10));

      // Staying hidden gives the stream back; the device stays chosen.
      setVisibility('hidden');
      t.mock.timers.tick(HIDDEN_RELEASE_MS);
      assert.deepEqual(stops(), [10]);
      assert.equal(mirror.deviceId, 'DEV-1');
      assert.equal(mirror.status, 'starting');
      t.mock.timers.tick(HIDDEN_RELEASE_MS * 3);
      assert.equal(starts(), 1, 'a hidden page asks for no stream');

      // The old wire can only send an ordinary open. Once the watched
      // hold disappears it must wait for the person to choose it again.
      if (version === 14) {
        openedHere = false;
        setVisibility('visible');
        mirror.setCodecPreference('mjpeg');
        assert.equal(starts(), 1, 'restoring a hidden preview must not open a released device');
        assert.equal(mirror.status, 'idle');
        openedHere = true;
        const again = mirror.show('DEV-1');
        await startStream(11);
        await again;
        openedHere = false;
        mirror.setCodecPreference('auto');
        assert.equal(starts(), 2, 'a codec change cannot open a released device');
        return;
      }

      // Showing the page starts a new stream for the same device.
      setVisibility('visible');
      assert.equal(starts(), 2);
      assert.equal(sent.filter(m => m.type === 'startStream').at(-1)?.previewOnly, version === 15 ? true : undefined);
      await startStream(11);
      await new Promise((resolve) => setImmediate(resolve));
      assert.equal(mirror.deviceId, 'DEV-1');
      setVisibility('hidden');
      t.mock.timers.tick(HIDDEN_RELEASE_MS);
      assert.deepEqual(stops(), [10, 11]);

      // A mirror stopped on purpose stays stopped when the page comes back.
      mirror.stop();
      setVisibility('visible');
      assert.equal(starts(), 2);
      assert.equal(mirror.status, 'idle');
      if (version === 15) {
        const reopened = mirror.show('DEV-1');
        await startStream(12);
        await reopened;
        mirror.setCodecPreference('mjpeg');
        assert.equal(starts(), 4);
        assert.equal(sent.filter(m => m.type === 'startStream').at(-1)?.previewOnly, true);
        await startStream(13);
        await new Promise((resolve) => setImmediate(resolve));
        deliver({ type: 'streamEnded', streamId: 13, reason: 'Session ended' });
        mirror.setCodecPreference('auto');
        assert.equal(mirror.status, 'ended');
        assert.equal(starts(), 4, 'changing codec cannot reopen an ended picture');
      }
    } finally {
      t.mock.timers.reset();
      mirror.destroy();
      connection.leave();
    }
  });
});
