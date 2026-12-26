// Checks the demo build's 3D iPhone Duo under Node: the file of shells recorded from a real host
// (Web/src/demo/shells/duo.bin) and its reader, the PNG the demo hands the page, the host's hinge
// spring and framing as the demo repeats them, and the demo host answering the page's model
// messages: nothing until the shells are loaded (the page keeps its 2D frame), then shells as a
// host sends them, moving with each fold, going on when the page replaces its stream, with reduced
// motion, after a pause, and refusals.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { DemoHost, type DuoShells } from '../../Web/src/demo/host.ts';
import { DuoShellAnimator, HingeSpring, displayFor, placement, type ShellLibrary } from '../../Web/src/demo/duoShells.ts';
import { encodePng } from '../../Web/src/demo/png.ts';
import { parseShellPack, type ShellPack } from '../../Web/src/demo/shellPack.ts';
import { DUO_ID } from '../../Web/src/demo/screens.ts';
import { decodeShellPng } from '../../Web/src/lib/shellPng.ts';

const here = dirname(fileURLToPath(import.meta.url));
const packBytes = new Uint8Array(readFileSync(join(here, '../../Web/src/demo/shells/duo.bin')));
const pack: ShellPack = await parseShellPack(packBytes);

/** The recorded shells with a stand-in for their PNG (Node has no canvas): the frame's number. */
const library: ShellLibrary = { pack, png: (frame) => new Uint8Array([frame & 0xff, frame >> 8]) };
const shells: DuoShells = { library, animate: (options) => new DuoShellAnimator({ ...options, library }) };
const frameOf = (event: { shellPng: Uint8Array }) => event.shellPng[0] | (event.shellPng[1] << 8);

const fakeRender = async () => new Uint8Array([0xff, 0xd8, 0xff, 0xd9]);
const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Event = any;

function makeHost(options: { shells?: () => Promise<DuoShells>; transitions?: boolean } = {}): DemoHost {
  return new DemoHost({
    render: fakeRender, screenshot: fakeRender, agent: false, transitions: options.transitions ?? true,
    shells: 'shells' in options ? options.shells : async () => shells,
  });
}

/** A page connected to the host, its Duo stream started and its first frame and posture in. */
async function openDuo(host: DemoHost) {
  const events: Event[] = [];
  const session = host.connect((event) => events.push(event));
  let nextRequest = 1;
  const send = (message: Record<string, unknown>) => session.handle(message as { type: string });
  const start = (maxLongSide: number): number => {
    const requestId = nextRequest++;
    send({ type: 'startStream', requestId, deviceId: DUO_ID, maxFps: 60, maxLongSide, codecs: ['mjpeg'] });
    return events.find((event) => event.type === 'reply' && event.requestId === requestId).result.info.streamId;
  };
  let streamId = start(1200);
  await until(() => events.some((event) => event.type === 'postureChanged'));
  const models = () => events.filter((event) => event.type === 'foldableModelFrame');
  const configure = (view = { width: 888, height: 790 }, enabled = true) => {
    send({ type: 'configureFoldableModel', streamId, enabled, viewWidth: view.width, viewHeight: view.height, pixelsPerPoint: 2, appearance: 'dark' });
  };
  return {
    events, models, send, configure,
    get streamId() { return streamId; },
    fold(posture: 'closed' | 'halfOpen' | 'open') {
      send({ type: 'setPosture', requestId: nextRequest++, deviceId: DUO_ID, target: { type: 'posture', posture } });
    },
    /** Acknowledges every shell of the page's stream, as the page does once it has decoded one. */
    ackAll() {
      for (const model of models()) if (model.streamId === streamId) send({ type: 'foldableModelAck', streamId, sequence: model.sequence });
    },
    /**
     * Replaces the stream as the page does when its stage needs a sharper picture: it starts a
     * new one, takes it when the reply comes, asks for its model as it lays the stage out again
     * and stops the old one, all in the one task.
     */
    replace(maxLongSide = 1500) {
      const old = streamId;
      streamId = start(maxLongSide);
      configure();
      send({ type: 'stopStream', streamId: old });
    },
    /** The page shows another device, then the Duo again: a new stream, its model asked for once its posture is in. */
    async reopen() {
      send({ type: 'stopStream', streamId });
      const postures = events.filter((event) => event.type === 'postureChanged').length;
      streamId = start(1200);
      await until(() => events.filter((event) => event.type === 'postureChanged').length > postures);
    },
    close() { session.close(); },
  };
}

async function until(test: () => boolean, timeout = 6000): Promise<void> {
  for (const started = Date.now(); !test(); await wait(5)) {
    if (Date.now() - started > timeout) throw new Error('timed out');
  }
}

// MARK: The recorded shells

test('the recorded shells cover both displays at rest, and the turns from one to the other', () => {
  assert.deepEqual(pack.view, { width: 888, height: 790 });
  const angles = (display: 'cover' | 'inner') => pack.tables[display].map((entry) => entry.angle);
  for (const angle of [0, 20, 38]) assert.ok(angles('cover').includes(angle), `cover at ${angle}°`);
  for (const angle of [22, 130, 180]) assert.ok(angles('inner').includes(angle), `inner at ${angle}°`);
  for (const display of ['cover', 'inner'] as const) {
    for (const { angle, frame } of pack.tables[display]) {
      assert.equal(pack.frames[frame].display, display);
      assert.ok(Math.abs(pack.frames[frame].hingeAngle - angle) < 0.5, `the shell at ${angle}° is the one recorded there`);
    }
  }
  const names = pack.turns.map((turn) => turn.name);
  for (const name of ['closed-open', 'closed-halfOpen', 'open-closed', 'halfOpen-closed']) assert.ok(names.includes(name), name);
  for (const turn of pack.turns) {
    assert.ok(turn.frames.length > 10, `${turn.name} has its shells`);
    const times = turn.frames.map((frame) => frame.atMs);
    assert.deepEqual(times, [...times].sort((a, b) => a - b), `${turn.name} in order`);
    const last = pack.frames[turn.frames.at(-1)!.frame];
    assert.equal(last.display, turn.to, `${turn.name} ends on the ${turn.to} display`);
    assert.ok(turn.frames.at(-1)!.zoom > 0.9, `${turn.name} ends with the framing almost there`);
  }
});

test('each recorded shell has a WebP picture and a whole mesh, and nothing of the machine it came from', () => {
  for (const [index, frame] of pack.frames.entries()) {
    const image = pack.image(index);
    assert.equal(new TextDecoder().decode(image.subarray(0, 4)), 'RIFF');
    assert.equal(new TextDecoder().decode(image.subarray(8, 12)), 'WEBP');
    const mesh = frame.screen!;
    assert.ok(mesh, 'a shell has its screen');
    assert.equal(mesh.points.length, mesh.xs.length * mesh.ys.length * 2);
    assert.equal(mesh.depths.length, mesh.xs.length * mesh.ys.length);
    assert.deepEqual([mesh.displayWidth, mesh.displayHeight], frame.display === 'cover' ? [466, 678] : [669, 951]);
    assert.ok(frame.shellWidth > 100 && frame.shellHeight > 100);
    assert.ok(frame.buttons.length > 0, 'its buttons are where they are drawn');
  }
  // The header holds places and angles only: no identifier, path or name of a device or person.
  const text = new TextDecoder('latin1').decode(packBytes);
  assert.doesNotMatch(text, /[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}/i);
  assert.doesNotMatch(text, /\/Users\/|\/private\/|TetherTest/);
});

test('a file that is not one of recorded shells is refused', async () => {
  await assert.rejects(parseShellPack(new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9])), /not a file of recorded shells/);
});

test('the shell PNG the demo writes is the kind the page decodes, pixels and transparency intact', async () => {
  const width = 3;
  const height = 2;
  const rgba = new Uint8Array([
    255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0,
    10, 20, 30, 255, 200, 100, 50, 255, 255, 255, 255, 64,
  ]);
  const decoded = await decodeShellPng(await encodePng(width, height, rgba));
  assert.deepEqual([decoded.width, decoded.height], [width, height]);
  // The page premultiplies as it decodes.
  const premultiplied = Array.from(rgba, (value, index) => (index % 4 === 3 ? value : Math.round((value * rgba[index - (index % 4) + 3]) / 255)));
  assert.deepEqual(Array.from(decoded.pixels).map((value, index) => Math.abs(value - premultiplied[index]) <= 1), new Array(rgba.length).fill(true));
});

// MARK: The host's motion, repeated

test('the hinge moves as the host moves it, so the recorded turns and the tables meet', () => {
  // The recorded turn from closed to flat open: the spring from its first angle to 180° goes
  // through the angles the host drew, step for step.
  const turn = pack.turns.find((each) => each.name === 'closed-open')!;
  const spring = new HingeSpring(0);
  spring.target = 180;
  let step = 0;
  for (const { frame, atMs } of turn.frames) {
    const wanted = Math.round(atMs / (1000 / 60)) + 1;
    while (step < wanted) {
      spring.step();
      step += 1;
    }
    assert.ok(Math.abs(spring.value - pack.frames[frame].hingeAngle) < 4, `at ${atMs} ms: ${spring.value} against ${pack.frames[frame].hingeAngle}`);
  }
  while (!spring.settled) spring.step();
  assert.equal(spring.value, 180);
});

test('the Duo uses its inner display from 40° and its cover display from 20°, between them the one it had', () => {
  assert.equal(displayFor(40, 'cover'), 'inner');
  assert.equal(displayFor(30, 'cover'), 'cover');
  assert.equal(displayFor(30, 'inner'), 'inner');
  assert.equal(displayFor(20, 'inner'), 'cover');
});

test('a shell recorded for one stage is placed in another as the host frames it', () => {
  const same = placement(pack.view, pack.view, 'inner');
  assert.ok(Math.abs(same.ratio - 1) < 1e-9 && same.fromX === same.toX && same.fromY === same.toY);
  // Half the stage: the body on its side fills the width less the host's 16-point margins, about
  // the middle (the inner display is in the middle of its body).
  const half = placement(pack.view, { width: 444, height: 395 }, 'inner');
  assert.ok(Math.abs(half.ratio - (444 - 32) / (888 - 32)) < 1e-9, String(half.ratio));
  assert.deepEqual([half.toX, half.toY], [222, 197.5]);
  // A narrow stage limits the inner display (on its side) more than the cover display.
  const narrowInner = placement(pack.view, { width: 390, height: 258 }, 'inner').ratio;
  const narrowCover = placement(pack.view, { width: 390, height: 258 }, 'cover').ratio;
  assert.notEqual(narrowInner, narrowCover);
  // Halfway through a turn, halfway between the two framings.
  const middle = placement(pack.view, { width: 390, height: 258 }, 'inner', 'cover', 0.5).ratio;
  assert.ok(middle > Math.min(narrowInner, narrowCover) && middle < Math.max(narrowInner, narrowCover));
});

// MARK: The demo host

test('until the recorded shells are loaded the page gets no model, and keeps its 2D frame', async () => {
  let loaded: ((value: DuoShells) => void) | null = null;
  const host = makeHost({ shells: () => new Promise((resolve) => { loaded = resolve; }) });
  const page = await openDuo(host);
  page.configure();
  await until(() => loaded !== null);
  await wait(200);
  assert.equal(page.models().length, 0);
  assert.equal(page.events.some((event) => event.type === 'foldableModelUnavailable'), false, 'not refused: it comes later');
  loaded!(shells);
  await until(() => page.models().length > 0);
  const [first] = page.models();
  assert.equal(first.streamId, page.streamId);
  assert.equal(first.settled, true);
  assert.equal(first.activeDisplay, 'inner', 'the demo opens on the Duo flat open');
  assert.equal(first.hingeAngle, 180);
  assert.equal(frameOf(first), pack.tables.inner.find((entry) => entry.angle === 180)!.frame);
  assert.deepEqual([first.viewWidth, first.viewHeight], [888, 790]);
  assert.ok(first.screen && first.buttons.length > 0 && typeof first.presentationUs === 'number');
  page.close();
});

test('the recorded shells start to load only after the Duo\'s first picture went to the page', async () => {
  let loadedAt = 0;
  let pictureAt = 0;
  const host = new DemoHost({
    render: async () => { await wait(400); return new Uint8Array([0xff, 0xd8, 0xff, 0xd9]); },
    screenshot: fakeRender, agent: false, transitions: true,
    shells: async () => { loadedAt = Date.now(); return shells; },
  });
  const events: Event[] = [];
  const session = host.connect((event) => {
    if ((event as Event).type === 'videoFrame' && !pictureAt) pictureAt = Date.now();
    events.push(event);
  });
  session.handle({ type: 'startStream', requestId: 1, deviceId: DUO_ID, maxFps: 60, maxLongSide: 1200, codecs: ['mjpeg'] } as { type: string });
  const streamId = events.find((event) => event.type === 'reply').result.info.streamId;
  session.handle({ type: 'configureFoldableModel', streamId, enabled: true, viewWidth: 888, viewHeight: 790, pixelsPerPoint: 2, appearance: 'light' } as { type: string });
  await until(() => events.some((event) => event.type === 'foldableModelFrame'));
  assert.ok(pictureAt > 0 && loadedAt >= pictureAt + 250, `loaded ${loadedAt - pictureAt} ms after the first picture`);
  session.close();
});

test('a fold asked for while the model loads waits for it, and plays the turn in 3D', async () => {
  let loaded: ((value: DuoShells) => void) | null = null;
  const host = makeHost({ shells: () => new Promise((resolve) => { loaded = resolve; }) });
  const page = await openDuo(host);
  page.configure();
  page.fold('closed');
  // The fold hurries the shells along, and nothing moves until they are in.
  await until(() => loaded !== null, 1000);
  await wait(150);
  assert.equal(page.models().length, 0);
  const angles = page.events.filter((event) => event.type === 'postureChanged').map((event) => event.hingeAngle);
  assert.ok(angles.every((angle) => angle === 180), `the hinge stayed open: ${angles.join(', ')}`);
  loaded!(shells);
  await until(() => page.models().some((model) => model.settled && model.activeDisplay === 'cover' && model.hingeAngle === 0), 5000);
  const turns = page.models().filter((model) => !model.settled && model.hingeAngle > 20 && model.hingeAngle < 40);
  assert.ok(turns.length > 3, `${turns.length} shells of the turn`);
  page.close();
});

test('a fold waits for a model that does not come only so long, and then plays in 2D', async (t) => {
  const host = makeHost({ shells: () => new Promise(() => {}) });
  const page = await openDuo(host);
  page.configure();
  t.mock.timers.enable({ apis: ['setTimeout'] });
  page.fold('closed');
  t.mock.timers.tick(2400);
  for (let turn = 0; turn < 4; turn++) await new Promise((resolve) => setImmediate(resolve));
  assert.equal(host.device(DUO_ID)!.folding, false, 'the fold still waits for the model');
  t.mock.timers.tick(100);
  // The wait is over: the fold itself plays on the real clock.
  t.mock.timers.reset();
  await until(() => page.events.some((event) => event.type === 'postureChanged' && event.posture === 'closed'), 6000);
  const reopened = Date.now();
  page.fold('open');
  await until(() => page.events.some((event) => event.type === 'postureChanged' && event.posture === 'open'), 3000);
  assert.ok(Date.now() - reopened < 1500, 'the next fold does not wait again');
  page.close();
});

test('the recorded shells load once, for every page that asks', async () => {
  let loads = 0;
  const host = makeHost({ shells: async () => { loads += 1; return shells; } });
  const one = await openDuo(host);
  const two = await openDuo(host);
  one.configure();
  two.configure();
  await until(() => one.models().length > 0 && two.models().length > 0);
  assert.equal(loads, 1);
  one.close();
  two.close();
});

test('closing the Duo plays the turn to the cover display, then comes to rest closed', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const before = page.models().length;
  page.fold('closed');
  const timer = setInterval(() => page.ackAll(), 10);
  try {
    await until(() => page.models().at(-1)?.settled && page.models().length > before + 1, 4000);
  } finally {
    clearInterval(timer);
  }
  const motion = page.models().slice(before);
  assert.ok(motion.length > 20, `a shell each step (${motion.length})`);
  const turn = pack.turns.find((each) => each.name === 'open-closed')!;
  // The turn's shells play by the time they came from the host, one a step, in their order (a
  // shell may show for two steps when the host took longer over the next).
  const turnFrames = turn.frames.map((frame) => frame.frame);
  const played = motion.map(frameOf).filter((frame) => turnFrames.includes(frame));
  assert.equal(played[0], turnFrames[0], 'the turn starts at its start');
  assert.ok(played.length >= turnFrames.length * 0.6, `most of the turn plays (${played.length} of ${turnFrames.length})`);
  for (let index = 1; index < played.length; index += 1) {
    assert.ok(turnFrames.indexOf(played[index]) >= turnFrames.indexOf(played[index - 1]), 'in the order recorded');
  }
  assert.ok(motion.some((event) => event.outgoing), 'the display it leaves is drawn as the body turns');
  assert.equal(motion.at(-1).activeDisplay, 'cover');
  assert.equal(motion.at(-1).hingeAngle, 0);
  assert.equal(motion.filter((event) => event.settled).length, 1, 'only the last shell is at rest');
  const sequences = motion.map((event) => event.sequence);
  assert.deepEqual(sequences, sequences.map((_, index) => sequences[0] + index));
  const times = motion.map((event) => event.presentationUs);
  for (let index = 1; index < times.length - 1; index += 1) {
    assert.ok(times[index] - times[index - 1] >= 16_000, 'moving shells are a step of the host clock apart');
  }
  page.close();
});

test('with the model, the Duo switches display as a fold begins, so the turning body has its picture', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const timer = setInterval(() => page.ackAll(), 10);
  try {
    const revision = page.events.filter((event) => event.type === 'postureChanged').at(-1).displayRevision;
    const started = Date.now();
    page.fold('closed');
    await until(() => page.events.some((event) => event.type === 'postureChanged' && event.displayRevision > revision));
    const switched = page.events.find((event) => event.type === 'postureChanged' && event.displayRevision > revision);
    assert.ok(Date.now() - started < 250, `switched ${Date.now() - started} ms after the fold began`);
    assert.ok(switched.hingeAngle > 120, `while the hinge is still open (${switched.hingeAngle}°)`);
    // It stays on the cover display through the rest of the fold, past the inner display's angles.
    await until(() => page.models().at(-1)?.settled && page.models().at(-1).activeDisplay === 'cover');
    await until(() => lastAngle(page.events) === 0);
    const after = page.events.filter((event) => event.type === 'postureChanged' && event.displayRevision > revision);
    assert.equal(new Set(after.map((event) => event.displayRevision)).size, 1, 'one switch');
    assert.equal(after.at(-1).hingeAngle, 0);
  } finally {
    clearInterval(timer);
  }
  page.close();
});

test('without the model the Duo switches display where its hinge passes 20°, as before', async () => {
  const host = makeHost({ shells: undefined });
  const page = await openDuo(host);
  const revision = page.events.filter((event) => event.type === 'postureChanged').at(-1).displayRevision;
  page.fold('closed');
  await until(() => page.events.some((event) => event.type === 'postureChanged' && event.displayRevision > revision));
  const switched = page.events.find((event) => event.type === 'postureChanged' && event.displayRevision > revision);
  assert.ok(switched.hingeAngle <= 20, String(switched.hingeAngle));
  page.close();
});

test('opening the Duo from closed turns the body to its inner display at once', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const timer = setInterval(() => page.ackAll(), 10);
  try {
    page.fold('closed');
    await until(() => page.models().at(-1)?.settled && page.models().at(-1).activeDisplay === 'cover', 4000);
    await until(() => lastAngle(page.events) === 0);
    const before = page.models().length;
    page.fold('halfOpen');
    await until(() => page.models().length > before && page.models().at(-1)?.settled, 4000);
    const motion = page.models().slice(before);
    assert.equal(motion[0].activeDisplay, 'inner');
    assert.equal(motion[0].previewingOpening, true, 'the inner display is shown before the simulator lights it');
    assert.equal(motion.at(-1).hingeAngle, 130);
  } finally {
    clearInterval(timer);
  }
  page.close();
});

/** The first switch of display after `revision`: the posture that came with it. */
function switchAfter(events: Event[], revision: number): Event | undefined {
  return events.find((event) => event.type === 'postureChanged' && event.displayRevision > revision);
}

function lastRevision(events: Event[]): number {
  return events.filter((event) => event.type === 'postureChanged').at(-1).displayRevision;
}

/** The hinge angle of the latest posture: the angle a fold ends on once the host's fold is over. */
function lastAngle(events: Event[]): number {
  return events.filter((event) => event.type === 'postureChanged').at(-1).hingeAngle;
}

test('when the page replaces its stream as the Duo turns, the turn goes on in the new stream', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const timer = setInterval(() => page.ackAll(), 10);
  try {
    const before = page.models().length;
    page.fold('closed');
    // The page's stage, now showing the cover display, asks for a sharper picture mid-turn.
    await wait(250);
    const old = page.streamId;
    page.replace();
    const replacedAt = Date.now();
    await until(() => page.models().some((event) => event.streamId === page.streamId), 2000);
    assert.ok(Date.now() - replacedAt < 150, `the new stream's first shell came ${Date.now() - replacedAt} ms after`);
    await until(() => page.models().at(-1)?.streamId === page.streamId && page.models().at(-1)?.settled, 4000);
    const motion = page.models().slice(before);
    const oldShells = motion.filter((event) => event.streamId === old);
    const newShells = motion.filter((event) => event.streamId === page.streamId);
    assert.equal(newShells[0].settled, false, 'the new stream picks up the turn, not its end');
    const turnFrames = pack.turns.find((each) => each.name === 'open-closed')!.frames.map((frame) => frame.frame);
    const played = [...oldShells, ...newShells].map(frameOf).filter((frame) => turnFrames.includes(frame));
    for (let index = 1; index < played.length; index += 1) {
      assert.ok(turnFrames.indexOf(played[index]) >= turnFrames.indexOf(played[index - 1]), 'the turn goes on where it was');
    }
    assert.ok(newShells.filter((event) => turnFrames.includes(frameOf(event))).length > 5, 'the rest of the turn plays in the new stream');
    const sequences = newShells.map((event) => event.sequence);
    assert.deepEqual(sequences, sequences.map((_, index) => sequences[0] + index), 'with no gap the page would wait on');
    assert.equal(newShells.at(-1).hingeAngle, 0);
  } finally {
    clearInterval(timer);
  }
  page.close();
});

test('the first frame of the other display is drawn while the Duo rests, not while a fold turns it', async () => {
  const renders: Array<{ at: number; width: number; height: number }> = [];
  const host = new DemoHost({
    render: async (_view, _orientation, width, height) => {
      renders.push({ at: Date.now(), width, height });
      return new Uint8Array([0xff, 0xd8, 0xff, 0xd9]);
    },
    screenshot: fakeRender, agent: false, transitions: true, shells: async () => shells,
  });
  const page = await openDuo(host);
  const innerFrame = page.events.find((event) => event.type === 'reply' && event.result?.info).result.info;
  const innerSize = `${innerFrame.width}x${innerFrame.height}`;
  await until(() => renders.some((each) => `${each.width}x${each.height}` !== innerSize), 3000);
  const coverSize = renders.map((each) => `${each.width}x${each.height}`).find((size) => size !== innerSize);
  // The drawing ahead has begun: let the clock move on, so it is not counted as drawn after the fold.
  await wait(20);
  const foldedAt = Date.now();
  const formats = page.events.filter((event) => event.type === 'streamFormat').length;
  page.fold('closed');
  await until(() => page.events.filter((event) => event.type === 'streamFormat').length > formats, 3000);
  const switched = page.events.findLastIndex((event) => event.type === 'streamFormat');
  await until(() => page.events.slice(switched).some((event) => event.type === 'videoFrame'), 3000);
  assert.deepEqual(renders.filter((each) => each.at >= foldedAt && `${each.width}x${each.height}` === coverSize), [],
    'the first frame of the cover display was drawn ahead');
  page.close();
});

test('a turn goes on in the new stream when the page stops the old one before asking for its model', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const timer = setInterval(() => page.ackAll(), 10);
  try {
    const before = page.models().length;
    page.fold('closed');
    await wait(250);
    // The page takes the new stream and stops the old one, and asks for the model a moment later.
    await page.reopen();
    await wait(30);
    page.configure();
    const askedAt = Date.now();
    await until(() => page.models().some((event) => event.streamId === page.streamId), 2000);
    assert.ok(Date.now() - askedAt < 150, `the new stream's first shell came ${Date.now() - askedAt} ms after`);
    const newShells = () => page.models().slice(before).filter((event) => event.streamId === page.streamId);
    assert.equal(newShells()[0].settled, false, 'the new stream picks up the turn, not its end');
    await until(() => page.models().at(-1)?.streamId === page.streamId && page.models().at(-1)?.settled, 4000);
    const turnFrames = pack.turns.find((each) => each.name === 'open-closed')!.frames.map((frame) => frame.frame);
    assert.ok(newShells().filter((event) => turnFrames.includes(frameOf(event))).length > 5, 'the rest of the turn plays in the new stream');
    assert.equal(newShells().at(-1).hingeAngle, 0);
  } finally {
    clearInterval(timer);
  }
  page.close();
});

test('the first fold after the page replaced its stream plays in 3D, as every other', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const timer = setInterval(() => page.ackAll(), 10);
  try {
    page.fold('closed');
    await until(() => page.models().at(-1)?.settled && page.models().at(-1).activeDisplay === 'cover', 4000);
    // The page takes a sharper stream for the cover display just as the visitor opens the Duo.
    const revision = lastRevision(page.events);
    const before = page.models().length;
    page.replace();
    page.fold('open');
    await until(() => switchAfter(page.events, revision) !== undefined);
    const switched = switchAfter(page.events, revision);
    assert.ok(switched.hingeAngle < 20, `the display switched as the fold began (${switched.hingeAngle}°), not where the 2D Duo switches`);
    await until(() => page.models().at(-1)?.settled && page.models().at(-1).hingeAngle === 180, 4000);
    const motion = page.models().slice(before).filter((event) => event.streamId === page.streamId);
    const opening = motion.findIndex((event) => !event.settled);
    assert.ok(opening >= 0 && opening <= 1, 'the new stream turns the body from the start');
    assert.equal(motion[opening].activeDisplay, 'inner');
    assert.equal(motion[opening].previewingOpening, true);
    const turnFrames = pack.turns.find((each) => each.name === 'closed-open')!.frames.map((frame) => frame.frame);
    assert.ok(motion.filter((event) => turnFrames.includes(frameOf(event))).length > 20, 'the recorded turn plays');
  } finally {
    clearInterval(timer);
  }
  page.close();
});

test('after showing another device and the Duo again, its first fold plays in 3D', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const timer = setInterval(() => page.ackAll(), 10);
  try {
    await page.reopen();
    // The page asks for the model as the posture comes in, and the visitor closes the Duo.
    const revision = lastRevision(page.events);
    page.configure();
    page.fold('closed');
    await until(() => switchAfter(page.events, revision) !== undefined);
    assert.ok(switchAfter(page.events, revision).hingeAngle > 120, 'the display switched as the fold began');
    await until(() => page.models().at(-1)?.settled && page.models().at(-1).hingeAngle === 0, 4000);
    const motion = page.models().filter((event) => event.streamId === page.streamId);
    assert.ok(motion.filter((event) => !event.settled).length > 20, 'the turn plays');
  } finally {
    clearInterval(timer);
  }
  page.close();
});

test('the host holds shells back when the page has not acknowledged six', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  page.ackAll();
  const before = page.models().length;
  page.fold('closed');
  await wait(200);
  assert.equal(page.models().length - before, 6, 'no more than six on the way');
  // After a stall the motion goes on, so the shell at rest still comes.
  await until(() => page.models().at(-1)?.settled && page.models().length > before + 6, 4000);
  page.close();
});

test('with reduced motion a fold shows its end at once', async () => {
  const host = makeHost({ transitions: false });
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const before = page.models().length;
  page.fold('closed');
  await wait(100);
  const after = page.models().slice(before);
  assert.equal(after.length, 1);
  assert.equal(after[0].settled, true);
  assert.equal(after[0].activeDisplay, 'cover');
  assert.equal(after[0].hingeAngle, 0);
  page.close();
});

test('a model asked for while the Duo folds starts once it is at rest, without a jump', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.fold('closed');
  page.configure();
  await until(() => page.models().length > 0, 4000);
  const first = page.models()[0];
  assert.equal(first.settled, true);
  assert.equal(first.activeDisplay, 'cover');
  assert.equal(first.hingeAngle, 0);
  page.close();
});

test('a new stage size places the shell again, and turning the model off stops it', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  const first = page.models()[0];
  page.configure({ width: 444, height: 395 });
  const resized = page.models().at(-1);
  assert.deepEqual([resized.viewWidth, resized.viewHeight], [444, 395]);
  const ratio = placement(pack.view, { width: 444, height: 395 }, 'inner').ratio;
  assert.ok(Math.abs(resized.shellWidth - first.shellWidth * ratio) < 0.01, `${resized.shellWidth} against ${first.shellWidth}`);
  page.configure(undefined, false);
  const count = page.models().length;
  page.fold('closed');
  await wait(300);
  assert.equal(page.models().length, count, 'no shells once the page turned the model off');
  page.close();
});

test('while the demo is stopped no shells go out, and on its return the page gets the Duo as it is', async () => {
  const host = makeHost();
  const page = await openDuo(host);
  page.configure();
  await until(() => page.models().length > 0);
  host.setRunning(false);
  const count = page.models().length;
  page.fold('closed');
  await wait(300);
  assert.equal(page.models().length, count);
  host.setRunning(true);
  await until(() => page.models().length > count);
  const last = page.models().at(-1);
  assert.equal(last.settled, true);
  assert.equal(last.activeDisplay, 'cover');
  page.close();
});

test('when the recorded shells fail to load, the page is told to draw the Duo in 2D', async () => {
  const failing = makeHost({ shells: async () => { throw new Error('no network'); } });
  const page = await openDuo(failing);
  const warn = console.warn;
  console.warn = () => {};
  try {
    page.configure();
    await until(() => page.events.some((event) => event.type === 'foldableModelUnavailable'));
  } finally {
    console.warn = warn;
  }
  assert.equal(page.models().length, 0);
  page.close();
});
