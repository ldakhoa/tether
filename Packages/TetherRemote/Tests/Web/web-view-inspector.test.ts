// Checks the browser view inspector's logic (Web/src/lib/viewInspector.ts) under Node, without a
// browser or a host: reading the `lookin_` tools' JSON, the accessibility-element fallback, the
// outline and its keys, the inspector's sections, the levels and camera of the exploded canvas
// (the same cases as the Mac's LevelTests and ProjectionTests), the groups the canvas draws for
// views closed in the outline, measuring, and asking for images in batches. Run from the repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-view-inspector.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import * as vi from '../../Web/src/lib/viewInspector.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

/** A tool reply as the page's protocol module hands it over. */
const reply = (text: string, extra = {}) => ({ type: 'tool', text, images: [], isError: false, truncated: false, ...extra }) as any;

const rect = (x: number, y: number, width: number, height: number) => ({ x, y, width, height });

/** The keys of the images the canvas asks for when it draws `snapshot` as `options` say. */
const requested = (snapshot: vi.InspectorSnapshot, options: vi.SceneOptions, asked: string[] = []) =>
  vi.imageRequests(snapshot, vi.canvasScene(snapshot, options), new Set(asked)).map((request) => request.key);

/** A view as `lookin_hierarchy` writes it, with the facts a test does not care about filled in. */
const view = (id: number, parent: number | null, chain: string[], screen: ReturnType<typeof rect>, extra = {}) => ({
  id, layer: id + 1, parent, class: chain[0], classChain: chain, frame: screen, bounds: rect(0, 0, screen.width, screen.height),
  screen, depth: 0, hidden: false, alpha: 1, effectivelyHidden: false, canDraw: true, ...extra,
});

/** A window, a controller's view with a background, a label, a hidden button and a transparent spinner. */
const HIERARCHY = {
  app: { name: 'Notes Demo', bundleId: 'com.example.Notes' },
  device: 'Test iPhone',
  screen: { width: 400, height: 800 },
  views: [
    view(1, null, ['UIWindow', 'UIView'], rect(0, 0, 400, 800), { keyWindow: true }),
    view(3, 1, ['UIView'], rect(0, 0, 400, 800), { viewController: 'NotesViewController', backgroundAlpha: 1 }),
    view(5, 3, ['UILabel', 'UIView'], rect(16, 100, 200, 21), { text: 'Groceries\nand more', ivars: ['NotesCell._titleLabel'] }),
    view(7, 3, ['UIButton', 'UIControl', 'UIView'], rect(16, 200, 100, 44), { hidden: true, effectivelyHidden: true }),
    view(9, 7, ['UIImageView', 'UIView'], rect(20, 210, 20, 20), { effectivelyHidden: true }),
    view(11, 3, ['UIActivityIndicatorView', 'UIView'], rect(180, 380, 40, 40), { alpha: 0, effectivelyHidden: true, ivars: ['NotesViewController._spinner'] }),
    view(13, 3, ['UIView'], rect(500, 0, 50, 50)),
  ],
  total: 7,
  omitted: 0,
  hiddenLeftOut: 0,
};

check('status lists the apps that can be inspected, the one in front first', () => {
  const status = vi.parseLookinStatus(reply(JSON.stringify({
    device: 'Test iPhone', foreground: 'com.example.Notes', setup: 'Link LookinServer.',
    apps: [
      { name: 'Other', bundleId: 'com.example.Other', displayName: 'Other', protocolVersion: 7, supported: true, inBackground: true, foreground: false, screen: null, serverVersion: '1.2.8' },
      { name: 'Old', bundleId: 'com.example.Old', displayName: 'Old', protocolVersion: 3, supported: false, inBackground: false, foreground: false, screen: null, serverVersion: '1.0' },
      { name: 'Notes Demo', bundleId: 'com.example.Notes', displayName: 'Notes Demo', protocolVersion: 7, supported: true, inBackground: false, foreground: true, screen: { width: 400, height: 800 }, serverVersion: '1.2.8' },
    ],
  })));
  assert.equal(status.setup, 'Link LookinServer.');
  const apps = vi.inspectableApps(status);
  assert.deepEqual(apps.map((app) => app.bundleId), ['com.example.Notes', 'com.example.Other']);
  assert.equal(vi.chooseApp(status.apps, null)?.bundleId, 'com.example.Notes');
  assert.equal(vi.chooseApp(status.apps, 'com.example.Other')?.bundleId, 'com.example.Other');
  assert.equal(vi.chooseApp(status.apps, 'com.example.Old')?.bundleId, 'com.example.Notes');
  assert.equal(vi.chooseApp([], null), null);
  assert.throws(() => vi.parseLookinStatus(reply('No app.', { isError: true })), /No app/);
});

check('a reply the host cut still reads: the JSON is the first line', () => {
  const text = `${JSON.stringify({ images: [], failed: [], remaining: [] })}\nAn image of 5000 KB was left out.`;
  assert.deepEqual(vi.toolJSON(reply(text, { truncated: true }), 'images'), { images: [], failed: [], remaining: [] });
  assert.throws(() => vi.toolJSON(reply('{"cut', { truncated: true }), 'view hierarchy'), /larger than the page can show/);
  assert.throws(() => vi.toolJSON(reply('nope'), 'view hierarchy'), /cannot read/);
});

check('kinds come from the class chain, as the Mac names them', () => {
  assert.equal(vi.kindOf(['MyLabel', 'UILabel', 'UIView']), 'label');
  assert.equal(vi.kindOf(['UITableView', 'UIScrollView', 'UIView']), 'collection');
  assert.equal(vi.kindOf(['UIToolbar', 'UIView']), 'tabBar');
  assert.equal(vi.kindOf(['UIView'], 'NotesViewController'), 'controllerView');
  assert.equal(vi.kindOf(['CAGradientLayer', 'CALayer']), 'layer');
  assert.equal(vi.kindOf(['Thing']), 'view');
  assert.equal(vi.likelyDrawsContent('view', 'UIView', 0.5, false), true);
  assert.equal(vi.likelyDrawsContent('view', 'UIView', 0, false), false);
  assert.equal(vi.likelyDrawsContent('stack', 'UIStackView', null, true), true);
  assert.equal(vi.likelyDrawsContent('layer', 'CALayer', null, false), false);
  assert.equal(vi.likelyDrawsContent('layer', 'CAShapeLayer', null, false), true);
  assert.equal(vi.likelyDrawsContent('button', 'UIButton', null, false), true);
});

check('the hierarchy becomes a snapshot: subtitles, hidden views, clipping and levels', () => {
  const snapshot = vi.parseHierarchy(reply(JSON.stringify(HIERARCHY)));
  assert.equal(snapshot.content, 'views');
  assert.equal(snapshot.appName, 'Notes Demo');
  assert.deepEqual(snapshot.rootIds, ['#1']);
  const node = (id: string) => snapshot.byId.get(id)!;
  assert.deepEqual(node('#3').childIds, ['#5', '#7', '#11', '#13']);
  assert.equal(node('#3').kind, 'controllerView');
  assert.equal(node('#3').subtitle, 'NotesViewController');
  assert.equal(node('#5').subtitle, 'Groceries and more');
  assert.equal(node('#11').subtitle, '_spinner');
  assert.equal(node('#5').depth, 2);
  assert.equal(node('#7').hidden, true);
  assert.equal(node('#9').hidden, true, 'inside a hidden view');
  assert.equal(node('#11').hidden, true, 'transparent');
  assert.equal(node('#13').clipped, true, 'wholly off the screen');
  // The window draws nothing, so the controller's background lies on its level; the label is
  // drawn over the background, one level up. Hidden views keep their levels, as on the Mac.
  assert.equal(node('#1').level, 0);
  assert.equal(node('#3').level, 0);
  assert.equal(node('#5').level, 1);
  assert.equal(node('#7').level, 1);
  assert.equal(node('#9').level, 2);
  assert.equal(snapshot.maxLevel, 2);
  assert.equal(node('#5').viewId, 5);
});

check('views are drawn cut to the screen, and those wholly off it are left out', () => {
  const snapshot = vi.snapshotFromHierarchy({
    ...HIERARCHY,
    views: [
      view(1, null, ['UIWindow', 'UIView'], rect(0, 0, 400, 800)),
      view(3, 1, ['UIStackView', 'UIView'], rect(16, 300, 368, 5000)),
      view(5, 3, ['UIView'], rect(16, 4000, 368, 100), { backgroundAlpha: 1 }),
    ],
  });
  assert.deepEqual(vi.drawnFrame(snapshot.byId.get('#3')!, snapshot.screen), rect(16, 300, 368, 500));
  assert.equal(vi.drawnFrame(snapshot.byId.get('#5')!, snapshot.screen), null);
  assert.deepEqual(vi.drawnFrame(snapshot.byId.get('#1')!, snapshot.screen), rect(0, 0, 400, 800));
});

check('Show Clipped Content draws what the screen cuts off, as on the Mac', () => {
  const snapshot = vi.snapshotFromHierarchy({
    ...HIERARCHY,
    views: [
      view(1, null, ['UIWindow', 'UIView'], rect(0, 0, 400, 800)),
      view(3, 1, ['UIStackView', 'UIView'], rect(16, 300, 368, 5000), { backgroundAlpha: 1 }),
      view(5, 3, ['UIView'], rect(16, 4000, 368, 100), { backgroundAlpha: 1 }),
    ],
  });
  const clipped = vi.canvasScene(snapshot, { showHidden: false, showClipped: false });
  assert.deepEqual(clipped.items.map((item) => item.id), ['#1', '#3']);
  assert.deepEqual(clipped.items[1].frame, rect(16, 300, 368, 500));
  assert.equal(clipped.maxLevel, 0);
  const whole = vi.canvasScene(snapshot, { showHidden: false, showClipped: true });
  assert.deepEqual(whole.items.map((item) => item.id), ['#1', '#3', '#5']);
  assert.deepEqual(whole.items[1].frame, rect(16, 300, 368, 5000));
  assert.equal(whole.items[2].level, 1, 'the view off the screen lies over the stack that holds it');
  assert.equal(whole.maxLevel, 1);
  assert.deepEqual(requested(snapshot, { showHidden: false, showClipped: true }), ['#3', '#5']);
});

check('views left out of the canvas cost no level', () => {
  const snapshot = vi.parseHierarchy(reply(JSON.stringify(HIERARCHY)));
  const shown = vi.canvasScene(snapshot, { showHidden: false, showClipped: false });
  assert.deepEqual(shown.items.map((item) => item.id), ['#1', '#3', '#5']);
  assert.equal(shown.maxLevel, 1);
  assert.equal(shown.levels.get('#7'), undefined);
  const hidden = vi.canvasScene(snapshot, { showHidden: true, showClipped: false });
  assert.equal(hidden.levels.get('#9'), 2);
  assert.equal(hidden.maxLevel, 2);
  assert.equal(vi.identitySection(snapshot, snapshot.byId.get('#5')!, 7).rows.at(-1)?.value, '7');
  assert.equal(vi.identitySection(snapshot, snapshot.byId.get('#5')!).rows.at(-1)?.value, '1');
});

check('the level range keeps its ends in order and is all levels when it covers them', () => {
  assert.deepEqual(vi.drawnLevels(null, 5), [0, 5]);
  assert.deepEqual(vi.withLevel(null, 'farthest', 2, 5), [2, 5]);
  assert.deepEqual(vi.withLevel([2, 5], 'nearest', 1, 5), [1, 1]);
  assert.deepEqual(vi.withLevel([1, 3], 'farthest', 4, 5), [4, 4]);
  assert.deepEqual(vi.withLevel(null, 'nearest', 9, 5), null);
  assert.equal(vi.withLevel([1, 5], 'farthest', -3, 5), null);
  // A stack that became shallower keeps the range inside it.
  assert.deepEqual(vi.drawnLevels([3, 8], 4), [3, 4]);
  assert.deepEqual(vi.drawnLevels([6, 8], 4), [4, 4]);
});

check('levels follow the Mac: children above parents, siblings side by side share one', () => {
  const item = (parent: number | null, frame: ReturnType<typeof rect>, isVisible = true, drawsContent = true) => ({ parent, frame, isVisible, drawsContent });
  assert.deepEqual(vi.assignLevels([item(null, rect(0, 0, 100, 100)), item(0, rect(10, 10, 50, 50)), item(1, rect(20, 20, 10, 10))]), [0, 1, 2]);
  assert.deepEqual(vi.assignLevels([
    item(null, rect(0, 0, 300, 100)), item(0, rect(0, 0, 100, 100)), item(0, rect(100, 0, 100, 100)), item(0, rect(200, 0, 100, 100)),
  ]), [0, 1, 1, 1]);
  assert.deepEqual(vi.assignLevels([
    item(null, rect(0, 0, 400, 400)), item(0, rect(0, 0, 200, 200)), item(1, rect(10, 10, 100, 100)), item(2, rect(20, 20, 50, 50)),
    item(0, rect(200, 0, 200, 200)), item(0, rect(30, 30, 20, 20)),
  ]), [0, 1, 2, 3, 1, 4]);
  assert.deepEqual(vi.assignLevels([
    item(null, rect(0, 0, 100, 100)), item(0, rect(0, 0, 100, 100), false), item(1, rect(0, 0, 100, 100), false), item(0, rect(0, 0, 100, 100)),
  ]), [0, 1, 2, 1]);
  // A container that draws nothing costs no level.
  assert.deepEqual(vi.assignLevels([
    item(null, rect(0, 0, 100, 100), true, false), item(0, rect(0, 0, 100, 100), true, false), item(1, rect(0, 0, 10, 10)),
  ]), [0, 0, 0]);
  assert.equal(vi.overlaps(rect(0, 0, 10, 10), rect(10, 0, 10, 10)), false);
  assert.equal(vi.overlaps(rect(0, 0, 10, 10), rect(9.5, 9.5, 10, 10)), true);
});

check('without LookinServer, the accessibility elements stand in, cut from a screenshot', () => {
  const tree = {
    screen: { width: 400, height: 800 },
    omitted: 0,
    root: {
      path: '0', role: 'Application', label: 'Settings', frame: rect(0, 0, 400, 800), children: [
        { path: '0.0', role: 'StaticText', label: 'General', frame: rect(16, 100, 200, 22), children: [] },
        { path: '0.1', role: 'Cell', frame: rect(0, 140, 400, 44), children: [
          { path: '0.1.0', role: 'Button', label: 'About', value: '', frame: rect(16, 150, 100, 24), traits: ['button'], children: [] },
        ] },
        { path: '0.2', role: 'Button', label: 'Below', frame: rect(0, 900, 400, 44), children: [] },
        { path: '0.3', role: 'Image', frame: rect(380, 780, 40, 40), children: [] },
      ],
    },
  } as any;
  const snapshot = vi.elementsSnapshot(tree, 'Test iPhone', null);
  assert.equal(snapshot.content, 'elements');
  assert.equal(snapshot.appName, 'Settings');
  const node = (id: string) => snapshot.byId.get(id)!;
  assert.equal(node('0').crop, 'whole');
  assert.deepEqual(node('0.0').crop, rect(16, 100, 200, 22));
  assert.equal(node('0.1').crop, null, 'a container is an outline');
  assert.deepEqual(node('0.1.0').crop, rect(16, 150, 100, 24));
  assert.equal(node('0.2').hidden, true, 'off the screen');
  assert.equal(node('0.3').crop, null, 'cut off by the edge: an outline');
  assert.equal(node('0.1.0').kind, 'button');
  assert.equal(node('0.1').kind, 'collection');
  assert.equal(node('0.0').subtitle, 'General');
  assert.equal(node('0.1.0').level, 2);
  const sections = vi.elementSections(node('0.1.0'));
  assert.deepEqual(sections[0].rows.map((row) => `${row.title}: ${row.value}`), ['Role: Button', 'Label: About', 'Traits: button', 'Enabled: Yes']);
  assert.deepEqual(sections[1].rows.map((row) => `${row.title}: ${row.value}`), ['Frame: (16, 150) 100 × 24', 'Children: 0']);
  assert.equal(vi.identitySection(snapshot, node('0.1.0')).title, 'Hierarchy');
  assert.deepEqual(requested(snapshot, { showHidden: true, showClipped: true }), [], 'elements are cut from the screenshot, not drawn by the app');
});

check('the outline opens containers, filters by class, text or address, and moves with the keys', () => {
  const snapshot = vi.parseHierarchy(reply(JSON.stringify(HIERARCHY)));
  const open = vi.initialExpansion(snapshot);
  assert.deepEqual([...open].sort(), ['#1', '#3'], 'a hidden button stays closed');
  let rows = vi.outlineRows(snapshot, open);
  assert.deepEqual(rows.map((row) => row.node.id), ['#1', '#3', '#5', '#7', '#11', '#13']);
  assert.equal(rows[3].hasChildren && !rows[3].expanded, true);
  assert.deepEqual(vi.outlineRows(snapshot, open, '', false).map((row) => row.node.id), ['#1', '#3', '#5', '#13']);

  rows = vi.outlineRows(snapshot, new Set(), 'imageview');
  assert.deepEqual(rows.map((row) => [row.node.id, row.matches]), [['#1', false], ['#3', false], ['#7', false], ['#9', true]]);
  assert.deepEqual(vi.outlineRows(snapshot, new Set(), 'groceries').map((row) => row.node.id), ['#1', '#3', '#5']);
  assert.deepEqual(vi.outlineRows(snapshot, new Set(), '#11').map((row) => row.node.id), ['#1', '#3', '#11']);
  assert.deepEqual(vi.outlineRows(snapshot, new Set(), 'notesviewcontroller').map((row) => row.node.id), ['#1', '#3']);

  rows = vi.outlineRows(snapshot, open);
  assert.deepEqual(vi.outlineKey(rows, '#3', 'ArrowDown'), { select: '#5' });
  assert.deepEqual(vi.outlineKey(rows, '#3', 'ArrowUp'), { select: '#1' });
  assert.deepEqual(vi.outlineKey(rows, '#3', 'ArrowLeft'), { collapse: '#3' });
  assert.deepEqual(vi.outlineKey(rows, '#5', 'ArrowLeft'), { select: '#3' });
  assert.deepEqual(vi.outlineKey(rows, '#7', 'ArrowRight'), { expand: '#7' });
  assert.deepEqual(vi.outlineKey(rows, '#1', 'ArrowRight'), { select: '#3' });
  assert.deepEqual(vi.outlineKey(rows, '#5', 'End'), { select: '#13' });
  assert.deepEqual(vi.outlineKey(rows, null, 'ArrowDown'), { select: '#1' });
  assert.deepEqual(vi.ancestorsOf(snapshot, '#9').map((node) => node.id), ['#7', '#3', '#1']);
});

check('outline rows indent less the deeper they are, as on the Mac', () => {
  assert.deepEqual([0, 1, 3, 4, 6, 7, 20].map(vi.outlineIndent), [0, 12, 36, 44, 60, 64, 116]);
});

check('attributes read in the Mac groups, with its titles and formats', () => {
  const sections = vi.parseAttributes(reply(JSON.stringify({
    view: HIERARCHY.views[2],
    settable: ['frame'],
    groups: [
      { id: 'l', title: 'Layout', attributes: [
        { id: 'l_f_f', name: 'frame', type: 20, value: { type: 'rect', x: 16, y: 100.456, width: 200, height: 21 }, display: '' },
      ] },
      { id: 'vl', title: 'View and layer', attributes: [
        { id: 'vl_v_h', type: 14, value: { type: 'bool', value: false }, display: 'false' },
        { id: 'vl_v_o', type: 12, value: { type: 'number', value: 0.5 }, display: '0.5' },
        { id: 'vl_b_b', type: 27, value: { type: 'color', red: 1, green: 0, blue: 0, alpha: 0.5, hex: '#FF000080' }, display: '#FF000080' },
        { id: 'vl_x', title: 'Custom', type: 99, value: { type: 'none' }, display: 'nil' },
      ] },
      { id: 'tf', title: 'Text field', attributes: [
        { id: 'tf_t_t', type: 24, value: { type: 'secure' }, display: 'Secure' },
        { id: 'tf_p_p', type: 24, value: { type: 'text', value: '' }, display: '""' },
      ] },
      { id: 'sv', title: 'Scroll view', attributes: [
        { id: 'sv_o_o', type: 18, value: { type: 'point', x: 0, y: 120.5 }, display: '' },
        { id: 'sv_i', type: 30, value: { type: 'insets', top: 1, left: 2, bottom: 3, right: 4 }, display: '' },
      ] },
      { id: 'empty', title: 'Nothing', attributes: [] },
    ],
  })));
  assert.deepEqual(sections.map((section) => section.title), ['Layout', 'View', 'Text Field', 'Scroll View']);
  const rows = sections.flatMap((section) => section.rows.map((row) => `${row.title}: ${row.value}`));
  assert.deepEqual(rows, [
    'Frame: (16, 100.46) 200 × 21', 'Hidden: No', 'Opacity: 0.5', 'Background: #FF000080', 'Custom: None',
    'Text: Secure', 'Placeholder: Empty', 'Content Offset: (0, 120.5)', 'sv_i: 1, 2, 3, 4',
  ]);
  assert.deepEqual(sections[1].rows[2].color, { red: 1, green: 0, blue: 0, alpha: 0.5 });
  assert.equal(sections[1].rows[0].flag, false);
  assert.deepEqual(vi.filterSections(sections, 'opac').map((section) => section.rows.map((row) => row.id)), [['vl_v_o']]);
  assert.equal(vi.filterSections(sections, 'layout')[0].rows.length, 1, 'a section whose title matches keeps its rows');
  assert.equal(vi.formatNumber(2), '2');
  assert.equal(vi.formatNumber(-0.001), '0');
  assert.equal(vi.formatNumber(1 / 3), '0.33');

  const snapshot = vi.parseHierarchy(reply(JSON.stringify(HIERARCHY)));
  const identity = vi.identitySection(snapshot, snapshot.byId.get('#5')!);
  assert.deepEqual(identity.rows.map((row) => `${row.title}: ${row.value}`), [
    'Class: UILabel', 'Text: Groceries and more', 'Object ID: 5', 'Parent: UIView', 'Level: 1',
  ]);
  assert.equal(identity.rows[3].linkedId, '#3');
});

// The Mac's ProjectionTests, on a 400 × 800 screen in a 800 × 1000 canvas over levels 0 to 3.
const projection = (camera: Partial<vi.Camera>, view = { width: 800, height: 1000 }, levels: [number, number] = [0, 3]): vi.Projection => ({
  camera: { ...vi.EXPLODED, zoom: 1, panX: 0, panY: 0, ...camera },
  content: { width: 400, height: 800 },
  view,
  levels,
  scene: null,
});
const close = (a: { x: number; y: number } | null, b: { x: number; y: number }, what = '', tolerance = 1e-6) => {
  assert.ok(a && Math.abs(a.x - b.x) < tolerance && Math.abs(a.y - b.y) < tolerance, `${JSON.stringify(a)} is not ${JSON.stringify(b)} ${what}`);
};

check('the flat camera only scales and moves', () => {
  const flat = projection({ ...vi.FLAT, zoom: 2, panX: 10, panY: -20 });
  for (let level = 0; level <= 3; level += 1) {
    const transform = vi.planeTransform(flat, level);
    close(vi.project(transform, { x: 200, y: 400 }), { x: 410, y: 480 });
    close(vi.unproject(transform, { x: 410, y: 480 }), { x: 200, y: 400 });
  }
  const corners = vi.quad(flat, { id: 'a', frame: rect(0, 0, 400, 800), level: 1, drawOrder: 0 });
  close(corners[0], { x: 10, y: -320 });
  close(corners[2], { x: 810, y: 1280 });
});

check('turning spreads the levels apart and perspective foreshortens the far edge', () => {
  const turned = projection({ yaw: 0.5, pitch: 0, spacing: 20 });
  const low = vi.project(vi.planeTransform(turned, 0), { x: 200, y: 400 })!;
  const high = vi.project(vi.planeTransform(turned, 3), { x: 200, y: 400 })!;
  assert.ok(high.x > low.x);
  assert.ok(Math.abs(high.y - low.y) < 1e-6);
  const deep = projection({ yaw: 0.5, pitch: 0, spacing: 90 });
  const back = vi.quad(deep, { id: 'back', frame: rect(0, 0, 400, 800), level: 0, drawOrder: 0 });
  const front = vi.quad(deep, { id: 'front', frame: rect(0, 0, 400, 800), level: 3, drawOrder: 1 });
  assert.ok(front[3].y - front[0].y > front[2].y - front[1].y);
  assert.ok(front[2].y - front[1].y > back[2].y - back[1].y);
});

check('the CSS matrix draws an element where the projection puts its corner', () => {
  const turned = projection({ yaw: -0.6, pitch: 0.2, spacing: 40 });
  const frame = rect(90, 140, 180, 75);
  const transform = vi.planeTransform(turned, 2, frame);
  const values = vi.cssMatrix(transform).slice('matrix3d('.length, -1).split(',').map(Number);
  assert.equal(values.length, 16);
  // CSS applies the matrix to column vectors listed by column: (x, y, 0, 1) → (X, Y, Z, W).
  const [x, y] = [frame.width, frame.height];
  const w = x * values[3] + y * values[7] + values[15];
  const projected = { x: (x * values[0] + y * values[4] + values[12]) / w, y: (x * values[1] + y * values[5] + values[13]) / w };
  // The matrix is written with nine significant digits.
  close(projected, vi.project(vi.planeTransform(turned, 2), { x: 270, y: 215 })!, 'on the canvas', 1e-4);
  close(vi.unproject(vi.planeTransform(turned, 2), projected), { x: 270, y: 215 }, 'on the plane', 1e-4);
});

check('content far off the screen stays in front of the camera', () => {
  const frame = rect(-2300, -1800, 5000, 4200);
  const wide: vi.Projection = { ...projection({ yaw: 1.2, pitch: 0.8, spacing: 120 }, undefined, [0, 140]), scene: frame };
  const far = { id: 'large', frame, level: 140, drawOrder: 0 };
  const corners = vi.quad(wide, far);
  assert.equal(corners.length, 4);
  assert.ok(corners.every((corner) => Number.isFinite(corner.x) && Number.isFinite(corner.y)));
  const centre = vi.project(vi.planeTransform(wide, 140), { x: frame.x + frame.width / 2, y: frame.y + frame.height / 2 })!;
  assert.equal(vi.hitTest(wide, centre, [far])?.id, 'large');
});

check('painters order is by level, then draw order, and reverses from behind', () => {
  const items = [
    { id: 'c', frame: rect(0, 0, 0, 0), level: 2, drawOrder: 1 },
    { id: 'a', frame: rect(0, 0, 0, 0), level: 0, drawOrder: 0 },
    { id: 'd', frame: rect(0, 0, 0, 0), level: 1, drawOrder: 5 },
    { id: 'b', frame: rect(0, 0, 0, 0), level: 1, drawOrder: 2 },
    { id: 'out', frame: rect(0, 0, 0, 0), level: 9, drawOrder: 3 },
  ];
  assert.deepEqual(vi.paintersOrder(projection(vi.EXPLODED), items).map((item) => item.id), ['a', 'b', 'd', 'c']);
  assert.deepEqual(vi.paintersOrder(projection({ yaw: Math.PI * 0.9, pitch: 0, spacing: 20 }), items).map((item) => item.id), ['c', 'b', 'd', 'a']);
});

check('hit testing finds the front-most item, on the flat and the turned stack', () => {
  const items = [
    { id: 'back', frame: rect(0, 0, 400, 800), level: 0, drawOrder: 0 },
    { id: 'card', frame: rect(50, 50, 200, 200), level: 1, drawOrder: 1 },
    { id: 'label', frame: rect(60, 60, 100, 20), level: 2, drawOrder: 2 },
  ];
  const flat = projection(vi.FLAT);
  const at = (x: number, y: number) => vi.project(vi.planeTransform(flat, 0), { x, y })!;
  assert.equal(vi.hitTest(flat, at(70, 70), items)?.id, 'label');
  assert.equal(vi.hitTest(flat, at(200, 200), items)?.id, 'card');
  assert.equal(vi.hitTest(flat, at(300, 600), items)?.id, 'back');
  assert.equal(vi.hitTest(flat, at(-10, -10), items), null);
  const turned = projection({ yaw: -0.6, pitch: 0.2, spacing: 40 });
  const two = [items[0], { id: 'front', frame: rect(100, 100, 100, 100), level: 3, drawOrder: 1 }];
  assert.equal(vi.hitTest(turned, vi.project(vi.planeTransform(turned, 3), { x: 150, y: 150 })!, two)?.id, 'front');
  assert.equal(vi.hitTest(turned, vi.project(vi.planeTransform(turned, 0), { x: 150, y: 150 })!, two)?.id, 'back');
});

check('fitting puts the stack inside the canvas with a margin, keeping the angles', () => {
  const items = [0, 1, 2, 3].map((level) => ({ id: String(level), frame: rect(0, 0, 400, 800), level, drawOrder: level }));
  const view = { width: 600, height: 500 };
  for (const camera of [vi.FLAT, vi.EXPLODED, { ...vi.EXPLODED, yaw: 0.9, pitch: -0.4, spacing: 60, zoom: 7, panX: 300, panY: 9 }]) {
    const base = projection(camera, view);
    const fittedCamera = vi.fitted(base, items, 32);
    const box = vi.projectedBounds({ ...base, camera: fittedCamera }, items)!;
    assert.ok(box.x >= 32 - 1e-6 && box.y >= 32 - 1e-6);
    assert.ok(box.x + box.width <= view.width - 32 + 1e-6 && box.y + box.height <= view.height - 32 + 1e-6);
    assert.ok(Math.abs(box.width - (view.width - 64)) < 1e-6 || Math.abs(box.height - (view.height - 64)) < 1e-6);
    assert.ok(Math.abs(box.x + box.width / 2 - view.width / 2) < 1e-6 && Math.abs(box.y + box.height / 2 - view.height / 2) < 1e-6);
    assert.equal(fittedCamera.yaw, camera.yaw);
    assert.equal(fittedCamera.spacing, camera.spacing);
  }
});

check('zooming keeps the anchor still, and cameras stay in range', () => {
  const base = projection({ ...vi.EXPLODED, panX: 5, panY: 7 });
  const anchor = { x: 100, y: 300 };
  const point = vi.unproject(vi.planeTransform(base, 2), anchor)!;
  const camera = vi.zoomed(base, 3, anchor);
  assert.equal(camera.zoom, 3);
  close(vi.project(vi.planeTransform({ ...base, camera }, 2), point), anchor);

  const wild = vi.clampCamera({ yaw: 7, pitch: 3, spacing: 500, zoom: 100, panX: 0, panY: 0, perspective: 2 });
  assert.equal(wild.pitch, vi.PITCH_LIMIT);
  assert.equal(wild.zoom, vi.ZOOM_RANGE[1]);
  assert.equal(wild.spacing, vi.SPACING_RANGE[1]);
  assert.equal(wild.perspective, 1);
  assert.ok(Math.abs(wild.yaw) <= Math.PI);
  const halfway = vi.interpolateCamera(vi.FLAT, { yaw: 1, pitch: 0.5, spacing: 20, zoom: 3, panX: 0, panY: 0, perspective: 1 }, 0.5);
  assert.deepEqual(halfway, { yaw: 0.5, pitch: 0.25, spacing: 10, zoom: 2, panX: 0, panY: 0, perspective: 0.5 });
  const dragged = vi.dragCamera(vi.EXPLODED, 100, 50, false);
  assert.ok(Math.abs(dragged.yaw - (vi.EXPLODED.yaw + 1)) < 1e-9);
  assert.ok(Math.abs(dragged.pitch - (vi.EXPLODED.pitch - 0.5)) < 1e-9);
  assert.deepEqual(vi.dragCamera(vi.EXPLODED, 3, 4, true), { ...vi.EXPLODED, panX: 3, panY: 4 });
});

/** A PNG header of the given size. */
const png = (width: number, height: number) => {
  const bytes = new Uint8Array(33);
  bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52]);
  new DataView(bytes.buffer).setUint32(16, width);
  new DataView(bytes.buffer).setUint32(20, height);
  return bytes;
};

check('images are asked for in batches, only for views that draw, and matched by size', () => {
  const snapshot = vi.parseHierarchy(reply(JSON.stringify(HIERARCHY)));
  // The controller's view (a background) and the label draw; the window and plain views without a
  // background (the spinner is one) do not; the hidden button and its image only with hidden views
  // shown; the off-screen view never.
  assert.deepEqual(requested(snapshot, { showHidden: false, showClipped: false }), ['#3', '#5']);
  assert.deepEqual(requested(snapshot, { showHidden: true, showClipped: false }), ['#3', '#5', '#7', '#9']);
  assert.deepEqual(requested(snapshot, { showHidden: false, showClipped: false }, ['#3']), ['#5']);
  const many = Array.from({ length: 70 }, (_, index): vi.ImageRequest => ({ key: `#${index}`, viewId: index, withSubviews: index % 2 === 1 }));
  // Leaves are drawn with their subviews (LookinServer draws a layer alone only when it has
  // sublayers), the rest alone; each call takes at most 32.
  const batches = vi.imageBatches(many);
  assert.deepEqual(batches.map((batch) => [batch.ids.length, batch.withSubviews]), [[32, false], [32, true], [3, false], [3, true]]);
  assert.deepEqual(batches[0].ids.slice(0, 3), [0, 2, 4]);
  assert.deepEqual(batches[1].ids.slice(0, 3), [1, 3, 5]);
  assert.equal(batches[1].keys.get(3), '#3');

  assert.deepEqual(vi.pngSize(png(1206, 2622)), { width: 1206, height: 2622 });
  assert.equal(vi.pngSize(new Uint8Array(40)), null);
  // The host left the second image out of the reply: the third still finds its entry.
  const result = vi.parseImageReply(reply(
    `${JSON.stringify({
      images: [{ id: 3, image: 0, width: 800, height: 1600 }, { id: 5, image: 1, width: 4000, height: 4000 }, { id: 7, image: 2, width: 200, height: 88 }],
      failed: [{ id: 9, reason: 'LookinServer cannot draw it.' }],
      remaining: [11],
    })}\nAn image of 5000 KB was left out.`,
    { truncated: true, images: [{ mimeType: 'image/png', data: png(800, 1600) }, { mimeType: 'image/png', data: png(200, 88) }] },
  ));
  assert.deepEqual([...result.images], [[3, 0], [7, 1]]);
  assert.deepEqual(result.failed.sort(), [5, 9]);
  assert.deepEqual(result.remaining, [11]);
});

/** A screen with a card (a picture, a title and a button with its label) over a background. */
const CARD = {
  app: { name: 'Notes Demo', bundleId: 'com.example.Notes' },
  device: 'Test iPhone',
  screen: { width: 400, height: 800 },
  views: [
    view(1, null, ['UIWindow', 'UIView'], rect(0, 0, 400, 800)),
    view(3, 1, ['UIView'], rect(0, 0, 400, 800), { backgroundAlpha: 1 }),
    view(5, 3, ['UIView'], rect(20, 100, 360, 200), { backgroundAlpha: 1 }),
    view(7, 5, ['UIImageView', 'UIView'], rect(20, 100, 360, 100)),
    view(9, 5, ['UILabel', 'UIView'], rect(40, 220, 200, 30), { text: 'Groceries' }),
    view(11, 5, ['UIButton', 'UIControl', 'UIView'], rect(280, 220, 80, 40), { backgroundAlpha: 1 }),
    view(13, 11, ['UILabel', 'UIView'], rect(300, 230, 40, 20), { text: 'Open' }),
    view(15, 5, ['UIView'], rect(40, 260, 100, 20), { hidden: true, effectivelyHidden: true, backgroundAlpha: 1 }),
  ],
  total: 8,
  omitted: 0,
  hiddenLeftOut: 0,
};

check('a view closed in the outline is one item on the canvas, as on the Mac', () => {
  const snapshot = vi.parseHierarchy(reply(JSON.stringify(CARD)));
  const options = { showHidden: false, showClipped: false };
  const everything = new Set(['#1', '#3', '#5', '#11']);
  const open = vi.canvasScene(snapshot, { ...options, expanded: everything });
  assert.deepEqual(open.items.map((item) => item.id), ['#1', '#3', '#5', '#7', '#9', '#11', '#13']);
  assert.ok(open.items.every((item) => !item.grouped && item.fragments.length === 0));
  assert.deepEqual(vi.canvasScene(snapshot, options).items.map((item) => item.id), open.items.map((item) => item.id), 'with no outline every view is open');

  // The card closed: one item for it and all inside, on the plane the card was on.
  const closed = vi.canvasScene(snapshot, { ...options, expanded: new Set(['#1', '#3']) });
  assert.deepEqual(closed.items.map((item) => item.id), ['#1', '#3', '#5']);
  const card = closed.items[2];
  assert.equal(card.grouped, true);
  assert.deepEqual(card.frame, rect(20, 100, 360, 200));
  assert.deepEqual(card.fragments.map((fragment) => fragment.node.id), ['#5', '#7', '#9', '#11', '#13'], 'the hidden view is not part of the picture');
  assert.equal(card.level, open.items[2].level);
  assert.ok(closed.maxLevel < open.maxLevel, 'what is closed costs no level');
  assert.equal(closed.itemOf.get('#13'), '#5');
  assert.equal(closed.itemOf.get('#3'), '#3');
  assert.equal(closed.levels.get('#9'), card.level, 'a member is on its group’s plane');

  // Hidden views shown: the hidden one is in the group, dimmed.
  const withHidden = vi.canvasScene(snapshot, { showHidden: true, showClipped: false, expanded: new Set(['#1', '#3']) });
  assert.deepEqual(withHidden.items[2].fragments.filter((fragment) => fragment.dimmed).map((fragment) => fragment.node.id), ['#15']);

  // A leaf is never a group, whatever the outline says of it.
  const leaves = vi.canvasScene(snapshot, { ...options, expanded: new Set(['#1', '#3', '#5']) });
  assert.deepEqual(leaves.items.map((item) => [item.id, item.grouped]), [['#1', false], ['#3', false], ['#5', false], ['#7', false], ['#9', false], ['#11', true]]);
});

check('the canvas narrows to a focused view and leaves out what is hidden from it', () => {
  const snapshot = vi.parseHierarchy(reply(JSON.stringify(CARD)));
  const options = { showHidden: false, showClipped: false, expanded: new Set(['#1', '#3', '#5', '#11']) };
  const focused = vi.canvasScene(snapshot, { ...options, focusedId: '#5' });
  assert.deepEqual(focused.items.map((item) => item.id), ['#5', '#7', '#9', '#11', '#13']);
  assert.equal(focused.items[0].level, 0, 'the focused view is the bottom of the stack');
  // A focused view is open on the canvas even when the outline has it closed, and is drawn even when hidden.
  assert.deepEqual(vi.canvasScene(snapshot, { ...options, expanded: new Set(), focusedId: '#5' }).items.map((item) => [item.id, item.grouped]),
    [['#5', false], ['#7', false], ['#9', false], ['#11', true]]);
  assert.deepEqual(vi.canvasScene(snapshot, { ...options, focusedId: '#15' }).items.map((item) => item.id), ['#15']);
  assert.deepEqual(vi.canvasScene(snapshot, { ...options, focusedId: '#99' }).items.length, 7, 'a view that is gone narrows nothing');

  assert.equal(vi.focusHolds(snapshot, '#5', '#13'), true);
  assert.equal(vi.focusHolds(snapshot, '#5', '#5'), true);
  assert.equal(vi.focusHolds(snapshot, '#5', '#3'), false);
  assert.equal(vi.focusHolds(snapshot, null, '#3'), true);

  // Hidden from the canvas: the view and everything inside it.
  const without = vi.canvasScene(snapshot, { ...options, hiddenIds: new Set(['#11']) });
  assert.deepEqual(without.items.map((item) => item.id), ['#1', '#3', '#5', '#7', '#9']);
  // Inside a closed group it is left out of the pieces, and the group can no longer be one picture.
  const pieced = vi.canvasScene(snapshot, { ...options, expanded: new Set(['#1', '#3']), hiddenIds: new Set(['#11']) });
  assert.deepEqual(pieced.items[2].fragments.map((fragment) => fragment.node.id), ['#5', '#7', '#9']);
  assert.equal(pieced.items[2].pieced, true);
  assert.equal(pieced.itemOf.get('#13'), undefined);
});

check('a double-click opens a closed group, then focuses; Option-click opens everything inside', () => {
  const snapshot = vi.parseHierarchy(reply(JSON.stringify(CARD)));
  assert.deepEqual(vi.openCanvasItem(snapshot, new Set(['#1']), null, '#5'), { expand: '#5' });
  assert.deepEqual(vi.openCanvasItem(snapshot, new Set(['#1', '#5']), null, '#5'), { focus: '#5' });
  assert.deepEqual(vi.openCanvasItem(snapshot, new Set(), null, '#9'), { focus: '#9' }, 'a view with nothing inside');
  assert.deepEqual(vi.openCanvasItem(snapshot, new Set(), '#5', '#5'), { focus: '#5' });
  assert.equal(vi.openCanvasItem(snapshot, new Set(), null, '#99'), null);

  assert.deepEqual(vi.subtreeIds(snapshot, '#5'), ['#5', '#7', '#9', '#11', '#13', '#15']);
  assert.deepEqual([...vi.expandedRecursively(snapshot, new Set(['#1']), '#3', true)].sort(), ['#1', '#11', '#3', '#5']);
  assert.deepEqual([...vi.expandedRecursively(snapshot, new Set(['#1', '#3', '#5', '#11']), '#5', false)].sort(), ['#1', '#3']);
});

check('a closed group is asked for as one picture with its subviews', () => {
  const snapshot = vi.parseHierarchy(reply(JSON.stringify(CARD)));
  const options = { showHidden: false, showClipped: false };
  const closed = vi.canvasScene(snapshot, { ...options, expanded: new Set(['#1', '#3']) });
  const requests = vi.imageRequests(snapshot, closed, new Set());
  assert.deepEqual(requests, [
    { key: '#3', viewId: 3, withSubviews: false },
    { key: vi.groupImageKey('#5'), viewId: 5, withSubviews: true },
  ]);
  // Opened: the card's own picture and its members', the group's picture is not asked for again.
  const open = vi.canvasScene(snapshot, { ...options, expanded: new Set(['#1', '#3', '#5']) });
  assert.deepEqual(vi.imageRequests(snapshot, open, new Set(requests.map((request) => request.key))).map((request) => [request.key, request.withSubviews]),
    [['#5', false], ['#7', true], ['#9', true], [vi.groupImageKey('#11'), true]]);
  // With a member hidden from the canvas, or when LookinServer cannot draw the group, its pieces.
  const pieced = vi.canvasScene(snapshot, { ...options, expanded: new Set(['#1', '#3']), hiddenIds: new Set(['#11']) });
  assert.deepEqual(vi.imageRequests(snapshot, pieced, new Set(['#3'])).map((request) => request.key), ['#5', '#7', '#9']);
  // A view's own picture and its group's never share a call.
  const batches = vi.imageBatches([
    { key: '#7', viewId: 7, withSubviews: true }, { key: vi.groupImageKey('#7'), viewId: 7, withSubviews: true },
  ]);
  assert.deepEqual(batches.map((batch) => [...batch.keys.values()]), [['#7'], [vi.groupImageKey('#7')]]);
});

check('the stack opens no deeper than a part of the screen, as on the Mac', () => {
  const screen = { width: 400, height: 800 };
  assert.equal(vi.defaultSpacing(1, screen), vi.EXPLODED.spacing);
  assert.equal(vi.defaultSpacing(5, screen), vi.EXPLODED.spacing, 'a short stack takes the camera’s spread');
  assert.equal(vi.defaultSpacing(41, screen), 12, '0.6 of 800 over 40 gaps');
  assert.equal(vi.defaultSpacing(400, screen), vi.MINIMUM_SPACING);
});

check('Option measures from the selected view to another', () => {
  const lengths = (lines: vi.MeasureLine[]) => lines.map((line) => [line.axis, line.distance]);
  const selected = rect(100, 100, 100, 50);
  // Apart on both axes: the gap between the nearest edges, through the selected view's middle.
  const apart = vi.measureDistances(selected, rect(250, 200, 40, 40));
  assert.deepEqual(lengths(apart), [['horizontal', 50], ['vertical', 50]]);
  assert.deepEqual([apart[0].from, apart[0].to], [{ x: 200, y: 125 }, { x: 250, y: 125 }]);
  assert.deepEqual([apart[1].from, apart[1].to], [{ x: 150, y: 150 }, { x: 150, y: 200 }]);
  // To the left on the same row: one gap, drawn where the two share the row.
  const beside = vi.measureDistances(selected, rect(20, 110, 60, 20));
  assert.deepEqual(lengths(beside), [['horizontal', 20], ['vertical', 10], ['vertical', 20]]);
  assert.deepEqual([beside[0].from, beside[0].to], [{ x: 80, y: 120 }, { x: 100, y: 120 }]);
  // Inside its container: the inset on each side.
  const inside = vi.measureDistances(selected, rect(0, 0, 400, 800));
  assert.deepEqual(lengths(inside), [['horizontal', 100], ['horizontal', 200], ['vertical', 100], ['vertical', 650]]);
  assert.deepEqual([inside[0].from, inside[0].to], [{ x: 0, y: 125 }, { x: 100, y: 125 }]);
  assert.deepEqual([inside[3].from, inside[3].to], [{ x: 150, y: 150 }, { x: 150, y: 800 }]);
  // Edges that line up measure nothing.
  assert.deepEqual(lengths(vi.measureDistances(selected, rect(100, 100, 100, 80))), [['vertical', 30]]);
  assert.deepEqual(vi.measureDistances(selected, selected), []);
});

let failures = 0;
for (const { name, body } of checks) {
  try {
    await body();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.log(`FAIL ${name}\n     ${(error as Error).stack?.split('\n').join('\n     ')}`);
  }
}
console.log(`${checks.length - failures} of ${checks.length} checks passed`);
process.exit(failures ? 1 : 0);
