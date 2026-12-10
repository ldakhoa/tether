// Checks the logic of the browser page's debugging panel (Web/src/lib/tools.ts)
// under Node, without a browser or a host: which tabs a host's tools fill, the calls the panel
// sends, reading the tools' JSON and log lines, and placing elements over the screen drawn inside
// the device's body (lib/frame.ts), upright and turned. Run from the repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-tools.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import * as tools from '../../Web/src/lib/tools.ts';
import * as frame from '../../Web/src/lib/frame.ts';
import { canShake, canTouchFingerprint, isShakeShortcut } from '../../Web/src/lib/devices.ts';

const here = dirname(fileURLToPath(import.meta.url));
const web = join(here, '../../Web/src');

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

/** A tool reply as the page's protocol module hands it over. */
const reply = (text, extra = {}) => ({ type: 'tool', text, images: [], isError: false, truncated: false, ...extra });

/** The tree of the fake iPhone, in the shape `describe_ui` writes with `format: "json"`. */
const TREE = {
  screen: { width: 400, height: 800 },
  root: {
    role: 'Application', label: 'Notes Demo', frame: { x: 0, y: 0, width: 400, height: 800 }, enabled: true, traits: [],
    children: [
      { role: 'StaticText', label: 'Welcome', frame: { x: 24, y: 120, width: 200, height: 34 }, enabled: true, traits: ['header'], children: [] },
      {
        role: 'Group', frame: { x: 0, y: 0, width: 0, height: 0 }, enabled: true, traits: [],
        children: [
          { role: 'TextField', label: 'Email', identifier: 'email-field', frame: { x: 24, y: 200, width: 352, height: 44 }, enabled: true, traits: [], children: [] },
        ],
      },
      { role: 'Button', label: 'Sign In', identifier: 'sign-in', frame: { x: 24, y: 270, width: 352, height: 50 }, enabled: true, traits: [], children: [] },
      // Drawn over the button's right half.
      { role: 'Image', identifier: 'badge', frame: { x: 300, y: 270, width: 40, height: 40 }, enabled: true, traits: [], children: [] },
      { role: 'Button', label: 'Help', frame: { x: 24, y: 340, width: 80, height: 44 }, enabled: false, traits: [], children: [] },
    ],
  },
  omitted: 0,
};

check('offers the fingerprint sensor on Android emulators only', () => {
  assert.ok(canTouchFingerprint({ kind: 'emulator', platform: 'android' }));
  assert.ok(!canTouchFingerprint({ kind: 'physical', platform: 'android' }));
  assert.ok(!canTouchFingerprint({ kind: 'simulator', platform: 'ios' }));
});

check('offers Shake on iPhone and iPad simulators only, with the Mac app’s shortcut', () => {
  assert.ok(canShake({ kind: 'simulator', platform: 'ios' }));
  assert.ok(canShake({ kind: 'simulator', platform: 'ipadOs' }));
  for (const device of [
    { kind: 'physical', platform: 'ios' }, { kind: 'emulator', platform: 'android' },
    { kind: 'physical', platform: 'android' }, { kind: 'simulator', platform: 'watchOs' },
    { kind: 'simulator', platform: 'tvOs' }, { kind: 'simulator', platform: 'visionOs' },
  ] as const) assert.ok(!canShake(device), `${device.kind} ${device.platform}`);
  const chord = { code: 'KeyZ', metaKey: true, ctrlKey: true, altKey: false, shiftKey: false };
  assert.ok(isShakeShortcut(chord));
  // ⌘Z and ⇧⌘Z are Undo and Redo, ⌃Z is the device's.
  assert.ok(!isShakeShortcut({ ...chord, ctrlKey: false }));
  assert.ok(!isShakeShortcut({ ...chord, ctrlKey: false, shiftKey: true }));
  assert.ok(!isShakeShortcut({ ...chord, metaKey: false }));
  assert.ok(!isShakeShortcut({ ...chord, code: 'KeyX' }));
});

check('shows the tabs whose tools the host offers, and none without tools', () => {
  const all = ['get_device_settings', 'describe_ui', 'list_apps', 'launch_app', 'terminate_app', 'read_logs', 'send_push_notification'].map((name) => ({ name, title: name }));
  assert.deepEqual(tools.availableTabs(all), ['settings', 'elements', 'apps', 'logs', 'actions', 'network']);
  // Network shows with its tools, and on a Tether host without them, to say why.
  assert.deepEqual(tools.availableTabs([{ name: 'network_requests' }]), ['network']);
  assert.deepEqual(tools.availableTabs([{ name: 'describe_ui' }]), ['elements', 'network']);
  assert.deepEqual(tools.availableTabs([{ name: 'read_logs', title: 'Read logs' }]), ['logs']);
  const reportTools = [{ name: 'list_crash_reports' }, { name: 'read_crash_report' }];
  assert.deepEqual(tools.availableTabs(reportTools), ['logs']);
  assert.deepEqual(tools.availableTabs(reportTools.slice(0, 1)), []);
  assert.deepEqual(tools.availableTabs([{ name: 'get_device_settings' }]), ['settings']);
  assert.deepEqual(tools.availableTabs([{ name: 'set_device_setting' }]), []);
  assert.deepEqual(tools.availableTabs([]), []);
  assert.deepEqual(tools.availableTabs(undefined), []);
  // A tool the panel does not know adds no tab.
  assert.deepEqual(tools.availableTabs([{ name: 'erase_device', title: 'Erase' }]), []);
  assert.equal(tools.canRunAppActions(new Set(['send_push_notification'])), true);
  assert.equal(tools.canRunAppActions(new Set(['set_app_permission'])), true);
  assert.equal(tools.canRunAppActions(new Set(['list_apps'])), false);
  assert.deepEqual(
    tools.buildPushPayload({ title: 'Hi', body: 'World', badge: '3', sound: 'default' }),
    { aps: { alert: { title: 'Hi', body: 'World' }, badge: 3, sound: 'default' } },
  );
  assert.throws(() => tools.buildPushPayload({}), /Enter a title/);
  assert.throws(() => tools.buildPushPayload({ title: 'Hi', badge: '-1' }), /non-negative/);
  assert.deepEqual(
    tools.buildStatusBarArgs({ clean: true, time: '9:41', wifiBars: '3', batteryLevel: '100', operatorName: '' }),
    { clean: true, time: '9:41', wifi_bars: 3, battery_level: 100 },
  );
  assert.equal(tools.formatDuration(0), '00:00');
  assert.equal(tools.formatDuration(65), '01:05');
  assert.equal(tools.TOOLS_PROTOCOL_VERSION, 2);
});

check('reads and filters diagnostic reports and keeps the original as text', () => {
  const report = { id: 'notes-1.ips', name: 'Notes Demo.ips', kind: 'crash', process: 'Notes', bundleId: 'com.example.Notes' };
  const hang = { id: 'reader-1.hang', name: 'Reader.hang', kind: 'hang', process: 'Reader' };
  const reports = tools.parseReports(reply(JSON.stringify({ reports: [report, hang, null, {}] })));
  assert.deepEqual(reports, [report, hang]);
  assert.deepEqual(tools.filterReports(reports, 'NOTES demo'), [report]);
  assert.deepEqual(tools.filterReports(reports, 'example.notes'), [report]);
  assert.deepEqual(tools.filterReports(reports, 'notes reader'), []);
  assert.deepEqual(tools.parseReports(reply('{"reports":[]}')), []);
  assert.throws(() => tools.parseReports(reply('{"reports":null}')), /cannot read/);
  const original = '<script>Report text</script>';
  assert.deepEqual(tools.parseReport(reply(JSON.stringify({ original, originalTruncated: true }))),
    { summary: '', original, originalTruncated: true });
  assert.equal(tools.parseReport(reply('{"summary":"EXC_BREAKPOINT"}')).summary, 'EXC_BREAKPOINT');
  assert.throws(() => tools.parseReport(reply('Device went away.', { isError: true })), /Device went away/);
});

check('sends a tool call with its arguments as a JSON object', () => {
  const message = tools.callToolMessage(7, '00000000-0000-0000-0000-00000000A001', 'list_apps',
    { format: 'json', include_system: true });
  assert.deepEqual(message, {
    type: 'callTool', requestId: 7, deviceId: '00000000-0000-0000-0000-00000000A001', tool: 'list_apps',
    argumentsJson: '{"format":"json","include_system":true}',
  });
  assert.equal(tools.callToolMessage(1, 'A', 'describe_ui').argumentsJson, '{}');
});

check('reads the element tree and finds each element by its path', () => {
  const tree = tools.parseTree(reply(JSON.stringify(TREE)));
  assert.equal(tree.screen.width, 400);
  const rows = tools.flattenTree(tree.root);
  assert.deepEqual(rows.map((row) => [row.element.path, row.depth]),
    [['0', 0], ['0.0', 1], ['0.1', 1], ['0.1.0', 2], ['0.2', 1], ['0.3', 1], ['0.4', 1]]);
  assert.equal(tools.elementAt(tree.root, '0.1.0').identifier, 'email-field');
  assert.equal(tools.elementAt(tree.root, '0.9'), null);
  assert.equal(tools.elementAt(tree.root, '1'), null);
  assert.equal(tools.elementAt(tree.root, null), null);
});

check('says plainly when the tree failed, was cut or is not JSON', () => {
  assert.throws(() => tools.parseTree(reply('describe_ui: no device given.', { isError: true })),
    /no device given/);
  assert.throws(() => tools.parseTree(reply('{"screen":{"width":1', { truncated: true })),
    /larger than the page can show/);
  assert.throws(() => tools.parseTree(reply('not json')), /cannot read/);
  assert.throws(() => tools.parseTree(reply('{"apps":[]}')), /cannot read/);
  assert.throws(() => tools.parseTree({ type: 'screenshot' }), /no element tree/);
});

check('inspect picks the deepest element under the point, the one drawn on top', () => {
  const { root } = tools.parseTree(reply(JSON.stringify(TREE)));
  assert.equal(tools.deepestAt(root, 50, 130).label, 'Welcome');
  // Inside a group without a frame of its own.
  assert.equal(tools.deepestAt(root, 50, 210).identifier, 'email-field');
  // The badge is listed after the button, so it is drawn over it.
  assert.equal(tools.deepestAt(root, 310, 280).identifier, 'badge');
  assert.equal(tools.deepestAt(root, 100, 280).label, 'Sign In');
  // A disabled element is still picked: the panel shows what is there.
  assert.equal(tools.deepestAt(root, 30, 350).label, 'Help');
  // Empty space is the application; beside the screen is nothing.
  assert.equal(tools.deepestAt(root, 200, 700).role, 'Application');
  assert.equal(tools.deepestAt(root, 500, 10), null);
});

check('inspect looks through a blank sheet over the whole screen', () => {
  const sheet = { role: 'Group', frame: { x: 0, y: 0, width: 400, height: 800 }, enabled: true, traits: [], children: [] };
  const { root } = tools.parseTree(reply(JSON.stringify({
    ...TREE, root: { ...TREE.root, children: [...TREE.root.children, sheet] },
  })));
  assert.equal(tools.deepestAt(root, 100, 280).label, 'Sign In');
  assert.equal(tools.deepestAt(root, 310, 280).identifier, 'badge');
  // Where nothing else is, the sheet is what there is to pick.
  assert.equal(tools.deepestAt(root, 200, 700).role, 'Group');
});

check('places a frame over the picture and maps a click back to tree points', () => {
  const screen = { width: 400, height: 800 };
  // The picture at 2× its points, 100 px from the stage's left edge.
  const picture = { x: 100, y: 0, width: 800, height: 1600 };
  assert.deepEqual(tools.elementRect({ x: 24, y: 270, width: 352, height: 50 }, screen, picture),
    { x: 148, y: 540, width: 704, height: 100 });
  assert.deepEqual(tools.treePoint(148, 540, screen, picture), { x: 24, y: 270 });
  assert.equal(tools.treePoint(50, 540, screen, picture), null);
  assert.equal(tools.treePoint(950, 540, screen, picture), null);
  assert.equal(tools.treePoint(10, 10, screen, { x: 0, y: 0, width: 0, height: 0 }), null);
  assert.equal(tools.treePoint(10, 10, screen, null), null);
});

/** Within a hundredth of a pixel, for rectangles worked out in floating point. */
const near = (actual, expected) => {
  for (const key of Object.keys(expected)) {
    assert.ok(Math.abs(actual[key] - expected[key]) < 0.01,
      `${key}: ${actual[key]} is not ${expected[key]}`);
  }
};

// The fake iPhone of the demo host: a 402 × 874 point screen with an island, drawn in its body.
const PHONE = { platform: 'ios', modelName: 'iPhone 17 Pro' };
const SIGN_IN = { x: 24, y: 270, width: 352, height: 50 };

check('the highlight lands on the screen drawn inside the device body, not on the stage', () => {
  const shape = frame.shapeForDevice(PHONE, 402, 874);
  const layout = frame.frameLayout(shape, 402, 874, 0, 900, 700);
  // mirror.frame is layout.screen: inset from the body by the bezel, not the whole stage.
  const screenRect = layout.screen;
  assert.ok(screenRect.x > layout.body.x && screenRect.y > layout.body.y);
  const tree = { width: 402, height: 874 };
  const rect = tools.elementRect(SIGN_IN, tree, screenRect, 0);
  near(rect, {
    x: screenRect.x + 24 * layout.scale,
    y: screenRect.y + 270 * layout.scale,
    width: 352 * layout.scale,
    height: 50 * layout.scale,
  });
  // Inside the screen, so inside the body.
  assert.ok(rect.x >= screenRect.x && rect.x + rect.width <= screenRect.x + screenRect.width);
  // The root's frame covers exactly the drawn screen.
  near(tools.elementRect({ x: 0, y: 0, width: 402, height: 874 }, tree, screenRect, 0), screenRect);
  // A click in the middle of the highlight finds the button again.
  const point = tools.treePoint(rect.x + rect.width / 2, rect.y + rect.height / 2, tree, screenRect, 0);
  near(point, { x: 200, y: 295 });
});

check('after a turn the highlight follows the picture, whichever space the tree is in', () => {
  const shape = frame.shapeForDevice(PHONE, 402, 874);
  const tree = tools.parseTree(reply(JSON.stringify({
    screen: { width: 402, height: 874 },
    root: {
      role: 'Application', frame: { x: 0, y: 0, width: 402, height: 874 }, enabled: true, traits: [],
      children: [{ role: 'Button', label: 'Sign In', frame: SIGN_IN, enabled: true, traits: [], children: [] }],
    },
  })));
  // landscapeRight: one quarter turn clockwise, the screen's top edge on the right.
  const layout = frame.frameLayout(shape, 402, 874, 1, 1000, 600);
  const screenRect = layout.screen;
  assert.ok(screenRect.width > screenRect.height);
  // A tree in the native portrait space is turned like the picture: (x, y, w, h) in 402 × 874
  // becomes (874 - y - h, x, h, w) in 874 × 402.
  assert.equal(tools.treeTurns(tree.screen, screenRect, 1), 1);
  const rect = tools.elementRect(SIGN_IN, tree.screen, screenRect, 1);
  near(rect, {
    x: screenRect.x + (874 - 270 - 50) * layout.scale,
    y: screenRect.y + 24 * layout.scale,
    width: 50 * layout.scale,
    height: 352 * layout.scale,
  });
  // Inspect maps a click on the turned picture back to native points and picks the button.
  const point = tools.treePoint(rect.x + rect.width / 2, rect.y + rect.height / 2, tree.screen, screenRect, 1);
  near(point, { x: 200, y: 295 });
  assert.equal(tools.deepestAt(tree.root, point.x, point.y).label, 'Sign In');
  // Three quarter turns (landscapeLeft): the top edge on the left.
  const left = frame.frameLayout(shape, 402, 874, 3, 1000, 600).screen;
  const leftRect = tools.elementRect(SIGN_IN, tree.screen, left, 3);
  const leftScale = left.width / 874;
  near(leftRect, { x: left.x + 270 * leftScale, y: left.y + (402 - 24 - 352) * leftScale });
  // The highlight's top left corner on screen is the button's top right corner on the device.
  near(tools.treePoint(leftRect.x + 1, leftRect.y + 1, tree.screen, left, 3),
    { x: 24 + 352 - 1 / leftScale, y: 270 + 1 / leftScale });
  // A tree already in the turned space (874 × 402) maps straight onto the picture.
  const upright = { width: 874, height: 402 };
  assert.equal(tools.treeTurns(upright, screenRect, 1), 0);
  near(tools.elementRect({ x: 100, y: 50, width: 200, height: 40 }, upright, screenRect, 1), {
    x: screenRect.x + 100 * layout.scale, y: screenRect.y + 50 * layout.scale,
    width: 200 * layout.scale, height: 40 * layout.scale,
  });
  // Upside down keeps the shape: the tree is taken as drawn.
  assert.equal(tools.treeTurns(tree.screen, frame.frameLayout(shape, 402, 874, 2, 600, 1000).screen, 2), 0);
});

check('names elements and lists only the details they have', () => {
  const { root } = tools.parseTree(reply(JSON.stringify(TREE)));
  assert.equal(tools.elementTitle(tools.elementAt(root, '0.2')), 'Button “Sign In”');
  assert.equal(tools.elementTitle(tools.elementAt(root, '0.3')), 'Image “badge”');
  assert.equal(tools.elementTitle(tools.elementAt(root, '0.1')), 'Group');
  assert.equal(tools.elementTitle({ role: 'StaticText', label: 'x'.repeat(100) }).length, 'StaticText “”'.length + 60);
  assert.deepEqual(tools.elementDetails(tools.elementAt(root, '0.2')), [
    ['Type', 'Button'], ['Label', 'Sign In'], ['Identifier', 'sign-in'], ['Frame', '24, 270, 352 × 50'],
  ]);
  assert.deepEqual(tools.elementDetails(tools.elementAt(root, '0.4')).slice(-1), [['Enabled', 'No']]);
  assert.deepEqual(tools.elementDetails({ role: 'Cell', frame: { x: 0.25, y: 1.04, width: 10, height: 2 }, traits: ['selected'] }),
    [['Type', 'Cell'], ['Frame', '0.3, 1, 10 × 2'], ['Traits', 'selected']]);
});

check('lists apps, user apps first, and refuses an answer that is not a list', () => {
  const apps = tools.parseApps(reply(JSON.stringify({
    apps: [
      { name: 'Settings', bundleId: 'com.apple.Preferences', version: '26.3', system: true, running: false },
      { name: 'Notes Demo', bundleId: 'com.example.Notes', version: '1.2', system: false, running: true, pid: 4120 },
      { name: 'Atlas', bundleId: 'com.example.Atlas', system: false, running: false },
      { name: 'No id' },
    ],
  })));
  assert.deepEqual(apps.map((app) => app.bundleId), ['com.example.Atlas', 'com.example.Notes', 'com.apple.Preferences']);
  assert.throws(() => tools.parseApps(reply('{"root":{}}')), /cannot read/);
  assert.throws(() => tools.parseApps(reply('list_apps: the device is locked.', { isError: true })), /locked/);
});

check('reads log lines as read_logs writes them, and its notes', () => {
  const line = tools.parseLogLine(
    '2026-12-06T10:42:07.123Z error NotesDemo[4120] (com.example.Notes/sync) Request timed out (after 30 s)');
  assert.equal(line.level, 'error');
  assert.equal(line.process, 'NotesDemo');
  assert.equal(line.pid, 4120);
  assert.equal(line.subsystem, 'com.example.Notes/sync');
  assert.equal(line.message, 'Request timed out (after 30 s)');
  const bare = tools.parseLogLine('2026-12-06T10:42:08.000Z notice SpringBoard Foreground app changed');
  assert.equal(bare.pid, undefined);
  assert.equal(bare.subsystem, undefined);
  assert.equal(bare.message, 'Foreground app changed');
  const note = tools.parseLogLine('… 12 older lines left out (at most 500 lines and 64 KB are returned).');
  assert.equal(note.note, true);

  const result = reply([
    '… Showing the newest 2 lines, the limit; older ones may exist.',
    '2026-12-06T10:42:07.123Z info NotesDemo[4120] (com.example.Notes/sync) Fetched 3 notes',
    '2026-12-06T10:42:08.000Z error NotesDemo[4120] (com.example.Notes/sync) Request timed out',
    '',
  ].join('\n'));
  assert.equal(tools.parseLogs(result).length, 3);
  assert.deepEqual(tools.parseLogs(reply('No log lines match in the last 300 seconds.')), []);
});

check('filters log lines by every word, ignoring case', () => {
  const lines = [
    '2026-12-06T10:42:07.123Z info NotesDemo[4120] (com.example.Notes/sync) Fetched 3 notes',
    '2026-12-06T10:42:08.000Z error NotesDemo[4120] (com.example.Notes/sync) Request timed out',
    '2026-12-06T10:42:09.000Z notice SpringBoard[61] Foreground app changed',
  ].map(tools.parseLogLine);
  assert.equal(tools.filterLogs(lines, '').length, 3);
  assert.equal(tools.filterLogs(lines, '  ').length, 3);
  assert.deepEqual(tools.filterLogs(lines, 'notesdemo ERROR').map((line) => line.level), ['error']);
  assert.deepEqual(tools.filterLogs(lines, 'springboard').map((line) => line.process), ['SpringBoard']);
  assert.equal(tools.filterLogs(lines, 'nothing-like-this').length, 0);
});

check('keeps device text as text', () => {
  // React escapes text nodes by default; neither the helpers nor the components parse device text
  // as HTML, and index.html stays within the host's strict Content-Security-Policy.
  const element = { role: 'StaticText', label: '<img src=x onerror=alert(1)>', frame: { x: 0, y: 0, width: 1, height: 1 } };
  assert.equal(tools.elementTitle(element), 'StaticText “<img src=x onerror=alert(1)>”');
  const sources = [
    ...readdirSync(join(web, 'lib')).map((file) => join(web, 'lib', file)),
    join(web, 'App.tsx'),
    ...readdirSync(join(web, 'components')).map((file) => join(web, 'components', file)),
    ...readdirSync(join(web, 'ui')).map((file) => join(web, 'ui', file)),
  ];
  for (const file of sources) {
    assert.doesNotMatch(readFileSync(file, 'utf8'),
      /innerHTML|outerHTML|insertAdjacentHTML|dangerouslySetInnerHTML|document\.write/, file);
  }
  assert.doesNotMatch(readFileSync(join(web, '../index.html'), 'utf8'), /<script>|\sstyle="|\son[a-z]+="/);
});

check('the hinge angle falls back to the reported posture', () => {
  assert.equal(frame.postureAngle({ posture: 'open' }), 180);
  assert.equal(frame.postureAngle({ posture: 'halfOpen' }), 130);
  assert.equal(frame.postureAngle({ posture: 'closed' }), 0);
  assert.equal(frame.postureAngle({ posture: 'open', hingeAngle: 95 }), 95);
  assert.equal(frame.postureAngle({ posture: 'unknown' }), undefined);
  assert.equal(frame.postureAngle(null), undefined);
});

check('parses accessibility audit reports and shows the Accessibility tab when offered', () => {
  assert.deepEqual(tools.availableTabs([{ name: 'accessibility_audit' }]), ['accessibility']);
  const audit = tools.parseAuditReport(reply(JSON.stringify({
    screen: { width: 402, height: 874 },
    elementsChecked: 12,
    contrastChecked: 5,
    issues: [{
      id: 'touch-target-1',
      check: 'touch-target',
      severity: 'warning',
      title: 'Button is smaller than 44×44 pt',
      why: 'Small targets are hard to tap.',
      fix: 'Increase frame to at least 44×44 pt.',
      detail: '28×28 pt',
      estimated: false,
      elements: [{ role: 'Button', label: 'Close', identifier: 'close', frame: { x: 10, y: 20, width: 28, height: 28 } }],
    }],
    notes: ['Contrast estimated from pixels.'],
    text: '1 warning',
  })));
  assert.equal(audit.elementsChecked, 12);
  assert.equal(audit.screen?.width, 402);
  assert.equal(audit.issues.length, 1);
  assert.equal(audit.issues[0].severity, 'warning');
  assert.equal(audit.issues[0].elements[0].frame.width, 28);
  assert.throws(() => tools.parseAuditReport(reply('{"issues":null}')), /cannot read/);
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
