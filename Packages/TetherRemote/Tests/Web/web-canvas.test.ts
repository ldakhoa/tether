import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  ARRANGE_GAP, ARRANGE_SCALE, FirstShapes, CANVAS_LIMIT, CANVAS_SEED_LIMIT, CANVAS_STORAGE_KEY, MAX_LONG_SIDE, MAX_ZOOM, MIN_LONG_SIDE, MIN_ZOOM,
  addCandidates, addRefusal, arrange, bodyPoints, canvasSeedPlan, canvasSubtitle, canvasWaitingForSessions, fitViewport, hitTest,
  initialMembers, keepListed, memberBox, parseCanvasState, placeNew, readCanvasState, removeMember,
  resizeFromCorner, revealBox, saveCanvasState, selectionAfterRemoval, selectionOnEntering, sidebarChoice,
  stepSelection, toCanvas, toView, zoomAbout,
} from '../../Web/src/lib/canvas.ts';
import { SessionBook } from '../../Web/src/lib/sessions.ts';
import type { CanvasMember } from '../../Web/src/lib/canvas.ts';
import type { Device } from '../../Web/src/types.ts';

function device(name: string, state: Device['state'] = 'booted', fields: Partial<Device> = {}): Device {
  return {
    id: `test-${name.toLowerCase().replace(/\s+/g, '-')}`, name, kind: 'simulator', platform: 'ios',
    state, canBoot: true, ...fields,
  } as Device;
}

const member = (id: string, x = 0, y = 0, scale = ARRANGE_SCALE): CanvasMember => ({ id, x, y, scale });
const close = (actual: number, expected: number) => assert.ok(Math.abs(actual - expected) < 1e-9, `${actual} ≠ ${expected}`);

test('Arrange puts devices in one row centred on a common line, with even gaps and physical proportions', () => {
  const members = arrange([
    { id: 'phone', body: { width: 400, height: 860 } },
    { id: 'watch', body: { width: 220, height: 260 } },
    { id: 'tablet', body: { width: 1100, height: 1500 } },
  ]);
  assert.deepEqual(members.map((entry) => entry.id), ['phone', 'watch', 'tablet']);
  for (const entry of members) {
    assert.equal(entry.y, 0);
    assert.equal(entry.scale, ARRANGE_SCALE);
  }
  const boxes = members.map((entry, index) => memberBox(entry, [
    { width: 400, height: 860 }, { width: 220, height: 260 }, { width: 1100, height: 1500 },
  ][index]));
  close(boxes[1].x - (boxes[0].x + boxes[0].width), ARRANGE_GAP);
  close(boxes[2].x - (boxes[1].x + boxes[1].width), ARRANGE_GAP);
  close(boxes[0].x + boxes[2].x + boxes[2].width, 0);
});

test('Devices the canvas laid out before their shapes were known are laid out again as each shape arrives, until someone changes the canvas', () => {
  const duo = device('iPhone Duo', 'booted', { model: 'iPhone Duo' } as Partial<Device>);
  const phone = device('iPhone 17');
  // Laid out with a closed Duo's size, the Duo open on its inner display covers the next device.
  const guessed = arrange([{ id: 'duo', body: bodyPoints(duo, null, true) }, { id: 'phone', body: bodyPoints(phone, null, true) }]);
  const open = bodyPoints(duo, { pointWidth: 951, pointHeight: 669, turns: 0, foldable: true }, true);
  const opened = memberBox(guessed[0], open);
  const next = memberBox(guessed[1], bodyPoints(phone, null, true));
  assert.ok(opened.x + opened.width > next.x, 'the open Duo overlaps its neighbour where it was first placed');
  const again = arrange([{ id: 'duo', body: open }, { id: 'phone', body: bodyPoints(phone, null, true) }]);
  close(memberBox(again[1], bodyPoints(phone, null, true)).x - (memberBox(again[0], open).x + memberBox(again[0], open).width), ARRANGE_GAP);

  const shapes = new FirstShapes();
  shapes.arranged(['duo', 'phone']);
  assert.equal(shapes.shaped('duo'), true);
  assert.equal(shapes.shaped('duo'), false, 'only the first shape counts');
  assert.equal(shapes.shaped('elsewhere'), false);
  shapes.touched();
  assert.equal(shapes.shaped('phone'), false, 'after a move the layout is the person\'s');
});

test('A device added to the canvas goes a gap to the right of the furthest device', () => {
  assert.deepEqual(placeNew('a', { width: 400, height: 800 }, []), member('a'));
  const placed = placeNew('b', { width: 400, height: 800 }, [{ x: -100, y: -200, width: 200, height: 400 }]);
  close(placed.x, 100 + ARRANGE_GAP + 100);
  assert.equal(placed.y, 0);
});

test('A closed foldable keeps its square hinge corners, wherever turning it puts them', () => {
  const duo = device('iPhone Duo', 'booted', { model: 'iPhone Duo' } as Partial<Device>);
  const upright = bodyPoints(duo, { pointWidth: 300, pointHeight: 650, turns: 0, foldable: true }, true);
  const turned = bodyPoints(duo, { pointWidth: 300, pointHeight: 650, turns: 1, foldable: true }, true);
  assert.equal(upright.corners.length, 4);
  assert.deepEqual(turned.corners, [upright.corners[3], upright.corners[0], upright.corners[1], upright.corners[2]]);
  assert.equal(Math.max(...upright.corners), upright.radius);
});

test('A device dropped on the canvas is centred where it was dropped, at the size of an arranged one', () => {
  const others = [{ x: -100, y: -200, width: 200, height: 400 }];
  assert.deepEqual(placeNew('b', { width: 400, height: 800 }, others, { x: 640, y: -75 }), member('b', 640, -75));
  assert.deepEqual(placeNew('a', { width: 400, height: 800 }, [], { x: 12, y: 34 }), member('a', 12, 34));
});

test('Resizing from the corner keeps the top-left corner and the proportions, within limits', () => {
  const body = { width: 400, height: 800 };
  const start = member('a', 0, 0, 0.5);
  const box = memberBox(start, body);
  const bigger = resizeFromCorner(start, body, { x: box.x + 400, y: box.y + 100 });
  const grown = memberBox(bigger, body);
  close(grown.x, box.x);
  close(grown.y, box.y);
  close(bigger.scale, 1);
  const tiny = resizeFromCorner(start, body, { x: box.x + 1, y: box.y + 1 });
  close(Math.max(body.width, body.height) * tiny.scale, MIN_LONG_SIDE);
  const huge = resizeFromCorner(start, body, { x: box.x + 1e6, y: box.y });
  close(Math.max(body.width, body.height) * huge.scale, MAX_LONG_SIDE);
});

test('A turned device keeps its centre and its scale', () => {
  const phone = device('Test iPhone');
  const upright = bodyPoints(phone, { pointWidth: 400, pointHeight: 870, turns: 0, foldable: false }, true);
  const turned = bodyPoints(phone, { pointWidth: 400, pointHeight: 870, turns: 1, foldable: false }, true);
  assert.equal(turned.width, upright.height);
  assert.equal(turned.height, upright.width);
  const entry = member('a', 120, -40, 0.4);
  const before = memberBox(entry, upright);
  const after = memberBox(entry, turned);
  close(before.x + before.width / 2, after.x + after.width / 2);
  close(before.y + before.height / 2, after.y + after.height / 2);
});

test('Hit testing finds the device drawn on top', () => {
  const boxes = [
    { id: 'under', box: { x: 0, y: 0, width: 100, height: 100 } },
    { id: 'over', box: { x: 50, y: 50, width: 100, height: 100 } },
  ];
  assert.equal(hitTest(boxes, { x: 75, y: 75 }), 'over');
  assert.equal(hitTest(boxes, { x: 10, y: 10 }), 'under');
  assert.equal(hitTest(boxes, { x: 500, y: 10 }), null);
});

test('Zoom to Fit shows every device, centred, and never zooms past actual size', () => {
  const boxes = [{ x: -1000, y: -400, width: 800, height: 800 }, { x: 200, y: -300, width: 800, height: 600 }];
  const view = { width: 1000, height: 700 };
  const fitted = fitViewport(boxes, view);
  const topLeft = toView(fitted, { x: -1000, y: -400 });
  const bottomRight = toView(fitted, { x: 1000, y: 400 });
  assert.ok(topLeft.x >= 0 && topLeft.y >= 0);
  assert.ok(bottomRight.x <= view.width && bottomRight.y <= view.height);
  close(topLeft.x + bottomRight.x, view.width);
  assert.equal(fitViewport([{ x: 0, y: 0, width: 50, height: 60 }], view).zoom, 1);
  assert.deepEqual(fitViewport([], view), { x: 500, y: 350, zoom: 1 });
});

test('Zooming about a point keeps that point still, within the zoom limits', () => {
  const viewport = { x: 30, y: -20, zoom: 0.8 };
  const pointer = { x: 400, y: 300 };
  const under = toCanvas(viewport, pointer);
  const zoomed = zoomAbout(viewport, 1.7, pointer);
  const after = toView(zoomed, under);
  close(after.x, pointer.x);
  close(after.y, pointer.y);
  assert.equal(zoomAbout(viewport, 1000, pointer).zoom, MAX_ZOOM);
  assert.equal(zoomAbout(viewport, 0.0001, pointer).zoom, MIN_ZOOM);
});

test('Revealing a device moves the view the least, and leaves it alone when the device shows', () => {
  const view = { width: 1000, height: 800 };
  const viewport = { x: 0, y: 0, zoom: 1 };
  const shown = { x: 100, y: 100, width: 200, height: 300 };
  assert.equal(revealBox(viewport, shown, view), viewport);
  const offRight = revealBox(viewport, { x: 1100, y: 100, width: 200, height: 300 }, view);
  assert.equal(offRight.zoom, 1);
  close(toView(offRight, { x: 1300, y: 0 }).x, view.width - 24);
  const tooLarge = revealBox(viewport, { x: 0, y: 0, width: 3000, height: 3000 }, view);
  assert.ok(tooLarge.zoom < 1);
});

test('The canvas takes the running devices when first shown, up to its seed limit', () => {
  const devices = [
    device('Zeta'), device('Alpha'), device('Stopped', 'shutdown'), device('Beta'), device('Gamma'), device('Delta'),
  ];
  const ids = initialMembers(devices);
  assert.equal(ids.length, CANVAS_SEED_LIMIT);
  assert.ok(!ids.includes('test-stopped'));
});

test('A device the host no longer lists drops off, and an unchanged list stays the same list', () => {
  const members = [member('test-a'), member('test-b')];
  assert.equal(keepListed(members, [device('A'), device('B')]), members);
  assert.deepEqual(keepListed(members, [device('B')]).map((entry) => entry.id), ['test-b']);
});

test('Add offers running devices not on the canvas and stopped ones it can start, and says why when full', () => {
  const devices = [
    device('On'), device('Running'), device('Stopped', 'shutdown'), device('Real', 'shutdown', { canBoot: false }),
    device('Gone', 'unavailable'),
  ];
  const candidates = addCandidates(devices, [member('test-on')]);
  assert.deepEqual(candidates.running.map((entry) => entry.id), ['test-running']);
  assert.deepEqual(candidates.startable.map((entry) => entry.id), ['test-stopped']);
  assert.equal(addRefusal([member('a')]), null);
  const full = Array.from({ length: CANVAS_LIMIT }, (_, index) => member(`m${index}`));
  assert.match(addRefusal(full) ?? '', /up to 9 devices/);
});

test('The selection moves with the keyboard, follows removal and settles on entering', () => {
  const members = [member('a'), member('b'), member('c')];
  assert.equal(stepSelection(members, 'c', 1), 'a');
  assert.equal(stepSelection(members, 'a', -1), 'c');
  assert.equal(stepSelection(members, null, 1), 'a');
  assert.equal(stepSelection([], 'a', 1), null);
  assert.equal(selectionAfterRemoval(members, 'b', 'b'), 'c');
  assert.equal(selectionAfterRemoval(members, 'c', 'c'), 'b');
  assert.equal(selectionAfterRemoval(members, 'a', 'b'), 'b');
  assert.equal(selectionAfterRemoval([member('a')], 'a', 'a'), null);
  assert.equal(selectionOnEntering(members, 'b'), 'b');
  assert.equal(selectionOnEntering(members, 'elsewhere'), 'a');
  assert.equal(selectionOnEntering([], 'elsewhere'), 'elsewhere');
  assert.equal(sidebarChoice(members, 'a'), 'select');
  assert.equal(sidebarChoice(members, 'elsewhere'), 'leave');
  assert.deepEqual(removeMember(members, 'b').map((entry) => entry.id), ['a', 'c']);
});

test('Each Mac keeps its own canvas in storage, and anything malformed is left out', () => {
  const values = new Map<string, string>();
  const storage = { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); } };
  saveCanvasState(storage, 'host-a', { members: [member('a', 1, 2, 0.3)], seeded: true });
  assert.ok(values.has(`${CANVAS_STORAGE_KEY}.host-a`));
  assert.deepEqual(readCanvasState(storage, 'host-a'), { members: [member('a', 1, 2, 0.3)], seeded: true });
  assert.deepEqual(readCanvasState(storage, 'host-b'), { members: [], seeded: false });
  assert.deepEqual(parseCanvasState('not json'), { members: [], seeded: false });
  const parsed = parseCanvasState(JSON.stringify({
    seeded: true,
    members: [
      member('a'), member('a', 5), { id: 'b', x: 'left', y: 0, scale: 1 }, { id: 'c', x: 0, y: 0, scale: -1 },
      ...Array.from({ length: CANVAS_LIMIT }, (_, index) => member(`m${index}`)),
    ],
  }));
  assert.deepEqual(
    parsed.members.map((entry) => entry.id),
    ['a', ...Array.from({ length: CANVAS_LIMIT - 1 }, (_, index) => `m${index}`)],
  );
});

test('The title bar says how many devices and which is selected', () => {
  assert.equal(canvasSubtitle(1, null), '1 device');
  assert.equal(canvasSubtitle(4, device('Test Watch')), '4 devices · Test Watch');
});

test('Direct mode preserves automatic first-open Canvas seeding, including legacy hosts without sessions', () => {
  const devices = [
    device('Zeta'), device('Alpha'), device('Stopped', 'shutdown'), device('Beta'), device('Gamma'), device('Delta'),
  ];
  const emptySessions = new SessionBook().getSnapshot();
  for (const protocolVersion of [7, 9, 14]) {
    assert.deepEqual(
      canvasSeedPlan({ devices, sessions: emptySessions, keepsSessions: false, fleetHub: false, protocolVersion }),
      { status: 'ready', ids: initialMembers(devices) },
      `direct mode v${protocolVersion} auto-seeds up to ${CANVAS_SEED_LIMIT} running devices`,
    );
    assert.equal(
      canvasWaitingForSessions({ sessions: emptySessions, keepsSessions: false, fleetHub: false, protocolVersion }),
      false,
      `direct mode v${protocolVersion} never waits for deviceSessions`,
    );
  }
});

test('A managed Mac waits for known permissions and first-seeds only owned or watched running devices', () => {
  const NOW = 1_800_000_000_000;
  const devices = [
    device('Alpha Yours'),
    device('Beta Agent'),
    device('Gamma Free'),
    device('Delta Other'),
    device('Epsilon Waiting Other'),
    device('Zeta Yours Waiting'),
    device('Eta Stopped Yours', 'shutdown'),
  ];
  const unknown = new SessionBook().getSnapshot();

  // Before deviceSessions arrives on a v10+ Fleet-managed Mac: wait, do not claim free devices.
  assert.deepEqual(
    canvasSeedPlan({ devices, sessions: unknown, keepsSessions: false, fleetHub: true, protocolVersion: 14 }),
    { status: 'wait' },
  );
  assert.equal(
    canvasWaitingForSessions({ sessions: unknown, keepsSessions: false, fleetHub: true, protocolVersion: 14 }),
    true,
  );

  // On reconnect to a standalone --device-sessions host (keepsSessions true, book cleared): wait for fresh permissions.
  assert.deepEqual(
    canvasSeedPlan({ devices, sessions: unknown, keepsSessions: true, fleetHub: false, protocolVersion: 14 }),
    { status: 'wait' },
  );
  assert.equal(
    canvasWaitingForSessions({ sessions: unknown, keepsSessions: true, fleetHub: false, protocolVersion: 14 }),
    true,
  );

  // Once permissions arrive: include only booted devices that are already yours (active or waiting) or watched (agent).
  const book = new SessionBook();
  book.apply([
    { deviceId: 'test-alpha-yours', holder: { kind: 'you' }, sinceMs: NOW },
    { deviceId: 'test-beta-agent', holder: { kind: 'agent' }, sinceMs: NOW, takeoverId: 'tok-1' },
    { deviceId: 'test-delta-other', holder: { kind: 'person', name: 'Other team' }, sinceMs: NOW },
    { deviceId: 'test-epsilon-waiting-other', holder: { kind: 'person', name: 'Other team' }, sinceMs: NOW, waitingMsLeft: 60_000, takeoverId: 'tok-2' },
    { deviceId: 'test-zeta-yours-waiting', holder: { kind: 'you' }, sinceMs: NOW, waitingMsLeft: 60_000 },
    { deviceId: 'test-eta-stopped-yours', holder: { kind: 'you' }, sinceMs: NOW },
  ], NOW, 14);
  const known = book.getSnapshot();

  for (const fleetHub of [true, false]) {
    assert.deepEqual(
      canvasSeedPlan({ devices, sessions: known, keepsSessions: true, fleetHub, protocolVersion: 14 }),
      { status: 'ready', ids: [] },
      'legacy streams could acquire the device after a change of holder',
    );
    assert.deepEqual(
      canvasSeedPlan({ devices, sessions: known, keepsSessions: true, fleetHub, protocolVersion: 15 }),
      { status: 'ready', ids: ['test-alpha-yours', 'test-beta-agent', 'test-zeta-yours-waiting'] },
      `managed seed (fleetHub=${fleetHub}) includes only owned/watched running devices`,
    );
    assert.equal(
      canvasWaitingForSessions({ sessions: known, keepsSessions: true, fleetHub, protocolVersion: 14 }),
      false,
    );
  }

  // When all running devices are free or held by others, first seed stays empty so opening Canvas claims nothing.
  const allFreeOrBlocked = new SessionBook();
  allFreeOrBlocked.apply([
    { deviceId: 'test-delta-other', holder: { kind: 'person', name: 'Other team' }, sinceMs: NOW },
  ], NOW, 14);
  assert.deepEqual(
    canvasSeedPlan({ devices, sessions: allFreeOrBlocked.getSnapshot(), keepsSessions: true, fleetHub: true, protocolVersion: 14 }),
    { status: 'ready', ids: [] },
  );

  // Managed seed still enforces CANVAS_SEED_LIMIT across owned/watched running devices.
  const manyOwned = Array.from({ length: 6 }, (_, index) => device(`Owned ${index}`));
  const manyBook = new SessionBook();
  manyBook.apply(manyOwned.map((entry) => ({ deviceId: entry.id, holder: { kind: 'you' as const }, sinceMs: NOW })), NOW, 14);
  const capped = canvasSeedPlan({ devices: manyOwned, sessions: manyBook.getSnapshot(), keepsSessions: true, fleetHub: true, protocolVersion: 15 });
  assert.equal(capped.status, 'ready');
  assert.equal(capped.ids.length, CANVAS_SEED_LIMIT);

  // Legacy protocol < 10 Mac behind a fleet hub cannot send deviceSessions: never hang and never auto-claim.
  assert.deepEqual(
    canvasSeedPlan({ devices, sessions: unknown, keepsSessions: false, fleetHub: true, protocolVersion: 9 }),
    { status: 'ready', ids: [] },
  );
  assert.equal(
    canvasWaitingForSessions({ sessions: unknown, keepsSessions: false, fleetHub: true, protocolVersion: 9 }),
    false,
  );
});

test('canvasModel and App wire managed-Mac Canvas seed permissions and loading gate', () => {
  const modelSource = readFileSync(new URL('../../Web/src/components/canvasModel.ts', import.meta.url), 'utf8');
  assert.match(modelSource, /canvasSeedPlan/, 'canvasModel computes first seed through canvasSeedPlan');
  assert.match(modelSource, /canvasWaitingForSessions/, 'canvasModel exposes waitingForSessions while permissions are pending');
  assert.match(modelSource, /seedPlan\.status === 'ready' \? seedPlan\.ids : null/, 'canvasModel waits before marking an unseeded managed Canvas seeded');

  const appSource = readFileSync(new URL('../../Web/src/App.tsx', import.meta.url), 'utf8');
  assert.match(appSource, /useCanvasModel\([\s\S]*sessions:\s*sessionsSnapshot/, 'App passes live sessionsSnapshot into useCanvasModel');
  assert.match(appSource, /const canvasReady = connected && devicesReady && !canvas\.waitingForSessions;/);
  assert.match(appSource, /<CanvasPanel[\s\S]*ready=\{canvasReady\}/, 'CanvasPanel waits for known permissions on managed hosts');
});
