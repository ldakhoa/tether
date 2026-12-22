// Checks visual-review helpers (`Web/src/lib/review.ts`) under Node without a browser.
//
//   node Packages/TetherRemote/Tests/Web/web-review.test.ts

import assert from 'node:assert/strict';
import * as review from '../../Web/src/lib/review.ts';
import * as tools from '../../Web/src/lib/tools.ts';
import * as agents from '../../Web/src/lib/agents.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

const reply = (text: string, extra = {}) => ({
  type: 'tool' as const,
  text,
  images: [],
  isError: false,
  truncated: false,
  ...extra,
});

check('Duo review skips the hidden inner canvas after folding to the cover', () => {
  let exports = 0;
  const canvas = {
    hidden: true, width: 1902, height: 1338,
    toDataURL: () => { exports++; return 'data:image/png;base64,inner'; },
  };
  assert.equal(review.captureReviewCanvas(canvas), null);
  assert.equal(exports, 0);
  canvas.hidden = false;
  assert.equal(review.captureReviewCanvas(canvas), 'data:image/png;base64,inner');
  assert.equal(exports, 1);
  assert.equal(review.captureReviewCanvas({ ...canvas, width: 0 }), null);
  assert.equal(review.captureReviewCanvas({ ...canvas, toDataURL: () => { throw new Error(); } }), null);
});

const REF_SNAPSHOT = {
  screen: { width: 402, height: 874 },
  elements: [
    { ref: '@e1', role: 'Group', label: 'Root', frame: { x: 0, y: 0, width: 402, height: 874 }, enabled: true },
    { ref: '@e2', role: 'StaticText', label: 'Total, $384', identifier: 'total', frame: { x: 20, y: 700, width: 362, height: 26 }, enabled: true },
    { ref: '@e3', role: 'Button', label: 'Reserve', identifier: 'reserve', frame: { x: 20, y: 742, width: 362, height: 52 }, enabled: true },
  ],
};

check('parses describe_ui ref snapshots and snaps to the smallest non-root element', () => {
  const { screen, elements } = review.parseRefElements(reply(JSON.stringify(REF_SNAPSHOT)));
  assert.deepEqual(screen, { width: 402, height: 874 });
  assert.equal(elements.length, 3);

  const hit = review.elementAtPoint(elements, screen, { x: 100, y: 760 });
  assert.equal(hit?.ref, '@e3');

  const boxHits = review.elementsOverlappingRect(elements, screen, { x: 16, y: 696, width: 370, height: 100 });
  assert.deepEqual(boxHits.map((e) => e.ref), ['@e2', '@e3']);
});

check('adds shapes, appends extra regions, renumbers on delete, and remaps linked notes', () => {
  const { screen, elements } = review.parseRefElements(reply(JSON.stringify(REF_SNAPSHOT)));
  const s1: review.ReviewShape = { kind: 'rect', frame: { x: 18, y: 698, width: 366, height: 30 }, color: '#ff3b30' };
  const e1 = review.matchedElementsForShape(s1, elements, screen, true);
  let state = review.addShapeToNotes([], s1, e1, null, () => 'n1');
  assert.equal(state.notes.length, 1);
  assert.deepEqual(state.notes[0].elements.map((e) => e.ref), ['@e2']);

  // Append a second region to n1.
  const s2: review.ReviewShape = { kind: 'rect', frame: { x: 18, y: 740, width: 366, height: 56 }, color: '#ff3b30' };
  const e2 = review.matchedElementsForShape(s2, elements, screen, true);
  state = review.addShapeToNotes(state.notes, s2, e2, 'n1');
  assert.equal(state.notes.length, 1);
  assert.equal(state.notes[0].shapes.length, 2);
  assert.deepEqual(state.notes[0].elements.map((e) => e.ref), ['@e2', '@e3']);

  // Add notes #2 and #3 linked to #2, then delete #1.
  state = review.addShapeToNotes(state.notes, { kind: 'arrow', from: { x: 10, y: 10 }, to: { x: 50, y: 760 }, color: '#0a84ff' }, [], null, () => 'n2');
  state = review.addShapeToNotes(state.notes, { kind: 'text', at: { x: 50, y: 710 }, text: 'Same here', color: '#ff9f0a' }, [], null, () => 'n3');
  state.notes[2].linkedNotes = [2];

  const afterDelete = review.deleteAndRenumberNotes(state.notes, 'n1');
  assert.deepEqual(afterDelete.map((n) => n.number), [1, 2]);
  assert.deepEqual(afterDelete[1].linkedNotes, [1]);
});

check('builds save_review arguments and copy-as-prompt markdown', () => {
  const notes: review.DraftReviewNote[] = [
    {
      id: 'n1',
      number: 1,
      kind: 'bug',
      text: 'Put price on button',
      shapes: [{ kind: 'rect', frame: { x: 20, y: 742, width: 362, height: 52 }, color: '#ff3b30' }],
      elements: [{ ref: '@e3', role: 'Button', label: 'Reserve', frame: { x: 20, y: 742, width: 362, height: 52 } }],
      linkedNotes: [],
    },
  ];
  const args = review.buildSaveReviewArgs({
    requestId: 'req-42',
    prompt: 'Check Reserve',
    title: 'Booking',
    notes,
  });
  assert.equal(args.request_id, 'req-42');
  assert.equal(args.outcome, 'submitted');
  assert.equal(args.format, 'json');
  assert.equal((args.notes as unknown[]).length, 1);
  assert.equal('edit_token' in args, false);

  const md = review.formatCopyPrompt({
    reviewId: 'r7',
    deviceName: 'iPhone 17 Pro',
    screenTitle: 'Booking',
    notes,
  });
  assert.match(md, /Review r7 · iPhone 17 Pro · Booking · 1 note/);
  assert.match(md, /① bug {2}@e3 Button “Reserve”/);
  assert.match(md, /"Put price on button"/);

  // Element anchor formatting accepts both `ref` (describe_ui) and `reference` (Rust ElementAnchor)
  // and omits the prefix cleanly instead of printing "undefined" when absent.
  assert.equal(
    review.elementChipTitle({ reference: '@e7', role: 'Button', label: 'Contacts', frame: { x: 0, y: 0, width: 40, height: 40 } }),
    '@e7 Button “Contacts”',
  );
  assert.equal(
    review.elementChipTitle({ role: 'Button', label: 'Files', frame: { x: 0, y: 0, width: 40, height: 40 } }),
    'Button “Files”',
  );

  // Edit / delete / note-status wire args require an exact edit_token and refuse absent tokens.
  const editArgs = review.buildSaveReviewArgs({ reviewId: 'r7', editToken: 'tok-7', notes });
  assert.equal(editArgs.review_id, 'r7');
  assert.equal(editArgs.edit_token, 'tok-7');
  assert.throws(() => review.buildSaveReviewArgs({ reviewId: 'r7', notes }), /Refresh/i);
  assert.throws(() => review.buildSaveReviewArgs({ reviewId: 'r7', editToken: '   ', notes }), /Refresh/i);
  assert.equal('edit_token' in review.buildSaveReviewArgs({ notes, editToken: 'tok-ignored' }), false);

  assert.deepEqual(review.buildDeleteReviewArgs('r7', 'tok-7'), {
    review_id: 'r7',
    edit_token: 'tok-7',
    remove: true,
  });
  assert.throws(() => review.buildDeleteReviewArgs('r7', null), /Refresh/i);

  assert.deepEqual(review.buildNoteStatusArgs('r7', 1, 'open', 'tok-7', 'Still clipped'), {
    review_id: 'r7',
    edit_token: 'tok-7',
    format: 'json',
    note_status: { note: 1, status: 'open', comment: 'Still clipped' },
  });
  assert.throws(() => review.buildNoteStatusArgs('r7', 1, 'accepted', ''), /Refresh/i);
});

check('parses list_reviews and get_review replies and exposes Review tab when save_review is offered', () => {
  const list = review.parseReviewList(
    reply(
      JSON.stringify({
        reviews: [
          {
            id: 'r1',
            createdAt: '2026-12-13T00:00:00Z',
            deviceId: 'SIM-1',
            deviceName: 'iPhone 17 Pro',
            deviceKind: 'simulator',
            outcome: 'submitted',
            screenCount: 1,
            noteCount: 2,
            openNotes: 1,
            resolvedNotes: 1,
            acceptedNotes: 0,
            needsUserNotes: 0,
            firstScreenFile: 'screen-1-marked.png',
            previewText: 'Fix Watch icon alignment',
            editToken: 'tok-list-1',
          },
        ],
        pending: [
          {
            id: 'req-1',
            deviceId: 'SIM-1',
            deviceName: 'iPhone 17 Pro',
            client: 'Claude Code',
            message: 'Check Total line',
            createdAt: '2026-12-13T00:01:00Z',
          },
        ],
      }),
    ),
  );
  assert.equal(list.reviews.length, 1);
  assert.equal(list.reviews[0].editToken, 'tok-list-1');
  assert.equal(review.reviewSummaryTitle(list.reviews[0]), 'Fix Watch icon alignment');
  assert.equal(review.formatRelativeReviewTime('2026-12-13T00:00:00Z', Date.parse('2026-12-13T00:05:00Z')), '5m ago');
  assert.equal(list.pending.length, 1);
  assert.equal(list.pending[0].client, 'Claude Code');

  const detail = review.parseReviewDetail(
    reply(
      JSON.stringify({
        id: 'r1',
        createdAt: '2026-12-13T00:00:00Z',
        deviceId: 'SIM-1',
        deviceName: 'iPhone 17 Pro',
        deviceKind: 'simulator',
        outcome: 'submitted',
        editToken: 'tok-detail-1',
        inlineImages: ['screen-1-marked.png'],
        notes: [
          {
            number: 1,
            screenIndex: 1,
            kind: 'change',
            text: 'Fix icon',
            status: 'open',
            shapes: [],
            elements: [{ reference: '@e2', role: 'Button', label: 'Contacts', frame: { x: 0, y: 0, width: 40, height: 40 } }],
            linkedNotes: [],
          },
        ],
      }),
      { images: [{ mimeType: 'image/png', data: new Uint8Array([137, 80, 78, 71]) }] },
    ),
  );
  assert.equal(detail?.id, 'r1');
  assert.equal(detail?.editToken, 'tok-detail-1');
  assert.equal(detail?.notes[0].elements[0].ref, '@e2');
  assert.ok(detail?.imagesByFile?.['screen-1-marked.png']?.startsWith('data:image/png;base64,'));

  assert.ok(tools.availableTabs([{ name: 'save_review', title: 'Save visual review' }]).includes('review'));
});

check('finds the agent request_review call waiting on the selected device', () => {
  const entry = (over: Record<string, unknown>) => ({
    id: 'a1', tool: 'request_review', summary: '', deviceId: 'D1', startedAtMs: 0,
    outcome: 'running', byThisClient: false, ...over,
  });
  const state = (entries: unknown[]) => ({ ...agents.NO_AGENTS, entries }) as agents.AgentsState;
  assert.equal(review.runningReviewRequest(state([entry({})]), 'D1'), 'a1');
  assert.equal(review.runningReviewRequest(state([entry({})]), 'D2'), null);
  assert.equal(review.runningReviewRequest(state([entry({})]), null), null);
  assert.equal(review.runningReviewRequest(state([entry({ outcome: 'succeeded' })]), 'D1'), null);
  assert.equal(review.runningReviewRequest(state([entry({ tool: 'tap' })]), 'D1'), null);
  assert.equal(review.runningReviewRequest(state([entry({ byThisClient: true })]), 'D1'), null);

  // Track every running request_review id on the device so ending one of two calls is detected.
  const reviewApi = review as Record<string, unknown>;
  assert.equal(typeof reviewApi.runningReviewRequestIds, 'function');
  const runningIds = reviewApi.runningReviewRequestIds as (s: agents.AgentsState, d: string | null) => string[];
  assert.deepEqual(runningIds(state([entry({ id: 'a2' }), entry({ id: 'a1' })]), 'D1'), ['a1', 'a2']);
  assert.deepEqual(
    runningIds(state([entry({ id: 'a2' }), entry({ id: 'a1', outcome: 'failed' })]), 'D1'),
    ['a2'],
  );
  assert.deepEqual(runningIds(state([entry({ id: 'a1', deviceId: 'D2' })]), 'D1'), []);
  assert.deepEqual(runningIds(state([entry({ id: 'a1' })]), null), []);
});

check('reads Rust clientName requester labels and falls back to legacy client or Agent', () => {
  const reviewApi = review as Record<string, unknown>;
  assert.equal(typeof reviewApi.pendingRequesterName, 'function');
  const requesterName = reviewApi.pendingRequesterName as (req: review.PendingReviewRequest) => string;

  const list = review.parseReviewList(
    reply(
      JSON.stringify({
        reviews: [],
        pending: [
          {
            id: 'req-alpha',
            deviceId: 'SIM-1',
            deviceName: 'Test Phone',
            clientName: 'Client Alpha',
            message: 'Check checkout spacing',
            createdAt: '2026-12-20T00:01:00Z',
          },
          {
            id: 'req-beta',
            deviceId: 'SIM-1',
            deviceName: 'Test Phone',
            clientName: '  Client Beta  ',
            message: 'Check checkout spacing',
            createdAt: '2026-12-20T00:02:00Z',
          },
          {
            id: 'req-legacy',
            deviceId: 'SIM-1',
            deviceName: 'Test Phone',
            client: 'Legacy Client',
            message: 'Legacy prompt',
            createdAt: '2026-12-20T00:03:00Z',
          },
          {
            id: 'req-anon',
            deviceId: 'SIM-1',
            deviceName: 'Test Phone',
            clientName: '   ',
            message: 'Anonymous prompt',
            createdAt: '2026-12-20T00:04:00Z',
          },
        ],
      }),
    ),
  );
  assert.equal(list.pending.length, 4);
  assert.equal((list.pending[0] as unknown as Record<string, unknown>).clientName, 'Client Alpha');
  assert.equal(list.pending[0].client, 'Client Alpha');
  assert.equal(requesterName(list.pending[0]), 'Client Alpha');
  assert.equal(requesterName(list.pending[1]), 'Client Beta');
  assert.notEqual(requesterName(list.pending[0]), requesterName(list.pending[1]));
  assert.equal(requesterName(list.pending[2]), 'Legacy Client');
  assert.equal(requesterName(list.pending[3]), 'Agent');
});

let failed = 0;
for (const { name, body } of checks) {
  try {
    await body();
    console.log(`ok - ${name}`);
  } catch (error) {
    failed += 1;
    console.error(`FAIL - ${name}`);
    console.error(error);
  }
}
if (failed > 0) process.exit(1);
console.log(`${checks.length} checks passed`);
