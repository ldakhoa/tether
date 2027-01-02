import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  clipboardChord, DeviceCopier, hasCommandKey, MAX_PASTE_BYTES, pasteTooLarge,
  canGetClipboard, canSendClipboard, clipboardNotice, pasteboardTextFrom, readClipboard,
  sendClipboardArguments, toolbarClipboard, writeClipboard, type CopierOptions, type CopyAnswer, type TextClipboard,
} from '../../Web/src/lib/clipboard.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const key = (letter: string, held: Partial<KeyboardEvent> = { metaKey: true }) => ({
  code: `Key${letter.toUpperCase()}`, key: letter,
  metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...held,
});

test('⌘ copies and pastes, and Control does on a keyboard without ⌘', () => {
  assert.equal(clipboardChord(key('c'), true), 'copy');
  assert.equal(clipboardChord(key('x'), true), 'cut');
  assert.equal(clipboardChord(key('v'), true), 'paste');
  assert.equal(clipboardChord(key('a'), true), null);
  // Control-C is the device's own on a Mac.
  assert.equal(clipboardChord(key('c', { ctrlKey: true }), true), null);
  assert.equal(clipboardChord(key('c', { ctrlKey: true }), false), 'copy');
  assert.equal(clipboardChord(key('v', { ctrlKey: true }), false), 'paste');
  assert.equal(clipboardChord(key('c', { metaKey: true, shiftKey: true }), true), null);
  assert.equal(clipboardChord(key('c', { metaKey: true, altKey: true }), true), null);
  // A layout with no Latin letters goes by the key's place.
  assert.equal(clipboardChord({ ...key('c'), key: 'с' }, true), 'copy');
  assert.equal(hasCommandKey('MacIntel'), true);
  assert.equal(hasCommandKey('iPad'), true);
  assert.equal(hasCommandKey('Win32'), false);
  assert.equal(hasCommandKey('Linux x86_64'), false);
});

test('a paste carries 1 MB of UTF-8 at most', () => {
  assert.equal(pasteTooLarge('a'.repeat(MAX_PASTE_BYTES)), false);
  assert.equal(pasteTooLarge('a'.repeat(MAX_PASTE_BYTES + 1)), true);
  // Two bytes a character, three a UTF-16 unit, four for a surrogate pair.
  assert.equal(pasteTooLarge('é'.repeat(MAX_PASTE_BYTES / 2)), false);
  assert.equal(pasteTooLarge('é'.repeat(MAX_PASTE_BYTES / 2 + 1)), true);
  assert.equal(pasteTooLarge('😀'.repeat(MAX_PASTE_BYTES / 4)), false);
  assert.equal(pasteTooLarge('😀'.repeat(MAX_PASTE_BYTES / 4 + 1)), true);
});

class Item {
  data: Record<string, Promise<Blob>>;

  constructor(data: Record<string, Promise<Blob>>) {
    this.data = data;
  }
}

interface Fixture {
  secure?: boolean;
  /** A browser without ClipboardItem, or whose write takes no promise, or that refuses all. */
  browser?: 'safari' | 'textOnly' | 'noPromise' | 'refuses';
  offered?: boolean | null;
  controlKey?: CopierOptions['controlKey'];
  answer?: () => Promise<CopyAnswer>;
  timeoutMs?: number;
}

function fixture(options: Fixture = {}) {
  const { secure = true, browser = 'safari', offered = true, timeoutMs } = options;
  const answer = options.answer ?? (async () => ({ copied: true as const, text: 'Xin chào 👋' }));
  const log: string[] = [];
  const said: string[] = [];
  const written: string[] = [];
  let calls = 0;
  const clipboard = {
    writeText: async (text: string) => {
      if (browser === 'refuses') throw new Error('NotAllowedError');
      written.push(text);
    },
    write: browser === 'textOnly' ? undefined : async (items: unknown[]) => {
      log.push('write');
      if (browser === 'refuses' || browser === 'noPromise') throw new TypeError('not allowed');
      const blob = await (items[0] as Item).data['text/plain'];
      written.push(await blob.text());
    },
  };
  const environment = () => ({
    secure,
    clipboard: clipboard as never,
    ClipboardItem: browser === 'textOnly' ? undefined : Item as unknown as typeof ClipboardItem,
  });
  const copier = new DeviceCopier({
    environment,
    controlKey: options.controlKey ?? (id => 'direct:' + id),
    offered: () => offered,
    copy: (deviceId, cut) => {
      calls += 1;
      log.push(`copy ${deviceId}${cut ? ' cut' : ''}`);
      return answer();
    },
    deviceName: () => 'Test Pixel',
    say: (message) => said.push(message),
    timeoutMs,
  } satisfies CopierOptions);
  let pressed = 0;
  return {
    copier, log, said, written,
    calls: () => calls,
    pressed: () => pressed,
    take: (cut = false) => copier.take('phone', cut, () => { pressed += 1; }),
  };
}

const settled = () => new Promise((resolve) => setTimeout(resolve, 20));

test('a copy is begun in the key press’s own task and written when the text arrives', async () => {
  let arrive: (answer: CopyAnswer) => void;
  const f = fixture({ answer: () => new Promise((resolve) => { arrive = resolve; }) });
  assert.equal(f.take(), true);
  // Safari takes the write only here, before anything has been waited for.
  assert.deepEqual(f.log, ['copy phone', 'write']);
  assert.deepEqual(f.written, []);
  arrive!({ copied: true, text: 'Xin chào 👋' });
  await settled();
  assert.deepEqual(f.written, ['Xin chào 👋']);
  assert.deepEqual(f.said, ['Copied from Test Pixel.']);
  // The host pressed the key; the page did not send it as well.
  assert.equal(f.pressed(), 0);
});

test('a cut is one call, and a browser without ClipboardItem is given the text', async () => {
  const f = fixture({ browser: 'textOnly' });
  f.take(true);
  await settled();
  assert.deepEqual(f.log, ['copy phone cut']);
  assert.deepEqual(f.written, ['Xin chào 👋']);
});

test('a browser that takes no promise is given the text once it is here', async () => {
  const f = fixture({ browser: 'noPromise' });
  f.take();
  await settled();
  assert.deepEqual(f.written, ['Xin chào 👋']);
  assert.deepEqual(f.said, ['Copied from Test Pixel.']);
});

test('a refused write and an insecure page both say the text stayed on the device', async () => {
  const refused = fixture({ browser: 'refuses' });
  refused.take();
  await settled();
  assert.match(refused.said[0]!, /^Copied on the device, but this browser did not let/);

  const insecure = fixture({ secure: false });
  insecure.take();
  await settled();
  // The key was still pressed on the device, and nothing here was written.
  assert.equal(insecure.calls(), 1);
  assert.deepEqual(insecure.log, ['copy phone']);
  assert.match(insecure.said[0]!, /needs HTTPS or localhost/);
});

test('nothing copied is said, and nothing is written', async () => {
  const reason = 'Nothing was copied. Is something selected on the device?';
  const f = fixture({ answer: async () => ({ copied: false, pressed: true, reason }) });
  f.take();
  await settled();
  assert.deepEqual(f.said, [reason]);
  assert.deepEqual(f.written, []);
  assert.equal(f.pressed(), 0);
});

test('a device without a clipboard is sent the key, and the reason is said once', async () => {
  const reason = 'Tether cannot reach the clipboard of a watchOS simulator.';
  const f = fixture({ answer: async () => ({ copied: false, pressed: false, reason }) });
  assert.equal(f.take(), true);
  await settled();
  assert.equal(f.pressed(), 1);
  assert.deepEqual(f.said, [`Copying stays on the device. ${reason}`]);
  // From then on the key goes to the device as any other, without asking the host.
  assert.equal(f.take(), false);
  assert.equal(f.calls(), 1);
  assert.equal(f.said.length, 1);
  f.copier.reset();
  assert.equal(f.take(), true);
});

test('a host without the tool is sent the key, and the page says why once', () => {
  const f = fixture({ offered: false });
  assert.equal(f.take(), false);
  assert.equal(f.take(true), false);
  assert.equal(f.calls(), 0);
  assert.equal(f.said.length, 1);
  assert.match(f.said[0]!, /too old/);

  // Before the host has listed its tools nothing is known, and nothing is said.
  const early = fixture({ offered: null });
  assert.equal(early.take(), false);
  assert.deepEqual(early.said, []);
});

test('an answer that takes more than five seconds is given up on', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const f = fixture({ answer: () => new Promise(() => {}) });
  f.take();
  t.mock.timers.tick(4999);
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(f.said, []);
  t.mock.timers.tick(1);
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(f.said, ['The device is taking too long to copy. Nothing was put on your clipboard.']);
  assert.deepEqual(f.written, []);
});

test('a call that fails is said in its own words', async () => {
  const f = fixture({ answer: async () => { throw new Error('The device is not booted.'); } });
  f.take();
  await settled();
  assert.deepEqual(f.said, ['The device is not booted.']);
  assert.equal(f.pressed(), 0);
});

test('while a copy is on its way, pending gives the text it puts on the clipboard', async () => {
  let arrive: (answer: CopyAnswer) => void;
  const f = fixture({ answer: () => new Promise((resolve) => { arrive = resolve; }) });
  assert.equal(f.copier.pending(), null);
  f.take();
  const pending = f.copier.pending();
  assert.ok(pending);
  arrive!({ copied: true, text: 'new text' });
  assert.equal(await pending.text, 'new text');
  await settled();
  assert.equal(f.copier.pending(), null);
});

test('a copy that puts nothing on the clipboard gives a waiting paste nothing', async () => {
  for (const options of [
    { answer: async () => ({ copied: false as const, pressed: true, reason: 'Nothing is selected.' }) },
    { browser: 'refuses' as const },
    { secure: false },
  ]) {
    const f = fixture(options);
    f.take();
    assert.equal(await f.copier.pending()?.text, null);
  }
});

test('a reconnect discards late clipboard replies and fallback shortcuts from the previous host', async () => {
  for (const reply of [
    { copied: true as const, text: 'old selection' },
    { copied: false as const, pressed: false, reason: 'Unavailable' },
  ]) {
    let arrive: (answer: CopyAnswer) => void;
    const client = fixture({ answer: () => new Promise(resolve => { arrive = resolve; }) });
    client.take(true);
    const old = client.copier.pending();
    client.copier.reset();
    assert.equal(client.copier.pending(), null);
    const finishOld = arrive!;
    client.take();
    const next = client.copier.pending();
    finishOld(reply);
    assert.equal(await old?.text, null);
    assert.equal(client.copier.pending(), next);
    assert.deepEqual(client.written, []);
    assert.deepEqual(client.said, []);
    assert.equal(client.pressed(), 0);
    arrive!({ copied: true, text: 'new selection' });
    assert.equal(await next?.text, 'new selection');
    assert.deepEqual(client.written, ['new selection']);
  }
});

test('a new hold cannot receive clipboard text or a cut fallback from the previous one', async () => {
  for (const browser of ['safari', 'textOnly', 'noPromise'] as const) {
    let control: string | null = null;
    let finish: (reply: CopyAnswer) => void;
    const f = fixture({ browser, controlKey: () => control, answer: () => new Promise(resolve => { finish = resolve; }) });
    assert.equal(f.take(), false);
    assert.equal(f.calls(), 0);
    control = 'first';
    for (const reply of [
      { copied: true as const, text: 'old selection' },
      { copied: false as const, pressed: false, reason: 'Unavailable' },
    ]) {
      assert.equal(f.take(true), true);
      const pending = f.copier.pending();
      assert.ok(pending?.current());
      control += '-next';
      assert.equal(pending.current(), false);
      finish!(reply);
      assert.equal(await pending.text, null);
      assert.deepEqual(f.written, []);
      assert.deepEqual(f.said, []);
      assert.equal(f.pressed(), 0);
    }
    assert.equal(f.take(), true);
    const next = f.copier.pending();
    finish!({ copied: true, text: 'new selection' });
    assert.equal(await next?.text, 'new selection');
    assert.deepEqual(f.written, ['new selection']);
  }
});

test('a waiting paste is given up on with the copy', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const f = fixture({ answer: () => new Promise(() => {}), timeoutMs: 5000 });
  f.take();
  const pending = f.copier.pending();
  t.mock.timers.tick(5000);
  assert.equal(await pending?.text, null);
});

const reply = (text: string, isError = false): RemoteResult =>
  ({ type: 'tool', text, isError, truncated: false });

/** A clipboard held in memory, or one that refuses as a browser does without permission. */
function clipboard(initial: string, refuses = false): TextClipboard & { text: string } {
  return {
    text: initial,
    async readText() {
      if (refuses) throw new DOMException('Read permission denied.', 'NotAllowedError');
      return this.text;
    },
    async writeText(value: string) {
      if (refuses) throw new DOMException('Write permission denied.', 'NotAllowedError');
      this.text = value;
    },
  };
}

test('the items are offered only when the host lists their tools', () => {
  assert.equal(canSendClipboard(new Set(['paste_text'])), true);
  assert.equal(canGetClipboard(new Set(['paste_text'])), false);
  assert.equal(canGetClipboard(new Set(['get_pasteboard'])), true);
  assert.equal(canSendClipboard(new Set()), false);
});

test('sending puts the text on the pasteboard without pasting it', () => {
  assert.deepEqual(sendClipboardArguments('Xin chào 👋'), { text: 'Xin chào 👋', insert: false });
});

test('the reply of get_pasteboard gives its text, or null when it holds none', () => {
  assert.equal(pasteboardTextFrom(reply('{"text":"line one\\nline two"}')), 'line one\nline two');
  assert.equal(pasteboardTextFrom(reply('{"text":null}')), null);
  assert.equal(pasteboardTextFrom(reply('{"text":""}')), null);
  assert.throws(() => pasteboardTextFrom(reply('Declined.', true)), /Declined/);
});

test('the browser clipboard is read and written, and a refusal is reported, not thrown', async () => {
  const allowed = clipboard('from the browser');
  assert.deepEqual(await readClipboard(allowed), { text: 'from the browser' });
  assert.equal(await writeClipboard(allowed, 'from the device'), true);
  assert.equal(allowed.text, 'from the device');

  const refused = clipboard('kept', true);
  assert.deepEqual(await readClipboard(refused), { refused: true });
  assert.equal(await writeClipboard(refused, 'from the device'), false);
  assert.equal(refused.text, 'kept');

  assert.deepEqual(await readClipboard(null), { refused: true });
  assert.equal(await writeClipboard(null, 'anything'), false);
});

test('the notices name the device', () => {
  assert.equal(clipboardNotice.sent('Test iPhone'), 'Sent the clipboard to Test iPhone.');
  assert.equal(clipboardNotice.nothingToGet('Test iPhone'), 'Test iPhone’s pasteboard holds no text.');
});

test('a late clipboard write or refusal cannot reopen a sheet or report success after switching', async () => {
  for (const permitted of [true, false]) {
    const started = Promise.withResolvers<void>();
    const finish = Promise.withResolvers<void>();
    let current = true;
    const events: unknown[] = [];
    const controls = toolbarClipboard({
      current: () => current,
      name: 'Phone',
      call: async () => ({ type: 'tool', text: '{"text":"from phone"}', images: [], isError: false, truncated: false }),
      clipboard: () => ({
        readText: async () => '',
        writeText: async text => {
          events.push(text);
          started.resolve();
          await finish.promise;
          if (!permitted) throw new Error('Permission denied');
        },
      }),
      show: sheet => events.push(sheet),
      say: message => events.push(message),
    });
    const pending = controls.get();
    await started.promise;
    current = false;
    finish.resolve();
    await pending;
    assert.deepEqual(events, ['from phone'], 'the original write was already dispatched');
  }
});
