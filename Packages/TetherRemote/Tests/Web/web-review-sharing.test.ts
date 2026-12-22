// Checks paired-browser visual review sharing choices: Copy Prompt context filtering and
// screenshot/crop thumbnail isolation across sharing transitions.
//
//   node --test Packages/TetherRemote/Tests/Web/web-review-sharing.test.ts

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import * as agents from '../../Web/src/lib/agents.ts';
import * as review from '../../Web/src/lib/review.ts';
import { RemoteRequestError } from '../../Web/src/types.ts';
import type {
  DraftReviewNote,
  ReviewContextOptions,
  ReviewSummaryRecord,
  SavedReviewRecord,
} from '../../Web/src/lib/review.ts';

const REVIEW_TAB_SOURCE = readFileSync(
  new URL('../../Web/src/components/ReviewTab.tsx', import.meta.url),
  'utf8',
);
const REVIEW_OVERLAY_SOURCE = readFileSync(
  new URL('../../Web/src/components/ReviewOverlay.tsx', import.meta.url),
  'utf8',
);
const APP_SOURCE = readFileSync(
  new URL('../../Web/src/App.tsx', import.meta.url),
  'utf8',
);
const TOOLS_PANEL_SOURCE = readFileSync(
  new URL('../../Web/src/components/ToolsPanel.tsx', import.meta.url),
  'utf8',
);
const TYPES_SOURCE = readFileSync(
  new URL('../../Web/src/types.ts', import.meta.url),
  'utf8',
);

const PNG_SCREEN_RAW = new Uint8Array([137, 80, 78, 71, 0, 0, 0, 1]);
const PNG_SCREEN_1 = new Uint8Array([137, 80, 78, 71, 1, 1, 1, 1]);
const PNG_SCREEN_2 = new Uint8Array([137, 80, 78, 71, 2, 2, 2, 2]);
const PNG_CROP_BEFORE = new Uint8Array([137, 80, 78, 71, 9, 9, 9, 1]);
const PNG_CROP_AFTER = new Uint8Array([137, 80, 78, 71, 9, 9, 9, 2]);

const SCREEN_RAW_URL = review.bytesToDataUrl(PNG_SCREEN_RAW);
const SCREEN_1_URL = review.bytesToDataUrl(PNG_SCREEN_1);
const SCREEN_2_URL = review.bytesToDataUrl(PNG_SCREEN_2);
const CROP_BEFORE_URL = review.bytesToDataUrl(PNG_CROP_BEFORE);
const CROP_AFTER_URL = review.bytesToDataUrl(PNG_CROP_AFTER);

const DEVICE_A = '00000000-0000-0000-0000-00000000A001';
const DEVICE_B = '00000000-0000-0000-0000-00000000A002';

const reply = (payload: Record<string, unknown>, images: Array<{ mimeType: string; data: Uint8Array }> = []) => ({
  type: 'tool' as const,
  text: JSON.stringify(payload),
  images,
  isError: false,
  truncated: false,
});

function sampleDraftNotes(): DraftReviewNote[] {
  return [
    {
      id: 'n1',
      number: 1,
      kind: 'bug',
      text: 'Primary CTA clips on narrow widths',
      shapes: [{ kind: 'rect', frame: { x: 20, y: 742, width: 362, height: 52 }, color: '#ff3b30' }],
      elements: [
        {
          ref: '@e3',
          role: 'Button',
          label: 'Reserve',
          identifier: 'reserve_cta',
          frame: { x: 20, y: 742, width: 362, height: 52 },
        },
        {
          reference: '@e9',
          role: 'TextField',
          identifier: 'promo_code_input',
          frame: { x: 20, y: 680, width: 362, height: 44 },
        },
      ],
      linkedNotes: [2],
    },
    {
      id: 'n2',
      number: 2,
      kind: 'question',
      text: 'Should this stay visible here?',
      shapes: [],
      elements: [
        {
          ref: '@e12',
          role: 'StaticText',
          label: 'Total, $384',
          identifier: 'checkout_total',
          frame: { x: 20, y: 620, width: 200, height: 24 },
        },
      ],
      linkedNotes: [],
    },
  ];
}

function makeSummary(overrides: Partial<ReviewSummaryRecord> = {}): ReviewSummaryRecord {
  return {
    id: 'r1',
    createdAt: '2026-12-20T00:00:00Z',
    updatedAt: '2026-12-20T00:00:00Z',
    editToken: 'tok-1',
    deviceId: DEVICE_A,
    deviceName: 'Test iPhone',
    deviceKind: 'simulator',
    outcome: 'submitted',
    screenCount: 1,
    noteCount: 1,
    openNotes: 1,
    resolvedNotes: 0,
    acceptedNotes: 0,
    needsUserNotes: 0,
    firstScreenFile: 'screen-1-marked.png',
    previewText: 'Check spacing',
    ...overrides,
  };
}

interface DetailOptions {
  id?: string;
  deviceId?: string;
  updatedAt?: string;
  editToken?: string | null;
  context?: ReviewContextOptions;
  imageFile?: string | null;
  markedImageFile?: string | null;
  cropFile?: string | null;
  afterCropFile?: string | null;
  inlineImages?: string[];
  images?: Array<{ mimeType: string; data: Uint8Array }>;
  noteStatus?: string;
  noteScreenIndex?: number;
  extraScreens?: number;
}

function detailPayload(options: DetailOptions): Record<string, unknown> {
  const ctx = options.context ?? review.DEFAULT_REVIEW_CONTEXT;
  const payload: Record<string, unknown> = {
    id: options.id ?? 'r1',
    createdAt: '2026-12-20T00:00:00Z',
    updatedAt: options.updatedAt ?? '2026-12-20T00:00:00Z',
    editToken: options.editToken !== undefined ? options.editToken : 'tok-1',
    deviceId: options.deviceId ?? DEVICE_A,
    deviceName: 'Test iPhone',
    deviceKind: 'simulator',
    outcome: 'submitted',
    context: ctx,
    screens: [
      {
        index: 1,
        title: 'Checkout',
        size: { width: 402, height: 874 },
        scale: 3,
        imageFile: options.imageFile !== undefined ? options.imageFile : (ctx.includeScreenshot ? 'screen-1.png' : null),
        markedImageFile:
          options.markedImageFile !== undefined
            ? options.markedImageFile
            : (ctx.includeScreenshot ? 'screen-1-marked.png' : null),
        elements: [],
      },
    ],
    notes: [
      {
        number: 1,
        screenIndex: options.noteScreenIndex ?? 1,
        kind: 'change',
        text: 'Tighten padding',
        status: options.noteStatus ?? 'resolved',
        shapes: [{ kind: 'rect', frame: { x: 20, y: 742, width: 362, height: 52 }, color: '#ff3b30' }],
        elements: ctx.includeElements
          ? [{ reference: '@e3', role: 'Button', label: 'Reserve', identifier: 'reserve_cta', frame: { x: 20, y: 742, width: 362, height: 52 } }]
          : [],
        linkedNotes: [],
        cropFile: options.cropFile !== undefined ? options.cropFile : (ctx.includeCrops ? 'note-1.png' : null),
        resolution: {
          summary: 'Updated padding',
          resolvedBy: 'Agent',
          afterCropFile:
            options.afterCropFile !== undefined ? options.afterCropFile : (ctx.includeCrops ? 'note-1-after.png' : null),
        },
      },
    ],
  };
  for (let extra = 0; extra < (options.extraScreens ?? 0); extra += 1) {
    (payload.screens as Array<Record<string, unknown>>).push({
      index: extra + 2,
      title: `Screen ${extra + 2}`,
      size: { width: 402, height: 874 },
      scale: 3,
      imageFile: `screen-${extra + 2}.png`,
      markedImageFile: `screen-${extra + 2}-marked.png`,
      elements: [],
    });
  }
  if (options.inlineImages) {
    payload.inlineImages = options.inlineImages;
  }
  return payload;
}

function makeDetail(options: DetailOptions): SavedReviewRecord {
  const parsed = review.parseReviewDetail(reply(detailPayload(options), options.images ?? []));
  assert.ok(parsed, 'expected parsed review detail');
  return parsed;
}

test('Copy Prompt preserves shared elements when Elements is enabled and by default', () => {
  const notes = sampleDraftNotes();

  const defaultPrompt = review.formatCopyPrompt({
    deviceName: 'Test iPhone',
    prompt: 'Check checkout',
    notes,
  });
  assert.match(defaultPrompt, /① bug {2}@e3 Button “Reserve”, @e9 TextField #promo_code_input · linked to ②/);
  assert.match(defaultPrompt, /② question {2}@e12 StaticText “Total, \$384”/);
  assert.match(defaultPrompt, /"Primary CTA clips on narrow widths"/);

  const enabledPrompt = review.formatCopyPrompt({
    deviceName: 'Test iPhone',
    prompt: 'Check checkout',
    notes,
    context: {
      includeScreenshot: false,
      includeCrops: false,
      includeElements: true,
      includeNetwork: true,
      includeLogs: true,
    },
  });
  assert.equal(enabledPrompt, defaultPrompt);
});

test('Copy Prompt removes excluded element refs, roles, labels, and identifiers when Elements is disabled', () => {
  const notes = sampleDraftNotes();
  const disabledContext: ReviewContextOptions = {
    includeScreenshot: true,
    includeCrops: true,
    includeElements: false,
    includeNetwork: false,
    includeLogs: false,
  };

  const prompt = review.formatCopyPrompt({
    reviewId: 'r4',
    deviceName: 'Test iPhone',
    screenTitle: 'Checkout',
    prompt: 'Check checkout',
    notes,
    context: disabledContext,
  });

  assert.match(prompt, /Review r4 · Test iPhone · Checkout · 2 notes/);
  assert.match(prompt, /Context: "Check checkout"/);
  assert.match(prompt, /① bug {2}region \(20,742 362×52\) · linked to ②/);
  assert.match(prompt, /"Primary CTA clips on narrow widths"/);
  assert.match(prompt, /② question {2}screen/);
  assert.match(prompt, /"Should this stay visible here\?"/);

  for (const forbidden of [
    '@e3',
    '@e9',
    '@e12',
    'Reserve',
    'reserve_cta',
    'promo_code_input',
    'Total, $384',
    'checkout_total',
    'Button',
    'TextField',
    'StaticText',
  ]) {
    assert.ok(!prompt.includes(forbidden), `expected disabled-elements prompt to omit ${forbidden}, got:\n${prompt}`);
  }

  // Re-enabling Elements on the same draft notes preserves the snapped elements.
  const reenabledPrompt = review.formatCopyPrompt({
    reviewId: 'r4',
    deviceName: 'Test iPhone',
    screenTitle: 'Checkout',
    prompt: 'Check checkout',
    notes,
    context: { ...disabledContext, includeElements: true },
  });
  assert.match(reenabledPrompt, /@e3 Button “Reserve”, @e9 TextField #promo_code_input/);
  assert.match(reenabledPrompt, /@e12 StaticText “Total, \$384”/);
});

test('ReviewTab passes draft and saved review context into formatCopyPrompt', () => {
  const draftMatch = REVIEW_TAB_SOURCE.match(/async function handleCopyDraft\(\)\s*\{[\s\S]*?\n  \}/);
  assert.ok(draftMatch, 'expected handleCopyDraft in ReviewTab.tsx');
  assert.match(draftMatch[0], /formatCopyPrompt\(\{[\s\S]*\bcontext\b[\s\S]*\}\)/);

  const savedMatch = REVIEW_TAB_SOURCE.match(/async function handleCopySaved\([^)]*\)\s*\{[\s\S]*?\n  \}/);
  assert.ok(savedMatch, 'expected handleCopySaved in ReviewTab.tsx');
  assert.match(savedMatch[0], /formatCopyPrompt\(\{[\s\S]*context:\s*review\.context[\s\S]*\}\)/);
});

test('screen preview and thumbnail helpers never advertise a note crop as a screenshot', () => {
  // Screenshot OFF, Crops ON: server omits screen filenames and returns only note crops inline.
  const cropOnly = makeDetail({
    context: {
      includeScreenshot: false,
      includeCrops: true,
      includeElements: false,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['note-1.png', 'note-1-after.png'],
    images: [
      { mimeType: 'image/png', data: PNG_CROP_BEFORE },
      { mimeType: 'image/png', data: PNG_CROP_AFTER },
    ],
  });

  assert.equal(cropOnly.screens?.[0]?.imageFile, '');
  assert.equal(cropOnly.screens?.[0]?.markedImageFile, null);
  assert.equal(review.screenPreviewImage(cropOnly, cropOnly.screens?.[0]), null);
  assert.equal(review.reviewThumbnailEntry(cropOnly), null);
  assert.deepEqual(review.noteCropImages(cropOnly, cropOnly.notes[0]), {
    before: CROP_BEFORE_URL,
    after: CROP_AFTER_URL,
  });

  // Even when inlineImages names are omitted in a reply with Screenshot OFF, the first image is
  // never mapped to an empty or screen filename.
  const unnamedCropOnly = makeDetail({
    context: {
      includeScreenshot: false,
      includeCrops: true,
      includeElements: false,
      includeNetwork: false,
      includeLogs: false,
    },
    images: [{ mimeType: 'image/png', data: PNG_CROP_BEFORE }],
  });
  assert.equal(unnamedCropOnly.imagesByFile?.[''], undefined);
  assert.equal(unnamedCropOnly.imagesByFile?.['null'], undefined);
  assert.equal(review.screenPreviewImage(unnamedCropOnly, unnamedCropOnly.screens?.[0]), null);
  assert.equal(review.reviewThumbnailEntry(unnamedCropOnly), null);

  // Screenshot ON, Crops OFF: screen preview and thumbnail resolve to the screen; crops stay empty.
  const screenOnly = makeDetail({
    context: {
      includeScreenshot: true,
      includeCrops: false,
      includeElements: true,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['screen-1-marked.png'],
    images: [{ mimeType: 'image/png', data: PNG_SCREEN_1 }],
  });
  assert.equal(review.screenPreviewImage(screenOnly, screenOnly.screens?.[0]), SCREEN_1_URL);
  assert.deepEqual(review.reviewThumbnailEntry(screenOnly), {
    file: 'screen-1-marked.png',
    dataUrl: SCREEN_1_URL,
  });
  assert.deepEqual(review.noteCropImages(screenOnly, screenOnly.notes[0]), {});

  // Screenshot ON but marked/raw screen files missing from imagesByFile while a note crop exists:
  // still must not fall back to the crop.
  const missingScreenWithCrop = makeDetail({
    context: {
      includeScreenshot: true,
      includeCrops: true,
      includeElements: true,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['note-1.png'],
    images: [{ mimeType: 'image/png', data: PNG_CROP_BEFORE }],
  });
  assert.equal(review.screenPreviewImage(missingScreenWithCrop, missingScreenWithCrop.screens?.[0]), null);
  assert.equal(review.reviewThumbnailEntry(missingScreenWithCrop), null);

  // Retaining images across status updates drops excluded screenshots when Screenshot is turned off.
  const prevImages = {
    'screen-1-marked.png': SCREEN_1_URL,
    'note-1.png': CROP_BEFORE_URL,
    'note-1-after.png': CROP_AFTER_URL,
  };
  assert.deepEqual(review.retainReviewImages(cropOnly, prevImages), {
    'note-1.png': CROP_BEFORE_URL,
    'note-1-after.png': CROP_AFTER_URL,
  });
  assert.deepEqual(review.retainReviewImages(screenOnly, prevImages), {
    'screen-1-marked.png': SCREEN_1_URL,
  });
});

test('ReviewThumbnailCache isolates crops and evicts stale list thumbnails when sharing choices change', () => {
  const cache = new review.ReviewThumbnailCache();

  // 1. Screenshot OFF + Crops ON from the start: never fetches and never caches the crop.
  const summaryNoShot = makeSummary({ firstScreenFile: null, screenCount: 1 });
  const detailCropOnly = makeDetail({
    context: {
      includeScreenshot: false,
      includeCrops: true,
      includeElements: false,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['note-1.png'],
    images: [{ mimeType: 'image/png', data: PNG_CROP_BEFORE }],
  });

  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryNoShot), false);
  assert.equal(cache.getForSummary(DEVICE_A, summaryNoShot), undefined);
  assert.equal(cache.syncFromDetail(DEVICE_A, detailCropOnly), false);
  assert.equal(cache.getForSummary(DEVICE_A, summaryNoShot), undefined);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryNoShot), false);

  // 2. Screenshot ON caches the marked screen thumbnail and avoids redundant fetches.
  const summaryShotOn = makeSummary({
    updatedAt: '2026-12-20T00:01:00Z',
    firstScreenFile: 'screen-1-marked.png',
  });
  const detailShotOn = makeDetail({
    updatedAt: '2026-12-20T00:01:00Z',
    context: {
      includeScreenshot: true,
      includeCrops: true,
      includeElements: true,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['screen-1-marked.png', 'note-1.png'],
    images: [
      { mimeType: 'image/png', data: PNG_SCREEN_1 },
      { mimeType: 'image/png', data: PNG_CROP_BEFORE },
    ],
  });

  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryShotOn), true);
  assert.equal(cache.syncFromDetail(DEVICE_A, detailShotOn), true);
  assert.equal(cache.getForSummary(DEVICE_A, summaryShotOn), SCREEN_1_URL);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryShotOn), false);

  // 3. Screenshot turned OFF with the SAME updatedAt: list lookup hides it immediately and
  // reconcileSummaries evicts the stale cached screenshot.
  const summaryTurnedOffSameTs = makeSummary({
    updatedAt: '2026-12-20T00:01:00Z',
    firstScreenFile: null,
  });
  assert.equal(cache.getForSummary(DEVICE_A, summaryTurnedOffSameTs), undefined);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryTurnedOffSameTs), false);
  assert.equal(cache.reconcileSummaries(DEVICE_A, [summaryTurnedOffSameTs]), true);
  assert.equal(cache.getForSummary(DEVICE_A, summaryShotOn), undefined);

  // 4. Re-seed with Screenshot ON, then open detail after Screenshot is turned OFF (Crops ON):
  // syncFromDetail evicts the stale screenshot and never replaces it with the crop.
  assert.equal(cache.syncFromDetail(DEVICE_A, detailShotOn), true);
  assert.equal(cache.getForSummary(DEVICE_A, summaryShotOn), SCREEN_1_URL);
  const detailTurnedOff = makeDetail({
    updatedAt: '2026-12-20T00:02:00Z',
    context: {
      includeScreenshot: false,
      includeCrops: true,
      includeElements: true,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['note-1.png'],
    images: [{ mimeType: 'image/png', data: PNG_CROP_BEFORE }],
  });
  assert.equal(cache.syncFromDetail(DEVICE_A, detailTurnedOff), true);
  assert.equal(cache.getForSummary(DEVICE_A, summaryShotOn), undefined);
  const summaryTurnedOffNewTs = makeSummary({
    updatedAt: '2026-12-20T00:02:00Z',
    firstScreenFile: null,
  });
  assert.equal(cache.getForSummary(DEVICE_A, summaryTurnedOffNewTs), undefined);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryTurnedOffNewTs), false);

  // 5. Screenshot turned back ON (or updatedAt / firstScreenFile changes): cache refetches and updates.
  const summaryTurnedBackOn = makeSummary({
    updatedAt: '2026-12-20T00:03:00Z',
    firstScreenFile: 'screen-1-marked.png',
  });
  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryTurnedBackOn), true);
  const detailTurnedBackOn = makeDetail({
    updatedAt: '2026-12-20T00:03:00Z',
    context: {
      includeScreenshot: true,
      includeCrops: false,
      includeElements: true,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['screen-1-marked.png'],
    images: [{ mimeType: 'image/png', data: PNG_SCREEN_2 }],
  });
  assert.equal(cache.syncFromDetail(DEVICE_A, detailTurnedBackOn), true);
  assert.equal(cache.getForSummary(DEVICE_A, summaryTurnedBackOn), SCREEN_2_URL);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryTurnedBackOn), false);

  // 6. Changing firstScreenFile (e.g. screen-1.png vs screen-1-marked.png) invalidates stale cache.
  const summaryRawOnly = makeSummary({
    updatedAt: '2026-12-20T00:03:00Z',
    firstScreenFile: 'screen-1.png',
  });
  assert.equal(cache.getForSummary(DEVICE_A, summaryRawOnly), undefined);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryRawOnly), true);
  assert.equal(cache.reconcileSummaries(DEVICE_A, [summaryRawOnly]), true);

  // 7. Device isolation and explicit deletion.
  const summaryDeviceB = makeSummary({
    deviceId: DEVICE_B,
    updatedAt: '2026-12-20T00:03:00Z',
    firstScreenFile: 'screen-1-marked.png',
  });
  const detailDeviceB = makeDetail({
    deviceId: DEVICE_B,
    updatedAt: '2026-12-20T00:03:00Z',
    inlineImages: ['screen-1-marked.png'],
    images: [{ mimeType: 'image/png', data: PNG_SCREEN_1 }],
  });
  assert.equal(cache.syncFromDetail(DEVICE_A, detailTurnedBackOn), true);
  assert.equal(cache.syncFromDetail(DEVICE_B, detailDeviceB), true);
  assert.equal(cache.delete(DEVICE_A, 'r1'), true);
  assert.equal(cache.getForSummary(DEVICE_A, summaryTurnedBackOn), undefined);
  assert.equal(cache.getForSummary(DEVICE_B, summaryDeviceB), SCREEN_1_URL);
});

test('ReviewTab and App never fall back to arbitrary imagesByFile entries or thumbnails without a shared screen', () => {
  for (const source of [REVIEW_TAB_SOURCE, APP_SOURCE]) {
    assert.doesNotMatch(source, /Object\.values\([^)]*imagesByFile/);
  }
  assert.doesNotMatch(REVIEW_TAB_SOURCE, /!item\.firstScreenFile\s*&&\s*item\.screenCount\s*===\s*0/);
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

test('screenEditImage and prepareSavedReviewEdit keep raw ahead of marked, honor exclusions, and preserve crops', () => {
  const sampleElement = {
    reference: '@e3',
    role: 'Button',
    label: 'Reserve',
    identifier: 'reserve_cta',
    frame: { x: 20, y: 742, width: 362, height: 52 },
  };

  // Positive: Screenshot ON, Crops ON, Elements ON with both raw and marked screens present.
  const fullReply = reply(
    {
      id: 'r9',
      createdAt: '2026-12-20T00:00:00Z',
      updatedAt: '2026-12-20T00:05:00Z',
      deviceId: DEVICE_A,
      deviceName: 'Test iPhone',
      deviceKind: 'simulator',
      outcome: 'submitted',
      context: {
        includeScreenshot: true,
        includeCrops: true,
        includeElements: true,
        includeNetwork: false,
        includeLogs: false,
      },
      screens: [
        {
          index: 1,
          title: 'Checkout',
          size: { width: 402, height: 874 },
          scale: 3,
          imageFile: 'screen-1.png',
          markedImageFile: 'screen-1-marked.png',
          elements: [sampleElement],
        },
      ],
      notes: [
        {
          number: 1,
          screenIndex: 1,
          kind: 'change',
          text: 'Tighten padding',
          status: 'resolved',
          shapes: [{ kind: 'rect', frame: { x: 20, y: 742, width: 362, height: 52 }, color: '#ff3b30' }],
          elements: [sampleElement],
          linkedNotes: [],
          cropFile: 'note-1.png',
          resolution: { summary: 'Done', resolvedBy: 'Agent', afterCropFile: 'note-1-after.png' },
        },
      ],
      inlineImages: ['screen-1.png', 'screen-1-marked.png', 'note-1.png', 'note-1-after.png'],
    },
    [
      { mimeType: 'image/png', data: PNG_SCREEN_RAW },
      { mimeType: 'image/png', data: PNG_SCREEN_1 },
      { mimeType: 'image/png', data: PNG_CROP_BEFORE },
      { mimeType: 'image/png', data: PNG_CROP_AFTER },
    ],
  );
  const fullDetail = review.parseReviewDetail(fullReply);
  assert.ok(fullDetail);

  // Editing prefers raw ahead of marked; preview still prefers marked ahead of raw.
  assert.equal(review.screenEditImage(fullDetail, fullDetail.screens?.[0]), SCREEN_RAW_URL);
  assert.equal(review.screenPreviewImage(fullDetail, fullDetail.screens?.[0]), SCREEN_1_URL);

  const preparedFull = review.prepareSavedReviewEdit(fullDetail, { deviceId: DEVICE_A, initialNoteNumber: 1 });
  assert.ok(preparedFull);
  assert.equal(preparedFull.reviewId, 'r9');
  assert.equal(preparedFull.frozenUrl, SCREEN_RAW_URL);
  assert.equal(preparedFull.elements.length, 1);
  assert.equal(preparedFull.elements[0].ref, '@e3');
  assert.equal(preparedFull.notes.length, 1);
  assert.equal(preparedFull.notes[0].elements.length, 1);
  assert.equal(preparedFull.notes[0].elements[0].ref, '@e3');
  assert.equal(preparedFull.initialTargetId, preparedFull.notes[0].id);
  // Crops stay intact for before/after display.
  assert.deepEqual(review.noteCropImages(fullDetail, fullDetail.notes[0]), {
    before: CROP_BEFORE_URL,
    after: CROP_AFTER_URL,
  });

  // Positive fallback: when raw screen is absent but marked screen is present, edit falls back to marked.
  const markedOnly = makeDetail({
    context: {
      includeScreenshot: true,
      includeCrops: true,
      includeElements: true,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['screen-1-marked.png', 'note-1.png'],
    images: [
      { mimeType: 'image/png', data: PNG_SCREEN_1 },
      { mimeType: 'image/png', data: PNG_CROP_BEFORE },
    ],
  });
  assert.equal(review.screenEditImage(markedOnly, markedOnly.screens?.[0]), SCREEN_1_URL);

  // Negative: Screenshot OFF + Crops ON + Elements OFF must never promote note-1.png as frozenUrl
  // and must strip excluded elements even if a payload still contained them, while preserving crops.
  const excludedReply = reply(
    {
      id: 'r10',
      createdAt: '2026-12-20T00:00:00Z',
      updatedAt: '2026-12-20T00:06:00Z',
      deviceId: DEVICE_A,
      deviceName: 'Test iPhone',
      deviceKind: 'simulator',
      outcome: 'submitted',
      context: {
        includeScreenshot: false,
        includeCrops: true,
        includeElements: false,
        includeNetwork: false,
        includeLogs: false,
      },
      screens: [
        {
          index: 1,
          title: 'Checkout',
          size: { width: 402, height: 874 },
          scale: 3,
          imageFile: null,
          markedImageFile: null,
          elements: [sampleElement],
        },
      ],
      notes: [
        {
          number: 1,
          screenIndex: 1,
          kind: 'bug',
          text: 'Fix overlap',
          status: 'resolved',
          shapes: [{ kind: 'rect', frame: { x: 20, y: 742, width: 362, height: 52 }, color: '#ff3b30' }],
          elements: [sampleElement],
          linkedNotes: [],
          cropFile: 'note-1.png',
          resolution: { summary: 'Fixed', resolvedBy: 'Agent', afterCropFile: 'note-1-after.png' },
        },
      ],
      inlineImages: ['note-1.png', 'note-1-after.png'],
    },
    [
      { mimeType: 'image/png', data: PNG_CROP_BEFORE },
      { mimeType: 'image/png', data: PNG_CROP_AFTER },
    ],
  );
  const excludedDetail = review.parseReviewDetail(excludedReply);
  assert.ok(excludedDetail);
  assert.equal(review.screenEditImage(excludedDetail, excludedDetail.screens?.[0]), null);

  const preparedExcluded = review.prepareSavedReviewEdit(excludedDetail, { deviceId: DEVICE_A });
  assert.ok(preparedExcluded);
  assert.equal(preparedExcluded.frozenUrl, null);
  assert.deepEqual(preparedExcluded.elements, []);
  assert.deepEqual(preparedExcluded.notes[0].elements, []);
  assert.equal(preparedExcluded.notes[0].text, 'Fix overlap');
  assert.equal(preparedExcluded.notes[0].shapes.length, 1);
  assert.deepEqual(review.noteCropImages(excludedDetail, excludedDetail.notes[0]), {
    before: CROP_BEFORE_URL,
    after: CROP_AFTER_URL,
  });

  // Negative: Screenshot ON but screen images missing while note crop exists still yields null.
  const missingScreensWithCrop = makeDetail({
    context: {
      includeScreenshot: true,
      includeCrops: true,
      includeElements: true,
      includeNetwork: false,
      includeLogs: false,
    },
    inlineImages: ['note-1.png'],
    images: [{ mimeType: 'image/png', data: PNG_CROP_BEFORE }],
  });
  assert.equal(review.screenEditImage(missingScreensWithCrop, missingScreensWithCrop.screens?.[0]), null);

  // Negative: Screenshot OFF with leftover screen filename & bytes still honors includeScreenshot: false.
  const leftoverShotWithFlagOff = makeDetail({
    context: {
      includeScreenshot: false,
      includeCrops: false,
      includeElements: false,
      includeNetwork: false,
      includeLogs: false,
    },
    imageFile: 'screen-1.png',
    markedImageFile: 'screen-1-marked.png',
    inlineImages: ['screen-1.png'],
    images: [{ mimeType: 'image/png', data: PNG_SCREEN_RAW }],
  });
  assert.equal(review.screenEditImage(leftoverShotWithFlagOff, leftoverShotWithFlagOff.screens?.[0]), null);

  // Negative: Review belonging to another device is rejected.
  assert.equal(review.prepareSavedReviewEdit(fullDetail, { deviceId: DEVICE_B }), null);
});

test('loadSavedReviewEdit drops stale replies after selection, connection, or token changes and applies current ones', async () => {
  const conn1 = { id: 'conn-1' };
  const conn2 = { id: 'conn-2' };

  const makeReplyFor = (deviceId: string, id = 'r1', editToken: string | null = 'tok-edit-1') =>
    reply(
      detailPayload({
        id,
        deviceId,
        editToken,
        inlineImages: ['screen-1.png', 'note-1.png'],
      }),
      [
        { mimeType: 'image/png', data: PNG_SCREEN_RAW },
        { mimeType: 'image/png', data: PNG_CROP_BEFORE },
      ],
    );

  // 1. Positive: current selection, connection, and token -> ready.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => req.promise,
    });
    req.resolve(makeReplyFor(DEVICE_A, 'r1'));
    const outcome = await pending;
    assert.equal(outcome.status, 'ready');
    if (outcome.status === 'ready') {
      assert.equal(outcome.edit.reviewId, 'r1');
      assert.equal(outcome.edit.editToken, 'tok-edit-1');
      assert.equal(outcome.edit.frozenUrl, SCREEN_RAW_URL);
    }

    // Missing editToken on a saved review edit reply is refused locally with refresh guidance.
    const missingTok = await review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: async () => makeReplyFor(DEVICE_A, 'r1', null),
    });
    assert.equal(missingTok.status, 'error');
    if (missingTok.status === 'error') {
      assert.match(String(missingTok.error instanceof Error ? missingTok.error.message : missingTok.error), /Refresh/i);
    }
  }

  // 2. Negative: selection changes to DEVICE_B before reply arrives -> stale.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => req.promise,
    });
    state.deviceId = DEVICE_B;
    state.token = 2;
    req.resolve(makeReplyFor(DEVICE_A, 'r1'));
    const outcome = await pending;
    assert.deepEqual(outcome, { status: 'stale' });
  }

  // 3. Negative: selection switches A -> B -> A while old reply is still in flight (token changed) -> stale.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => req.promise,
    });
    state.deviceId = DEVICE_B;
    state.token = 2;
    state.deviceId = DEVICE_A;
    state.token = 3;
    req.resolve(makeReplyFor(DEVICE_A, 'r1'));
    assert.deepEqual(await pending, { status: 'stale' });
  }

  // 4. Negative: connection swaps to conn2 (or disconnects to null) before reply arrives -> stale.
  for (const nextConn of [conn2, null]) {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => req.promise,
    });
    state.connection = nextConn;
    req.resolve(makeReplyFor(DEVICE_A, 'r1'));
    assert.deepEqual(await pending, { status: 'stale' });
  }

  // 5. Negative: in-place disconnect/reconnect bumps token on same connection -> stale (both resolve & reject).
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => req.promise,
    });
    state.token = 2;
    req.reject(new Error('Connection lost'));
    assert.deepEqual(await pending, { status: 'stale' });
  }

  // 6. Negative: reply carries another device's deviceId even while selection/connection unchanged -> stale.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => req.promise,
    });
    req.resolve(makeReplyFor(DEVICE_B, 'r1'));
    assert.deepEqual(await pending, { status: 'stale' });
  }

  // 7. Non-stale rejection and unparseable reply surface error / unavailable on the active device.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const boom = new Error('Tool failed');
    const errOutcome = await review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => Promise.reject(boom),
    });
    assert.equal(errOutcome.status, 'error');
    if (errOutcome.status === 'error') assert.equal(errOutcome.error, boom);

    const unavailableOutcome = await review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-edit-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => Promise.resolve({
        type: 'tool',
        text: 'not-json',
        images: [],
        isError: false,
        truncated: false,
      }),
    });
    assert.deepEqual(unavailableOutcome, { status: 'unavailable' });
  }
});

test('ReviewThumbnailCache scopes entries to connection, device, and editToken and blocks invalid restorations', () => {
  const conn1 = { id: 'conn-1' };
  const conn2 = { id: 'conn-2' };
  const cache = new review.ReviewThumbnailCache();

  const summaryV1 = makeSummary({
    updatedAt: '2026-12-20T00:05:00Z',
    editToken: 'tok-v1',
    firstScreenFile: 'screen-1-marked.png',
  });
  const detailV1 = makeDetail({
    updatedAt: '2026-12-20T00:05:00Z',
    editToken: 'tok-v1',
    inlineImages: ['screen-1-marked.png'],
    images: [{ mimeType: 'image/png', data: PNG_SCREEN_1 }],
  });

  // Scoped to connection conn1: conn2 does not inherit conn1's thumbnail.
  assert.equal(cache.syncFromDetail(DEVICE_A, detailV1, { scope: conn1 }), true);
  assert.equal(cache.getForSummary(DEVICE_A, summaryV1, { scope: conn1 }), SCREEN_1_URL);
  assert.equal(cache.getForSummary(DEVICE_A, summaryV1, { scope: conn2 }), undefined);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, summaryV1, { scope: conn2 }), true);

  // Replacement r1 on the same device with the SAME timestamp and filename but a new editToken
  // must miss and evict the old thumbnail.
  const replacementSummary = makeSummary({
    updatedAt: '2026-12-20T00:05:00Z',
    editToken: 'tok-v2',
    firstScreenFile: 'screen-1-marked.png',
  });
  assert.equal(cache.getForSummary(DEVICE_A, replacementSummary, { scope: conn1 }), undefined);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, replacementSummary, { scope: conn1 }), true);
  assert.equal(cache.reconcileSummaries(DEVICE_A, [replacementSummary], { scope: conn1 }), true);

  // A late detail reply from the old editToken or another device must not restore an invalid thumbnail.
  assert.equal(cache.syncFromDetail(DEVICE_A, detailV1, { scope: conn1, expectedSummary: replacementSummary }), false);
  assert.equal(cache.getForSummary(DEVICE_A, replacementSummary, { scope: conn1 }), undefined);
  const wrongDeviceDetail = makeDetail({
    deviceId: DEVICE_B,
    updatedAt: '2026-12-20T00:05:00Z',
    editToken: 'tok-v2',
    inlineImages: ['screen-1-marked.png'],
    images: [{ mimeType: 'image/png', data: PNG_SCREEN_2 }],
  });
  assert.equal(cache.syncFromDetail(DEVICE_A, wrongDeviceDetail, { scope: conn1, expectedSummary: replacementSummary }), false);
  assert.equal(cache.getForSummary(DEVICE_A, replacementSummary, { scope: conn1 }), undefined);
});

test('submitSavedReview and mutateSavedReview enforce edit tokens, refuse stale writes, and preserve drafts on conflict', async () => {
  const conn1 = { id: 'conn-1' };
  const conn2 = { id: 'conn-2' };
  const notes = sampleDraftNotes();

  // 1. New review / pending answer sends no edit_token.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    let sentArgs: Record<string, unknown> | null = null;
    const outcome = await review.submitSavedReview({
      expected: { ...state },
      current: () => ({ ...state }),
      options: { requestId: 'req-9', notes, context: review.DEFAULT_REVIEW_CONTEXT },
      sendSave: async (args) => {
        sentArgs = args;
        return reply({
          id: 'r2',
          createdAt: '2026-12-20T00:06:00Z',
          updatedAt: '2026-12-20T00:06:00Z',
          editToken: 'tok-new-2',
          deviceId: DEVICE_A,
          deviceName: 'Test iPhone',
          deviceKind: 'simulator',
          outcome: 'submitted',
          notes: [{ number: 1 }, { number: 2 }],
        });
      },
    });
    assert.equal(outcome.status, 'saved');
    assert.ok(sentArgs);
    assert.equal('edit_token' in sentArgs, false);
    assert.equal(sentArgs.request_id, 'req-9');
  }

  // 2. Existing review edit without editToken is refused locally (zero calls) with refresh guidance.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    let calls = 0;
    const outcome = await review.submitSavedReview({
      expected: { ...state },
      current: () => ({ ...state }),
      options: { reviewId: 'r1', editToken: null, notes, context: review.DEFAULT_REVIEW_CONTEXT },
      sendSave: async () => {
        calls += 1;
        throw new Error('should not send');
      },
    });
    assert.equal(calls, 0);
    assert.equal(outcome.status, 'error');
    if (outcome.status === 'error') assert.match(outcome.message, /Refresh/i);
  }

  // 3. Existing review edit copies exact editToken; host conflict surfaces refresh guidance without retrying.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const calls: Record<string, unknown>[] = [];
    const outcome = await review.submitSavedReview({
      expected: { ...state },
      current: () => ({ ...state }),
      options: { reviewId: 'r1', editToken: 'tok-old-1', notes, context: review.DEFAULT_REVIEW_CONTEXT },
      sendSave: async (args) => {
        calls.push(args);
        return {
          type: 'tool',
          text: 'Review r1 changed since you opened it (stale edit_token).',
          images: [],
          isError: true,
          truncated: false,
        };
      },
    });
    assert.equal(calls.length, 1);
    assert.equal(calls[0].review_id, 'r1');
    assert.equal(calls[0].edit_token, 'tok-old-1');
    assert.equal(outcome.status, 'error');
    if (outcome.status === 'error') assert.match(outcome.message, /Refresh/i);
  }

  // 4. Draft from an earlier connection/session is refused locally without sending.
  {
    const expected = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const current = { token: 2, deviceId: DEVICE_A as string | null, connection: conn2 as unknown };
    let calls = 0;
    const outcome = await review.submitSavedReview({
      expected,
      current: () => current,
      options: { reviewId: 'r1', editToken: 'tok-old-1', notes, context: review.DEFAULT_REVIEW_CONTEXT },
      sendSave: async () => {
        calls += 1;
        throw new Error('should not send');
      },
    });
    assert.equal(calls, 0);
    assert.deepEqual(outcome, { status: 'stale' });
  }

  // 5. mutateSavedReview refuses detectable local staleness (detail tok-1 vs summary tok-2) with 0 calls.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    let calls = 0;
    const outcome = await review.mutateSavedReview({
      action: 'delete',
      reviewId: 'r1',
      editToken: 'tok-1',
      latestSummary: makeSummary({ id: 'r1', editToken: 'tok-2' }),
      expected: { ...state },
      current: () => ({ ...state }),
      buildArgs: (token) => review.buildDeleteReviewArgs('r1', token),
      sendSave: async () => {
        calls += 1;
        throw new Error('should not send');
      },
    });
    assert.equal(calls, 0);
    assert.equal(outcome.status, 'error');
    if (outcome.status === 'error') assert.match(outcome.message, /Refresh/i);
  }

  // 6. mutateSavedReview copies exact token for note_status and surfaces conflict on replacement r1 without retrying.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const sent: Record<string, unknown>[] = [];
    const outcome = await review.mutateSavedReview({
      action: 'update',
      reviewId: 'r1',
      editToken: 'tok-1',
      latestSummary: makeSummary({ id: 'r1', editToken: 'tok-1' }),
      expected: { ...state },
      current: () => ({ ...state }),
      buildArgs: (token) => review.buildNoteStatusArgs('r1', 1, 'open', token, 'Still clipped'),
      sendSave: async (args) => {
        sent.push(args);
        return {
          type: 'tool',
          text: 'Review r1 does not match edit_token.',
          images: [],
          isError: true,
          truncated: false,
        };
      },
    });
    assert.equal(sent.length, 1);
    assert.equal(sent[0].edit_token, 'tok-1');
    assert.equal(outcome.status, 'error');
    if (outcome.status === 'error') assert.match(outcome.message, /Refresh/i);
  }

  // 7. Accept echoes the exact token and returns the rotated record.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const sent: Record<string, unknown>[] = [];
    const outcome = await review.mutateSavedReview({
      action: 'update',
      reviewId: 'r1',
      editToken: 'tok-1',
      latestSummary: makeSummary({ editToken: 'tok-1' }),
      expected: { ...state },
      current: () => ({ ...state }),
      buildArgs: (token) => review.buildNoteStatusArgs('r1', 1, 'accepted', token),
      sendSave: async (args) => {
        sent.push(args);
        return reply(detailPayload({ editToken: 'tok-2', noteStatus: 'accepted' }));
      },
    });
    assert.equal(sent[0].edit_token, 'tok-1');
    assert.equal(outcome.status, 'ok');
    if (outcome.status === 'ok') assert.equal(outcome.review?.editToken, 'tok-2');
  }

  // 8. A reply that lands after the connection changed is dropped, not shown as an error.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown };
    const outcome = await review.mutateSavedReview({
      action: 'delete',
      reviewId: 'r1',
      editToken: 'tok-1',
      expected: { ...state },
      current: () => ({ ...state }),
      buildArgs: (token) => review.buildDeleteReviewArgs('r1', token),
      sendSave: async () => {
        state.connection = conn2;
        return { type: 'tool', text: 'changed (stale edit_token)', images: [], isError: true, truncated: false };
      },
    });
    assert.deepEqual(outcome, { status: 'stale' });
  }
});

test('loadReviewList and loadReviewDetail drop late replies after connection, device, or tab changes without polluting cache', async () => {
  const conn1 = { id: 'conn-1' };
  const conn2 = { id: 'conn-2' };
  const cache = new review.ReviewThumbnailCache();

  // 1. Late list reply after tab becomes inactive (or connection changes) is dropped.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown, active: true };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = review.loadReviewList({
      expected: { ...state },
      current: () => ({ ...state }),
      cache,
      fetchList: () => req.promise,
    });
    state.active = false;
    state.token = 2;
    req.resolve(reply({ reviews: [makeSummary({ editToken: 'tok-late' })], pending: [] }));
    assert.deepEqual(await pending, { status: 'stale' });
  }

  // 2. Late detail reply after switching connection/device/selection does not restore a thumbnail.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown, active: true };
    const req = deferred<ReturnType<typeof reply>>();
    const summary = makeSummary({ editToken: 'tok-1', firstScreenFile: 'screen-1-marked.png' });
    const pending = review.loadReviewDetail({
      reviewId: 'r1',
      expected: { ...state },
      current: () => ({ ...state }),
      cache,
      expectedSummary: () => summary,
      fetchDetail: () => req.promise,
    });
    state.connection = conn2;
    req.resolve(
      reply(
        detailPayload({ deviceId: DEVICE_A, editToken: 'tok-1', inlineImages: ['screen-1-marked.png'] }),
        [{ mimeType: 'image/png', data: PNG_SCREEN_1 }],
      ),
    );
    assert.deepEqual(await pending, { status: 'stale' });
    assert.equal(cache.getForSummary(DEVICE_A, summary, { scope: conn1 }), undefined);
    assert.equal(cache.getForSummary(DEVICE_A, summary, { scope: conn2 }), undefined);
  }

  // 3. Current detail reply with matching device and editToken caches thumbnail; wrong deviceId is dropped.
  {
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown, active: true };
    const summary = makeSummary({ editToken: 'tok-cur', firstScreenFile: 'screen-1-marked.png' });
    const bad = await review.loadReviewDetail({
      reviewId: 'r1',
      expected: { ...state },
      current: () => ({ ...state }),
      cache,
      expectedSummary: () => summary,
      fetchDetail: async () => reply(
        detailPayload({ deviceId: DEVICE_B, editToken: 'tok-cur', inlineImages: ['screen-1-marked.png'] }),
        [{ mimeType: 'image/png', data: PNG_SCREEN_2 }],
      ),
    });
    assert.deepEqual(bad, { status: 'stale' });
    assert.equal(cache.getForSummary(DEVICE_A, summary, { scope: conn1 }), undefined);

    const good = await review.loadReviewDetail({
      reviewId: 'r1',
      expected: { ...state },
      current: () => ({ ...state }),
      cache,
      expectedSummary: () => summary,
      fetchDetail: async () => reply(
        detailPayload({ deviceId: DEVICE_A, editToken: 'tok-cur', inlineImages: ['screen-1-marked.png'] }),
        [{ mimeType: 'image/png', data: PNG_SCREEN_1 }],
      ),
    });
    assert.equal(good.status, 'ready');
    assert.equal(cache.getForSummary(DEVICE_A, summary, { scope: conn1 }), SCREEN_1_URL);
  }
});

// ---- Clicked version, unconfirmed writes, malformed lists and unnamed images ----

const SNAPSHOT = () => ({ token: 1, deviceId: DEVICE_A as string | null, connection: { id: 'conn-v' } as unknown, active: true });

test('loadSavedReviewEdit verifies the clicked review, device and version before opening an edit', async () => {
  const state = SNAPSHOT();
  const load = (expectedEditToken: string | null | undefined, payload: Record<string, unknown>, reviewId = 'r1') =>
    review.loadSavedReviewEdit({
      reviewId,
      expectedEditToken,
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: async () => reply(payload),
    });

  // A matching version opens.
  const ready = await load('tok-1', detailPayload({ editToken: 'tok-1' }));
  assert.equal(ready.status, 'ready');

  // A replacement r1 with a different token is refused with refresh advice, never adopted.
  const replaced = await load('tok-1', detailPayload({ editToken: 'tok-9' }));
  assert.equal(replaced.status, 'error');
  if (replaced.status === 'error') assert.match(String((replaced.error as Error).message), /Refresh/i);

  // An absent expected version cannot be checked: refused, for undefined, null and blank.
  for (const absent of [undefined, null, '', '  ']) {
    const outcome = await load(absent, detailPayload({ editToken: 'tok-1' }));
    assert.equal(outcome.status, 'error', `absent version ${JSON.stringify(absent)}`);
    if (outcome.status === 'error') assert.match(String((outcome.error as Error).message), /Refresh/i);
  }

  // Another review's record is not the clicked one.
  assert.deepEqual(await load('tok-1', detailPayload({ id: 'r2', editToken: 'tok-1' })), { status: 'stale' });
  // Another device's record, or one that names no device, cannot be verified.
  assert.deepEqual(await load('tok-1', detailPayload({ deviceId: DEVICE_B, editToken: 'tok-1' })), { status: 'stale' });
  const noDevice = detailPayload({ editToken: 'tok-1' });
  delete noDevice.deviceId;
  assert.deepEqual(await load('tok-1', noDevice), { status: 'stale' });

  // Several screens, or a note on a later screen, would be saved onto screen 1: refused.
  const multiScreen = await load('tok-1', detailPayload({ editToken: 'tok-1', extraScreens: 1 }));
  assert.equal(multiScreen.status, 'error');
  if (multiScreen.status === 'error') assert.match(String((multiScreen.error as Error).message), /Mac|screen/i);
  const laterScreenNote = await load('tok-1', detailPayload({ editToken: 'tok-1', noteScreenIndex: 2 }));
  assert.equal(laterScreenNote.status, 'error');
  // A note on screen 1 of a one-screen review is fine.
  assert.equal((await load('tok-1', detailPayload({ editToken: 'tok-1', noteScreenIndex: 1 }))).status, 'ready');
});

test('loadReviewDetail reports a changed version as a refresh error and evicts the obsolete thumbnail', async () => {
  const state = SNAPSHOT();
  const cache = new review.ReviewThumbnailCache();
  const scope = state.connection as object;
  const v1 = makeSummary({ editToken: 'tok-v1', updatedAt: '2026-12-20T00:01:00Z', firstScreenFile: 'screen-1-marked.png' });
  assert.equal(
    cache.syncFromDetail(DEVICE_A, makeDetail({
      editToken: 'tok-v1',
      updatedAt: '2026-12-20T00:01:00Z',
      inlineImages: ['screen-1-marked.png'],
      images: [{ mimeType: 'image/png', data: PNG_SCREEN_1 }],
    }), { scope }),
    true,
  );
  assert.equal(cache.getForSummary(DEVICE_A, v1, { scope }), SCREEN_1_URL);

  // Screenshot turned off elsewhere (v2) after the list showed v1.
  const outcome = await review.loadReviewDetail({
    reviewId: 'r1',
    expected: { ...state },
    current: () => ({ ...state }),
    cache,
    expectedSummary: () => v1,
    fetchDetail: async () => reply(detailPayload({
      editToken: 'tok-v2',
      updatedAt: '2026-12-20T00:02:00Z',
      context: { includeScreenshot: false, includeCrops: true, includeElements: true, includeNetwork: false, includeLogs: false },
    })),
  });
  assert.equal(outcome.status, 'error');
  if (outcome.status === 'error') {
    assert.match(outcome.message, /Refresh/i);
    assert.equal(outcome.cacheChanged, true);
  }
  assert.equal(cache.getForSummary(DEVICE_A, v1, { scope }), undefined);
  assert.equal(cache.needsFetchForSummary(DEVICE_A, v1, { scope }), true);

  // The version check also catches a replacement carrying no token when the clicked summary had none.
  const untokened = makeSummary({ editToken: null, updatedAt: '2026-12-20T00:01:00Z' });
  const later = await review.loadReviewDetail({
    reviewId: 'r1',
    expected: { ...state },
    current: () => ({ ...state }),
    cache,
    expectedSummary: () => untokened,
    fetchDetail: async () => reply(detailPayload({ editToken: null, updatedAt: '2026-12-20T00:05:00Z' })),
  });
  assert.equal(later.status, 'error');

  // The same version still opens and caches.
  const same = await review.loadReviewDetail({
    reviewId: 'r1',
    expected: { ...state },
    current: () => ({ ...state }),
    cache,
    expectedSummary: () => v1,
    fetchDetail: async () => reply(detailPayload({
      editToken: 'tok-v1',
      updatedAt: '2026-12-20T00:01:00Z',
      inlineImages: ['screen-1-marked.png'],
    }), [{ mimeType: 'image/png', data: PNG_SCREEN_1 }]),
  });
  assert.equal(same.status, 'ready');
  assert.equal(cache.getForSummary(DEVICE_A, v1, { scope }), SCREEN_1_URL);
});

test('review lists and incoming requests must identify the device before replacing the current list', async () => {
  const state = SNAPSHOT();
  const cache = new review.ReviewThumbnailCache();
  for (const deviceId of [undefined, '', null, 7]) {
    for (const bad of [
      { reviews: [{ ...makeSummary(), deviceId }], pending: [] },
      { reviews: [], pending: [{ id: 'request', deviceId, message: 'Look here' }] },
    ]) {
      const result = await review.loadReviewList({
        expected: state, current: () => state, cache, fetchList: async () => reply(bad),
      });
      assert.equal(result.status, 'error');
    }
  }
});

test('a review without a device cannot be shown, copied, edited or cached on the selected device', async () => {
  const state = SNAPSHOT();
  const cache = new review.ReviewThumbnailCache();
  const summary = makeSummary({ editToken: 'current', firstScreenFile: 'screen-1-marked.png' });
  for (const deviceId of [undefined, '', null]) {
    const payload = { ...detailPayload({ editToken: 'current', inlineImages: ['screen-1-marked.png'] }), deviceId };
    const result = await review.loadReviewDetail({
      reviewId: 'r1', expected: state, current: () => state, cache,
      expectedSummary: () => summary,
      fetchDetail: async () => reply(payload, [{ mimeType: 'image/png', data: PNG_SCREEN_1 }]),
    });
    assert.notEqual(result.status, 'ready');
    assert.equal(cache.getForSummary(DEVICE_A, summary, { scope: state.connection as object }), undefined);
  }
});

test('parseReviewList throws on malformed lists and accepts a valid empty one', async () => {
  const text = (value: string) => ({ type: 'tool' as const, text: value, images: [], isError: false, truncated: false });
  assert.deepEqual(review.parseReviewList(reply({ reviews: [], pending: [] })), { reviews: [], pending: [] });
  for (const bad of [
    text(''),
    text('not json'),
    text('null'),
    text('[]'),
    text('{}'),
    text(JSON.stringify({ reviews: {}, pending: [] })),
    text(JSON.stringify({ reviews: [], pending: 'none' })),
    text(JSON.stringify({ reviews: [{ noId: true }], pending: [] })),
    text(JSON.stringify({ reviews: [makeSummary(), makeSummary()], pending: [] })),
    { ...text('{"reviews": [], "pending": ['), truncated: true },
  ]) {
    assert.throws(() => review.parseReviewList(bad), Error, `expected a throw for ${bad.text}`);
  }

  // loadReviewList surfaces the problem instead of clearing selection with an empty list.
  const state = SNAPSHOT();
  const outcome = await review.loadReviewList({
    expected: { ...state },
    current: () => ({ ...state }),
    cache: new review.ReviewThumbnailCache(),
    fetchList: async () => text('{}'),
  });
  assert.equal(outcome.status, 'error');
  const empty = await review.loadReviewList({
    expected: { ...state },
    current: () => ({ ...state }),
    cache: new review.ReviewThumbnailCache(),
    fetchList: async () => reply({ reviews: [], pending: [] }),
  });
  assert.equal(empty.status, 'ready');
});

test('parseReviewDetail never assigns an unnamed image to a screen and rejects an empty id', () => {
  // Screenshot ON, but the host named nothing: the picture must not become screen 1's image.
  const unnamed = makeDetail({ images: [{ mimeType: 'image/png', data: PNG_CROP_BEFORE }] });
  assert.equal(unnamed.imagesByFile?.['screen-1.png'], undefined);
  assert.equal(unnamed.imagesByFile?.['screen-1-marked.png'], undefined);
  assert.equal(review.screenPreviewImage(unnamed, unnamed.screens?.[0]), null);
  assert.equal(review.screenEditImage(unnamed, unnamed.screens?.[0]), null);
  assert.equal(review.reviewThumbnailEntry(unnamed), null);
  assert.deepEqual(Object.keys(unnamed.imagesByFile ?? {}), ['image-0.png']);

  assert.equal(review.parseReviewDetail(reply({ ...detailPayload({}), id: '' })), null);
  assert.equal(review.parseReviewDetail(reply({})), null);
});

test('submitSavedReview validates each write against the host reply and keeps the draft when unsure', async () => {
  const state = SNAPSHOT();
  const notes = sampleDraftNotes();
  const run = (
    options: Parameters<typeof review.submitSavedReview>[0]['options'],
    response: unknown,
  ) =>
    review.submitSavedReview({
      expected: { ...state },
      current: () => ({ ...state }),
      options,
      sendSave: async () => response as never,
    });
  const text = (value: string, extra: Record<string, unknown> = {}) =>
    ({ type: 'tool' as const, text: value, images: [], isError: false, truncated: false, ...extra });
  const saved = (overrides: Record<string, unknown> = {}) => ({
    id: 'r1',
    createdAt: '2026-12-20T00:00:00Z',
    updatedAt: '2026-12-20T00:09:00Z',
    editToken: 'tok-new',
    deviceId: DEVICE_A,
    deviceName: 'Test iPhone',
    deviceKind: 'simulator',
    outcome: 'submitted',
    notes: [{ number: 1 }, { number: 2 }],
    ...overrides,
  });
  const edit = { reviewId: 'r1', editToken: 'tok-old', notes, context: review.DEFAULT_REVIEW_CONTEXT };

  // Edit: the matching record with a rotated token is a success.
  const good = await run(edit, reply(saved()));
  assert.equal(good.status, 'saved');
  if (good.status === 'saved') assert.equal(good.review?.editToken, 'tok-new');

  // Edit: anything that does not prove the write is an unconfirmed error, so the draft survives.
  const unconfirmed: Array<[string, unknown]> = [
    ['empty body', text('')],
    ['empty object', text('{}')],
    ['prose', text('Saved.')],
    ['truncated', text(JSON.stringify(saved()), { truncated: true })],
    ['empty id', reply(saved({ id: '' }))],
    ['other review', reply(saved({ id: 'r7' }))],
    ['other device', reply(saved({ deviceId: DEVICE_B }))],
    ['no device', reply(saved({ deviceId: undefined }))],
    ['no token', reply(saved({ editToken: '' }))],
    ['token not rotated', reply(saved({ editToken: 'tok-old' }))],
    ['wrong note count', reply(saved({ notes: [{ number: 1 }] }))],
    ['wrong note numbers', reply(saved({ notes: [{ number: 1 }, { number: 5 }] }))],
    ['non-tool reply', { type: 'done' }],
  ];
  for (const [name, response] of unconfirmed) {
    const outcome = await run(edit, response);
    assert.equal(outcome.status, 'error', name);
    if (outcome.status === 'error') {
      assert.equal(outcome.unconfirmed, true, `${name} is unconfirmed`);
      assert.match(outcome.message, /Refresh/i, name);
    }
  }
  // A definite host refusal is an error that is not unconfirmed.
  const refused = await run(edit, text('Review r1 changed. Open it again before editing it.', { isError: true }));
  assert.equal(refused.status, 'error');
  if (refused.status === 'error') assert.notEqual(refused.unconfirmed, true);

  // New review (also when answering a pending request with notes): no old token to rotate from.
  const fresh = await run({ notes, context: review.DEFAULT_REVIEW_CONTEXT }, reply(saved({ id: 'r4' })));
  assert.equal(fresh.status, 'saved');
  const withRequest = await run({ requestId: 'req-1', notes, context: review.DEFAULT_REVIEW_CONTEXT }, reply(saved()));
  assert.equal(withRequest.status, 'saved');
  const freshOtherDevice = await run({ notes, context: review.DEFAULT_REVIEW_CONTEXT }, reply(saved({ deviceId: DEVICE_B })));
  assert.equal(freshOtherDevice.status, 'error');
  const freshNoId = await run({ notes, context: review.DEFAULT_REVIEW_CONTEXT }, text('{}'));
  assert.equal(freshNoId.status, 'error');
  if (freshNoId.status === 'error') assert.equal(freshNoId.unconfirmed, true);

  // Pending answers are acknowledged with plain text, not a record.
  const decline = await run({ requestId: 'req-1', outcome: 'declined', notes: [] }, text('Declined the review request.'));
  assert.deepEqual(decline, { status: 'saved', review: null, acknowledged: 'declined' });
  const approve = await run({ requestId: 'req-1', outcome: 'approved', notes: [] }, text('Approved the screen with no notes.'));
  assert.deepEqual(approve, { status: 'saved', review: null, acknowledged: 'approved' });
  // Approving with no notes and no explicit outcome defaults to the approval acknowledgement.
  assert.equal((await run({ requestId: 'req-1', notes: [] }, text('Approved the screen with no notes.'))).status, 'saved');
  for (const [options, response] of [
    [{ requestId: 'req-1', outcome: 'declined', notes: [] }, text('Approved the screen with no notes.')],
    [{ requestId: 'req-1', outcome: 'approved', notes: [] }, text('Declined the review request.')],
    [{ requestId: 'req-1', outcome: 'declined', notes: [] }, text('')],
    [{ requestId: 'req-1', outcome: 'declined', notes: [] }, text('{}')],
    [{ requestId: 'req-1', outcome: 'declined', notes: [] }, reply(saved())],
    [{ requestId: 'req-1', outcome: 'declined', notes: [] }, text('Declined the review request.', { truncated: true })],
  ] as const) {
    const outcome = await run({ ...options, notes: [...options.notes] }, response);
    assert.equal(outcome.status, 'error');
    if (outcome.status === 'error') assert.equal(outcome.unconfirmed, true);
  }
  // A declined request with notes is still the acknowledgement (the host answers before saving).
  assert.equal(
    (await run({ requestId: 'req-1', outcome: 'declined', notes }, text('Declined the review request.'))).status,
    'saved',
  );
  // A saved edit that also carries a request id is answered as an edit, not an acknowledgement.
  assert.equal((await run({ ...edit, requestId: 'req-1' }, reply(saved()))).status, 'saved');
  assert.equal((await run({ ...edit, requestId: 'req-1' }, text('Approved the screen with no notes.'))).status, 'error');
});

test('mutateSavedReview validates delete acknowledgements and rotated records per operation', async () => {
  const state = SNAPSHOT();
  const text = (value: string, extra: Record<string, unknown> = {}) =>
    ({ type: 'tool' as const, text: value, images: [], isError: false, truncated: false, ...extra });
  const del = (response: unknown, reviewId = 'r1') =>
    review.mutateSavedReview({
      action: 'delete',
      reviewId,
      editToken: 'tok-1',
      expected: { ...state },
      current: () => ({ ...state }),
      buildArgs: (token) => review.buildDeleteReviewArgs(reviewId, token),
      sendSave: async () => response as never,
    });
  const status = (to: 'open' | 'accepted', response: unknown, comment?: string) =>
    review.mutateSavedReview({
      action: 'update',
      reviewId: 'r1',
      editToken: 'tok-1',
      expected: { ...state },
      current: () => ({ ...state }),
      buildArgs: (token) => review.buildNoteStatusArgs('r1', 1, to, token, comment),
      sendSave: async () => response as never,
    });

  // Delete: the host answers "Deleted review r1." and nothing else counts.
  assert.deepEqual(await del(text('Deleted review r1.')), { status: 'ok', review: null });
  assert.deepEqual(await del(text('Deleted review r1. ')), { status: 'ok', review: null });
  assert.deepEqual(await del(text('Deleted review r12.', {}), 'r12'), { status: 'ok', review: null });
  for (const [name, response] of [
    ['empty', text('')],
    ['empty object', text('{}')],
    ['other review', text('Deleted review r2.')],
    ['record instead', reply(detailPayload({ editToken: 'tok-2' }))],
    ['truncated', text('Deleted review r1.', { truncated: true })],
    ['not a tool reply', { type: 'done' }],
  ] as const) {
    const outcome = await del(response);
    assert.equal(outcome.status, 'error', name);
    if (outcome.status === 'error') {
      assert.equal(outcome.unconfirmed, true, name);
      assert.match(outcome.message, /Refresh/i, name);
    }
  }

  // Note status: the rotated record carries the requested status for the requested note.
  const accepted = await status('accepted', reply(detailPayload({ editToken: 'tok-2', noteStatus: 'accepted' })));
  assert.equal(accepted.status, 'ok');
  if (accepted.status === 'ok') {
    assert.equal(accepted.review?.editToken, 'tok-2');
    assert.equal(accepted.review?.notes[0].status, 'accepted');
  }
  const reopened = await status('open', reply(detailPayload({ editToken: 'tok-2', noteStatus: 'open' })), 'Still clipped');
  assert.equal(reopened.status, 'ok');

  for (const [name, response] of [
    ['status unchanged', reply(detailPayload({ editToken: 'tok-2', noteStatus: 'resolved' }))],
    ['status of another kind', reply(detailPayload({ editToken: 'tok-2', noteStatus: 'open' }))],
    ['token not rotated', reply(detailPayload({ editToken: 'tok-1', noteStatus: 'accepted' }))],
    ['no token', reply(detailPayload({ editToken: null, noteStatus: 'accepted' }))],
    ['other review', reply(detailPayload({ id: 'r2', editToken: 'tok-2', noteStatus: 'accepted' }))],
    ['other device', reply(detailPayload({ deviceId: DEVICE_B, editToken: 'tok-2', noteStatus: 'accepted' }))],
    ['empty object', text('{}')],
    ['prose', text('Updated.')],
    ['truncated', text(JSON.stringify(detailPayload({ editToken: 'tok-2', noteStatus: 'accepted' })), { truncated: true })],
  ] as const) {
    const outcome = await status('accepted', response);
    assert.equal(outcome.status, 'error', name);
    if (outcome.status === 'error') assert.equal(outcome.unconfirmed, true, name);
  }
  // The record has no note #1 at all.
  const noNote = detailPayload({ editToken: 'tok-2', noteStatus: 'accepted' });
  noNote.notes = [];
  assert.equal((await status('accepted', reply(noNote))).status, 'error');
});

test('buildSaveReviewArgs never widens an edit past the original sharing limits', () => {
  const limits: ReviewContextOptions = {
    includeScreenshot: false,
    includeCrops: true,
    includeElements: false,
    includeNetwork: false,
    includeLogs: false,
  };
  const everything: ReviewContextOptions = {
    includeScreenshot: true,
    includeCrops: true,
    includeElements: true,
    includeNetwork: true,
    includeLogs: true,
  };
  assert.deepEqual(review.limitReviewContext(everything, limits), limits);
  assert.deepEqual(review.limitReviewContext({ ...everything, includeCrops: false }, limits), {
    ...limits,
    includeCrops: false,
  });
  const args = review.buildSaveReviewArgs({
    reviewId: 'r1',
    editToken: 'tok-1',
    notes: sampleDraftNotes(),
    context: everything,
    contextLimits: limits,
  });
  assert.deepEqual(args.context, limits);
  const notes = args.notes as Array<{ elements: unknown[] }>;
  assert.deepEqual(notes.map((note) => note.elements), [[], []]);
});

test('reconcileDraftPendingRequest retains still-pending bound requests across multi-pending updates and detaches ended or replaced ones', () => {
  const reviewApi = review as Record<string, unknown>;
  assert.equal(typeof reviewApi.reconcileDraftPendingRequest, 'function');
  const reconcile = reviewApi.reconcileDraftPendingRequest as (params: {
    draftRequest: review.PendingReviewRequest | null;
    livePending: readonly review.PendingReviewRequest[];
    deviceId: string | null;
    submitting?: boolean;
  }) => review.PendingReviewRequest | null;

  const p1: review.PendingReviewRequest = {
    id: 'p1',
    deviceId: DEVICE_A,
    deviceName: 'Test iPhone',
    client: 'Agent',
    message: 'Check header',
    createdAt: '2026-12-20T00:00:00Z',
  };
  const p2: review.PendingReviewRequest = {
    id: 'p2',
    deviceId: DEVICE_A,
    deviceName: 'Test iPhone',
    client: 'Agent',
    message: 'Check footer',
    createdAt: '2026-12-20T00:01:00Z',
  };
  const p1OtherDevice: review.PendingReviewRequest = { ...p1, deviceId: DEVICE_B };

  // Still pending on the same device: stays bound even when another request leads the full list.
  assert.equal(reconcile({ draftRequest: p1, livePending: [p1], deviceId: DEVICE_A })?.id, 'p1');
  assert.equal(reconcile({ draftRequest: p1, livePending: [p2, p1], deviceId: DEVICE_A })?.id, 'p1');

  // Original request ended: detaches to null so the draft can be saved standalone.
  assert.equal(reconcile({ draftRequest: p1, livePending: [], deviceId: DEVICE_A }), null);

  // Original request replaced by p2 in the same hold: detaches and NEVER attaches p2.
  assert.equal(reconcile({ draftRequest: p1, livePending: [p2], deviceId: DEVICE_A }), null);

  // Standalone draft never attaches to a newly arriving request.
  assert.equal(reconcile({ draftRequest: null, livePending: [p2], deviceId: DEVICE_A }), null);

  // Same request id on a different device or without a selected device is detached.
  assert.equal(reconcile({ draftRequest: p1, livePending: [p1OtherDevice], deviceId: DEVICE_A }), null);
  assert.equal(reconcile({ draftRequest: p1, livePending: [p1], deviceId: DEVICE_B }), null);
  assert.equal(reconcile({ draftRequest: p1, livePending: [p1], deviceId: null }), null);

  // While a save is in flight, keep the current binding until the write settles.
  assert.equal(reconcile({ draftRequest: p1, livePending: [], deviceId: DEVICE_A, submitting: true })?.id, 'p1');
  assert.equal(reconcile({ draftRequest: p1, livePending: [p2], deviceId: DEVICE_A, submitting: false }), null);
});

test('resolveReviewSubmitPlan supports standalone overlay Save with null override while preserving stale-id refusal and no auto-retry', async () => {
  const reviewApi = review as Record<string, unknown>;
  assert.equal(typeof reviewApi.resolveReviewSubmitPlan, 'function');
  assert.equal(typeof reviewApi.isMissingPendingRequestError, 'function');
  assert.equal(typeof reviewApi.endedPendingRequestMessage, 'function');

  const resolvePlan = reviewApi.resolveReviewSubmitPlan as (params: {
    deviceId: string | null;
    reviewActive: boolean;
    editingReviewId: string | null;
    draftRequest: review.PendingReviewRequest | null;
    pendingRequest: review.PendingReviewRequest | null;
    livePending?: readonly review.PendingReviewRequest[];
    noteCount: number;
    overrideOutcome?: 'submitted' | 'approved' | 'declined';
    overrideRequestId?: string | null;
  }) => {
    isUpdate: boolean;
    outcome: 'submitted' | 'approved' | 'declined';
    request: review.PendingReviewRequest | null;
    requestId: string | null;
    prompt: string | null;
  } | null;
  const isMissingPending = reviewApi.isMissingPendingRequestError as (message?: string | null) => boolean;
  const endedMessage = reviewApi.endedPendingRequestMessage as (hasDraftNotes: boolean) => string;

  const p1: review.PendingReviewRequest = {
    id: 'p1',
    deviceId: DEVICE_A,
    deviceName: 'Test iPhone',
    message: 'Check Reserve',
    createdAt: '2026-12-20T00:00:00Z',
  };
  const p2: review.PendingReviewRequest = {
    id: 'p2',
    deviceId: DEVICE_A,
    deviceName: 'Test iPhone',
    message: 'Check Settings',
    createdAt: '2026-12-20T00:01:00Z',
  };

  // Standalone draft with NO initial pending request allows both null and undefined overrides.
  for (const overrideRequestId of [undefined, null] as const) {
    const freshStandalone = resolvePlan({
      deviceId: DEVICE_A,
      reviewActive: true,
      editingReviewId: null,
      draftRequest: null,
      pendingRequest: null,
      livePending: [],
      noteCount: 1,
      overrideOutcome: 'submitted',
      overrideRequestId,
    });
    assert.ok(freshStandalone, `expected standalone save with overrideRequestId=${String(overrideRequestId)}`);
    assert.equal(freshStandalone.request, null);
    assert.equal(freshStandalone.requestId, null);
    assert.equal(freshStandalone.prompt, null);
  }

  // Bound active draft while p1 is still pending (even behind p2 in the full list) targets p1.
  const bound = resolvePlan({
    deviceId: DEVICE_A,
    reviewActive: true,
    editingReviewId: null,
    draftRequest: p1,
    pendingRequest: p2,
    livePending: [p2, p1],
    noteCount: 1,
    overrideOutcome: 'submitted',
    overrideRequestId: 'p1',
  });
  assert.equal(bound?.requestId, 'p1');
  assert.equal(bound?.prompt, 'Check Reserve');

  // A standalone-only override (null) is refused while p1 is still bound so it never silently answers p1.
  assert.equal(resolvePlan({
    deviceId: DEVICE_A,
    reviewActive: true,
    editingReviewId: null,
    draftRequest: p1,
    pendingRequest: p1,
    livePending: [p1],
    noteCount: 1,
    overrideOutcome: 'submitted',
    overrideRequestId: null,
  }), null);

  // Once p1 ends or is replaced by p2, standalone Save (undefined or null override) omits request_id and prompt,
  // while a stale 'p1' override is REFUSED for submitted, approved, and declined, and null Approve/Decline is refused.
  for (const livePending of [[], [p2]] as const) {
    for (const overrideRequestId of [undefined, null] as const) {
      const standalone = resolvePlan({
        deviceId: DEVICE_A,
        reviewActive: true,
        editingReviewId: null,
        draftRequest: p1,
        pendingRequest: livePending[0] ?? null,
        livePending,
        noteCount: 1,
        overrideOutcome: 'submitted',
        overrideRequestId,
      });
      assert.ok(standalone, `expected detached standalone plan with override=${String(overrideRequestId)}`);
      assert.equal(standalone.request, null);
      assert.equal(standalone.requestId, null);
      assert.equal(standalone.prompt, null);
    }

    for (const overrideOutcome of ['submitted', 'approved', 'declined'] as const) {
      assert.equal(resolvePlan({
        deviceId: DEVICE_A,
        reviewActive: true,
        editingReviewId: null,
        draftRequest: p1,
        pendingRequest: livePending[0] ?? null,
        livePending,
        noteCount: 1,
        overrideOutcome,
        overrideRequestId: 'p1',
      }), null, `stale p1 override must be refused for ${overrideOutcome}`);
    }

    for (const overrideOutcome of ['approved', 'declined'] as const) {
      assert.equal(resolvePlan({
        deviceId: DEVICE_A,
        reviewActive: true,
        editingReviewId: null,
        draftRequest: null,
        pendingRequest: livePending[0] ?? null,
        livePending,
        noteCount: 1,
        overrideOutcome,
        overrideRequestId: null,
      }), null, `null override must be refused for ${overrideOutcome}`);
    }
  }

  // Saved edit never carries a pending request id, refuses explicit string overrides and Approve/Decline.
  const editPlan = resolvePlan({
    deviceId: DEVICE_A,
    reviewActive: true,
    editingReviewId: 'r1',
    draftRequest: p1,
    pendingRequest: p1,
    livePending: [p1],
    noteCount: 1,
    overrideOutcome: 'submitted',
  });
  assert.equal(editPlan?.isUpdate, true);
  assert.equal(editPlan?.requestId, null);
  assert.equal(editPlan?.prompt, null);
  assert.equal(resolvePlan({
    deviceId: DEVICE_A,
    reviewActive: true,
    editingReviewId: 'r1',
    draftRequest: p1,
    pendingRequest: p1,
    livePending: [p1],
    noteCount: 1,
    overrideOutcome: 'submitted',
    overrideRequestId: 'p1',
  }), null);
  assert.equal(resolvePlan({
    deviceId: DEVICE_A,
    reviewActive: true,
    editingReviewId: 'r1',
    draftRequest: null,
    pendingRequest: p1,
    livePending: [p1],
    noteCount: 1,
    overrideOutcome: 'approved',
  }), null);

  // List Approve refuses a mismatched request id (never silently approves p2 when p1 was clicked).
  assert.equal(resolvePlan({
    deviceId: DEVICE_A,
    reviewActive: false,
    editingReviewId: null,
    draftRequest: null,
    pendingRequest: p2,
    livePending: [p2],
    noteCount: 0,
    overrideOutcome: 'approved',
    overrideRequestId: 'p1',
  }), null);
  assert.equal(resolvePlan({
    deviceId: DEVICE_A,
    reviewActive: false,
    editingReviewId: null,
    draftRequest: null,
    pendingRequest: p2,
    livePending: [p2],
    noteCount: 0,
    overrideOutcome: 'approved',
    overrideRequestId: 'p2',
  })?.requestId, 'p2');

  // Wire checks: definite missing-request refusal, unknown/unconfirmed reply, and stale disconnect reply
  // never auto-retry; subsequent explicit standalone Save omits request_id and prompt while preserving shapes.
  const state = SNAPSHOT();
  const draftNotes = sampleDraftNotes();
  const sent: Record<string, unknown>[] = [];
  const first = await review.submitSavedReview({
    expected: { ...state },
    current: () => ({ ...state }),
    options: {
      requestId: p1.id,
      prompt: p1.message,
      outcome: 'submitted',
      notes: draftNotes,
      context: review.DEFAULT_REVIEW_CONTEXT,
    },
    sendSave: async (args) => {
      sent.push(args);
      return { type: 'tool', text: 'No matching pending review request.', images: [], isError: true, truncated: false };
    },
  });
  assert.equal(sent.length, 1);
  assert.equal(sent[0].request_id, 'p1');
  assert.equal(first.status, 'error');
  if (first.status === 'error') {
    assert.notEqual(first.unconfirmed, true);
    assert.equal(isMissingPending(first.message), true);
    assert.equal(isMissingPending('Unable to save'), false);
    assert.match(endedMessage(true), /ended[\s\S]*Save/i);
    assert.match(endedMessage(false), /ended/i);
  }

  // Unknown/unconfirmed reply does not auto-retry and is never mistaken for a missing-request refusal.
  const uncertain = await review.submitSavedReview({
    expected: { ...state },
    current: () => ({ ...state }),
    options: {
      requestId: p1.id,
      prompt: p1.message,
      outcome: 'submitted',
      notes: draftNotes,
      context: review.DEFAULT_REVIEW_CONTEXT,
    },
    sendSave: async (args) => {
      sent.push(args);
      return { type: 'tool', text: '{}', images: [], isError: false, truncated: false };
    },
  });
  assert.equal(sent.length, 2);
  assert.equal(uncertain.status, 'error');
  if (uncertain.status === 'error') {
    assert.equal(uncertain.unconfirmed, true);
    assert.equal(isMissingPending(uncertain.message), false);
  }

  // Late reply after disconnect/token change is dropped as stale without auto-retrying.
  const staleState = SNAPSHOT();
  const lateAfterDisconnect = await review.submitSavedReview({
    expected: { ...staleState },
    current: () => ({ ...staleState, token: 2 }),
    options: {
      requestId: p1.id,
      prompt: p1.message,
      outcome: 'submitted',
      notes: draftNotes,
      context: review.DEFAULT_REVIEW_CONTEXT,
    },
    sendSave: async () => {
      sent.push({ unexpected: true });
      throw new Error('should not send after disconnect');
    },
  });
  assert.deepEqual(lateAfterDisconnect, { status: 'stale' });
  assert.equal(sent.length, 2);

  // Explicit standalone Save after p1 ended/replaced by p2 omits request_id and prompt and keeps shapes.
  const standalonePlan = resolvePlan({
    deviceId: DEVICE_A,
    reviewActive: true,
    editingReviewId: null,
    draftRequest: null,
    pendingRequest: p2,
    livePending: [p2],
    noteCount: draftNotes.length,
    overrideOutcome: 'submitted',
    overrideRequestId: null,
  });
  assert.ok(standalonePlan);
  const second = await review.submitSavedReview({
    expected: { ...state },
    current: () => ({ ...state }),
    options: {
      requestId: standalonePlan.requestId,
      prompt: standalonePlan.prompt,
      outcome: standalonePlan.outcome,
      notes: draftNotes,
      context: review.DEFAULT_REVIEW_CONTEXT,
    },
    sendSave: async (args) => {
      sent.push(args);
      return reply({
        id: 'r3',
        createdAt: '2026-12-20T00:02:00Z',
        updatedAt: '2026-12-20T00:02:00Z',
        editToken: 'tok-r3-1',
        deviceId: DEVICE_A,
        deviceName: 'Test iPhone',
        deviceKind: 'simulator',
        outcome: 'submitted',
        notes: [{ number: 1 }, { number: 2 }],
      });
    },
  });
  assert.equal(sent.length, 3);
  assert.equal('request_id' in sent[2], false);
  assert.equal('prompt' in sent[2], false);
  assert.equal((sent[2].notes as Array<{ shapes: unknown[] }>)[0].shapes.length, 1);
  assert.equal(second.status, 'saved');
});

test('ReviewTab forwards full filtered pending list and App reconciles drafts from one pending-list source of truth', async () => {
  const state = SNAPSHOT();
  const cache = new review.ReviewThumbnailCache();
  const listOutcome = await review.loadReviewList({
    expected: { ...state },
    current: () => ({ ...state }),
    cache,
    fetchList: async () => reply({
      reviews: [makeSummary()],
      pending: [
        { id: 'p2', deviceId: DEVICE_A, deviceName: 'Test iPhone', message: 'Second', createdAt: '2026-12-20T00:01:00Z' },
        { id: 'p-other', deviceId: DEVICE_B, deviceName: 'Other Phone', message: 'Other', createdAt: '2026-12-20T00:02:00Z' },
        { id: 'p1', deviceId: DEVICE_A, deviceName: 'Test iPhone', message: 'First', createdAt: '2026-12-20T00:00:00Z' },
      ],
    }),
  });
  assert.equal(listOutcome.status, 'ready');
  if (listOutcome.status === 'ready') {
    assert.deepEqual(listOutcome.list.pending.map((item) => item.id), ['p2', 'p1']);
  }

  assert.match(REVIEW_TAB_SOURCE, /onPendingUpdated:\s*\(pending:\s*readonly PendingReviewRequest\[\]\)\s*=>\s*void/);
  assert.match(REVIEW_TAB_SOURCE, /onPendingUpdated\(pending\);/);
  assert.doesNotMatch(REVIEW_TAB_SOURCE, /onPendingUpdated\(pending\[0\]/);

  assert.match(APP_SOURCE, /runningReviewRequestIds\(/);
  assert.match(APP_SOURCE, /reconcileDraftPendingRequest\(/);
  assert.match(APP_SOURCE, /resolveReviewSubmitPlan\(/);
  assert.match(APP_SOURCE, /isMissingPendingRequestError\(/);
  assert.match(APP_SOURCE, /reviewSessionEpochRef/);
  assert.doesNotMatch(APP_SOURCE, /setReviewPending\(/);
});

test('evaluatePendingActivityTransition confirms 100-row eviction and older unbacked pending while keeping no-extra-fetch on genuine end', () => {
  const reviewApi = review as Record<string, unknown>;
  assert.equal(typeof reviewApi.evaluatePendingActivityTransition, 'function');
  const evaluate = reviewApi.evaluatePendingActivityTransition as (params: {
    state: agents.AgentsState;
    deviceId: string | null;
    prevRunningIds: readonly string[];
    prevAmbiguous: boolean;
    knownPendingCount: number;
  }) => { transition: 'unchanged' | 'fetch' | 'clear'; runningIds: string[]; ambiguous: boolean };

  const server = { status: 'running' as const, agents: 1 };
  const makeCall = (
    id: string,
    startedAtMs: number,
    over: Partial<agents.AgentActivity> = {},
  ): agents.AgentActivity => ({
    id,
    tool: 'request_review',
    summary: 'Request visual review',
    deviceId: DEVICE_A,
    startedAtMs,
    outcome: 'running',
    byThisClient: false,
    ...over,
  });

  // 1. Single request starts and genuinely finishes -> definite clear (no extra list_reviews fetch).
  let feed = agents.applyAgents(agents.NO_AGENTS, {
    type: 'agents', server, driving: [], replaces: true, setup: [],
    activity: [makeCall('a1', 1000)],
  });
  const startStep = evaluate({
    state: feed, deviceId: DEVICE_A, prevRunningIds: [], prevAmbiguous: false, knownPendingCount: 0,
  });
  assert.deepEqual(startStep, { transition: 'fetch', runningIds: ['a1'], ambiguous: false });

  feed = agents.applyAgents(feed, {
    type: 'agents', server, driving: [], replaces: false, setup: [],
    activity: [makeCall('a1', 1000, { outcome: 'failed', finishedAtMs: 1200 })],
  });
  const genuineEnd = evaluate({
    state: feed, deviceId: DEVICE_A, prevRunningIds: ['a1'], prevAmbiguous: false, knownPendingCount: 1,
  });
  assert.deepEqual(genuineEnd, { transition: 'clear', runningIds: [], ambiguous: false });

  // Even when the 100-row window is already full of older calls, an observed terminal entry for the sole request still clears without fetching.
  const olderCalls = Array.from({ length: 99 }, (_, i) =>
    makeCall(`old-${i}`, 100 + i, { tool: 'tap', outcome: 'succeeded', finishedAtMs: 101 + i }),
  );
  const fullWindowDefinite = agents.applyAgents(agents.NO_AGENTS, {
    type: 'agents', server, driving: [], replaces: true, setup: [],
    activity: [makeCall('a-only', 5000, { outcome: 'succeeded', finishedAtMs: 5100 }), ...olderCalls],
  });
  assert.equal(fullWindowDefinite.entries.length, agents.AGENT_ACTIVITY_LIMIT);
  assert.deepEqual(
    evaluate({
      state: fullWindowDefinite, deviceId: DEVICE_A, prevRunningIds: ['a-only'], prevAmbiguous: false, knownPendingCount: 1,
    }),
    { transition: 'clear', runningIds: [], ambiguous: false },
  );

  // 2. Single request P (a1) evicted by 100 newer completed calls on another device -> ambiguous fetch, NEVER clear.
  let evictedFeed = agents.applyAgents(agents.NO_AGENTS, {
    type: 'agents', server, driving: [], replaces: true, setup: [],
    activity: [makeCall('a1', 1000)],
  });
  const hundredNewerOtherDevice = Array.from({ length: agents.AGENT_ACTIVITY_LIMIT }, (_, i) =>
    makeCall(`tap-${i}`, 2000 + i, { tool: 'tap', deviceId: DEVICE_B, outcome: 'succeeded', finishedAtMs: 2001 + i }),
  );
  evictedFeed = agents.applyAgents(evictedFeed, {
    type: 'agents', server, driving: [], replaces: false, setup: [],
    activity: hundredNewerOtherDevice,
  });
  assert.deepEqual(review.runningReviewRequestIds(evictedFeed, DEVICE_A), []);
  const evictStep = evaluate({
    state: evictedFeed, deviceId: DEVICE_A, prevRunningIds: ['a1'], prevAmbiguous: false, knownPendingCount: 1,
  });
  assert.deepEqual(evictStep, { transition: 'fetch', runningIds: [], ambiguous: true });

  // 3. Older P (a1) evicted while Q (a2) is visible, then Q ends -> still ambiguous fetch so P is confirmed, not cleared.
  let twoFeed = agents.applyAgents(agents.NO_AGENTS, {
    type: 'agents', server, driving: [], replaces: true, setup: [],
    activity: [makeCall('a2', 1100), makeCall('a1', 1000)],
  });
  const ninetyNineNewer = Array.from({ length: agents.AGENT_ACTIVITY_LIMIT - 1 }, (_, i) =>
    makeCall(`bg-${i}`, 2000 + i, { tool: 'tap', deviceId: DEVICE_B, outcome: 'succeeded', finishedAtMs: 2001 + i }),
  );
  twoFeed = agents.applyAgents(twoFeed, {
    type: 'agents', server, driving: [], replaces: false, setup: [],
    activity: ninetyNineNewer,
  });
  const dropOlder = evaluate({
    state: twoFeed, deviceId: DEVICE_A, prevRunningIds: ['a1', 'a2'], prevAmbiguous: false, knownPendingCount: 2,
  });
  assert.deepEqual(dropOlder, { transition: 'fetch', runningIds: ['a2'], ambiguous: true });

  twoFeed = agents.applyAgents(twoFeed, {
    type: 'agents', server, driving: [], replaces: false, setup: [],
    activity: [makeCall('a2', 1100, { outcome: 'succeeded', finishedAtMs: 4000 })],
  });
  const endQWithEvictedP = evaluate({
    state: twoFeed, deviceId: DEVICE_A, prevRunningIds: ['a2'], prevAmbiguous: dropOlder.ambiguous, knownPendingCount: 2,
  });
  assert.deepEqual(endQWithEvictedP, { transition: 'fetch', runningIds: [], ambiguous: true });

  // 4. Pre-existing unbacked pending item loaded from list_reviews before Q starts and ends -> ambiguous fetch.
  const preExistingStart = evaluate({
    state: agents.applyAgents(agents.NO_AGENTS, {
      type: 'agents', server, driving: [], replaces: true, setup: [], activity: [makeCall('a3', 5000)],
    }),
    deviceId: DEVICE_A, prevRunningIds: [], prevAmbiguous: false, knownPendingCount: 1,
  });
  assert.deepEqual(preExistingStart, { transition: 'fetch', runningIds: ['a3'], ambiguous: true });
  const preExistingEnd = evaluate({
    state: agents.applyAgents(agents.NO_AGENTS, {
      type: 'agents', server, driving: [], replaces: true, setup: [],
      activity: [makeCall('a3', 5000, { outcome: 'succeeded', finishedAtMs: 5100 })],
    }),
    deviceId: DEVICE_A, prevRunningIds: ['a3'], prevAmbiguous: preExistingStart.ambiguous, knownPendingCount: 1,
  });
  assert.deepEqual(preExistingEnd, { transition: 'fetch', runningIds: [], ambiguous: true });
});

test('PendingReviewCoordinator orders reversed tab/activity reads, definite clears, delayed local answers, and owner/disconnect resets', () => {
  const reviewApi = review as Record<string, unknown>;
  assert.equal(typeof reviewApi.PendingReviewCoordinator, 'function');
  type Coordinator = {
    readonly owner: string | null;
    readonly list: review.PendingReviewRequest[];
    readonly ambiguous: boolean;
    setAmbiguous(value: boolean): void;
    syncOwner(owner: string | null): boolean;
    reset(owner?: string | null): void;
    beginRead(owner: string | null): unknown;
    commitRead(token: unknown, deviceId: string | null, pending: readonly review.PendingReviewRequest[]): {
      applied: boolean;
      list: review.PendingReviewRequest[];
    };
    clearDefinite(owner: string | null): { applied: boolean; list: review.PendingReviewRequest[] };
    removeLocal(owner: string | null, requestId: string): { applied: boolean; list: review.PendingReviewRequest[] };
  };
  const CoordinatorCtor = reviewApi.PendingReviewCoordinator as new () => Coordinator;

  const p1: review.PendingReviewRequest = {
    id: 'p1', deviceId: DEVICE_A, deviceName: 'Test Phone', clientName: 'Client A',
    message: 'First request', createdAt: '2026-12-20T00:00:00Z',
  };
  const p2: review.PendingReviewRequest = {
    id: 'p2', deviceId: DEVICE_A, deviceName: 'Test Phone', clientName: 'Client B',
    message: 'Second request', createdAt: '2026-12-20T00:01:00Z',
  };
  const owner1 = '["host-1","dev-a","direct",null]';
  const owner2 = '["host-1","dev-a",12200,null]';

  const coord = new CoordinatorCtor();
  // Child effect calls beginRead before parent syncOwner; repeated syncOwner for same owner is a no-op.
  const tabTok1 = coord.beginRead(owner1);
  assert.equal(coord.syncOwner(owner1), false);
  const initialCommit = coord.commitRead(tabTok1, DEVICE_A, [p1]);
  assert.equal(initialCommit.applied, true);
  assert.deepEqual(initialCommit.list.map((p) => p.id), ['p1']);

  // Reversed completion order: tab refresh starts with P1, activity replaces with P2, stale tab reply arrives late -> rejected.
  const staleTabTok = coord.beginRead(owner1);
  const newerActTok = coord.beginRead(owner1);
  assert.equal(coord.commitRead(newerActTok, DEVICE_A, [p2]).applied, true);
  assert.deepEqual(coord.list.map((p) => p.id), ['p2']);
  const lateTab = coord.commitRead(staleTabTok, DEVICE_A, [p1]);
  assert.equal(lateTab.applied, false);
  assert.deepEqual(coord.list.map((p) => p.id), ['p2']);

  // Reversed empty tab snapshot cannot hide a newly displayed request.
  const staleEmptyTab = coord.beginRead(owner1);
  const actP1Tok = coord.beginRead(owner1);
  assert.equal(coord.commitRead(actP1Tok, DEVICE_A, [p1]).applied, true);
  assert.equal(coord.commitRead(staleEmptyTab, DEVICE_A, []).applied, false);
  assert.deepEqual(coord.list.map((p) => p.id), ['p1']);

  // Stale tab read cannot resurrect a request cleared by definite completion.
  const tabBeforeClear = coord.beginRead(owner1);
  const cleared = coord.clearDefinite(owner1);
  assert.equal(cleared.applied, true);
  assert.deepEqual(coord.list, []);
  assert.equal(coord.commitRead(tabBeforeClear, DEVICE_A, [p1]).applied, false);
  assert.deepEqual(coord.list, []);

  // Reversed activity limit:1 resolving after newer tab limit:20 refresh cannot resurrect P1.
  const actBeforeTab = coord.beginRead(owner1);
  const freshTab = coord.beginRead(owner1);
  assert.equal(coord.commitRead(freshTab, DEVICE_A, [p2]).applied, true);
  assert.equal(coord.commitRead(actBeforeTab, DEVICE_A, [p1]).applied, false);
  assert.deepEqual(coord.list.map((p) => p.id), ['p2']);

  // Delayed save: concurrent read started before local answer completes cannot resurrect P1 after removeLocal.
  const preSave = coord.beginRead(owner1);
  assert.equal(coord.commitRead(preSave, DEVICE_A, [p1, p2]).applied, true);
  const readDuringSave = coord.beginRead(owner1);
  const afterLocal = coord.removeLocal(owner1, 'p1');
  assert.equal(afterLocal.applied, true);
  assert.deepEqual(afterLocal.list.map((p) => p.id), ['p2']);
  assert.equal(coord.commitRead(readDuringSave, DEVICE_A, [p1, p2]).applied, false);
  assert.deepEqual(coord.list.map((p) => p.id), ['p2']);

  // Ambiguous flag survives non-empty authoritative read and clears only when authoritative host list is empty.
  coord.setAmbiguous(true);
  const nonEmptyTok = coord.beginRead(owner1);
  assert.equal(coord.commitRead(nonEmptyTok, DEVICE_A, [p2]).applied, true);
  assert.equal(coord.ambiguous, true);
  const emptyTok = coord.beginRead(owner1);
  assert.equal(coord.commitRead(emptyTok, DEVICE_A, []).applied, true);
  assert.equal(coord.ambiguous, false);

  // Owner change and disconnect reset both reject prior in-flight reads.
  const beforeOwnerChange = coord.beginRead(owner1);
  assert.equal(coord.syncOwner(owner2), true);
  assert.equal(coord.commitRead(beforeOwnerChange, DEVICE_A, [p1]).applied, false);

  const beforeDisconnect = coord.beginRead(owner2);
  coord.reset(null);
  coord.syncOwner(owner2);
  assert.equal(coord.commitRead(beforeDisconnect, DEVICE_A, [p1]).applied, false);
});

test('busy response keeps request distinct from missing refusal, and transport timeout is unconfirmed without auto-retry', async () => {
  const reviewApi = review as Record<string, unknown>;
  assert.equal(typeof reviewApi.isBusyPendingRequestError, 'function');
  const isBusy = reviewApi.isBusyPendingRequestError as (message?: string | null) => boolean;
  const isMissing = reviewApi.isMissingPendingRequestError as (message?: string | null) => boolean;

  assert.equal(isBusy('This review request is already being answered.'), true);
  assert.equal(isMissing('This review request is already being answered.'), false);
  assert.equal(isBusy('No matching pending review request.'), false);
  assert.equal(isMissing('No matching pending review request.'), true);

  const state = SNAPSHOT();
  const draftNotes = sampleDraftNotes();
  let calls = 0;

  // Busy host response returns definite non-unconfirmed error without auto-retry.
  const busy = await review.submitSavedReview({
    expected: { ...state },
    current: () => ({ ...state }),
    options: {
      requestId: 'p1',
      prompt: 'Check card',
      outcome: 'declined',
      notes: [],
      context: review.DEFAULT_REVIEW_CONTEXT,
    },
    sendSave: async () => {
      calls += 1;
      return {
        type: 'tool',
        text: 'This review request is already being answered.',
        images: [],
        isError: true,
        truncated: false,
      };
    },
  });
  assert.equal(calls, 1);
  assert.equal(busy.status, 'error');
  if (busy.status === 'error') {
    assert.equal(busy.message, 'This review request is already being answered.');
    assert.notEqual(busy.unconfirmed, true);
    assert.equal(isBusy(busy.message), true);
    assert.equal(isMissing(busy.message), false);
  }

  // Rejected host timeout on submitSavedReview is treated as unconfirmed with refresh guidance and no auto-retry.
  const timedOutSave = await review.submitSavedReview({
    expected: { ...state },
    current: () => ({ ...state }),
    options: {
      requestId: 'p1',
      prompt: 'Check card',
      outcome: 'submitted',
      notes: draftNotes,
      context: review.DEFAULT_REVIEW_CONTEXT,
    },
    sendSave: async () => {
      calls += 1;
      throw new RemoteRequestError('failed', 'save_review took longer than 30 seconds and was stopped.');
    },
  });
  assert.equal(calls, 2);
  assert.equal(timedOutSave.status, 'error');
  if (timedOutSave.status === 'error') {
    assert.equal(timedOutSave.unconfirmed, true);
    assert.match(timedOutSave.message, /could not be confirmed[\s\S]*Refresh Reviews/i);
  }

  // Rejected transport timeout on mutateSavedReview is also treated as unconfirmed without auto-retry.
  const timedOutDelete = await review.mutateSavedReview({
    action: 'delete',
    reviewId: 'r1',
    editToken: 'tok-1',
    expected: { ...state },
    current: () => ({ ...state }),
    buildArgs: (token) => review.buildDeleteReviewArgs('r1', token),
    sendSave: async () => {
      calls += 1;
      throw new Error('Request timed out');
    },
  });
  assert.equal(calls, 3);
  assert.equal(timedOutDelete.status, 'error');
  if (timedOutDelete.status === 'error') {
    assert.equal(timedOutDelete.unconfirmed, true);
    assert.match(timedOutDelete.message, /could not be confirmed[\s\S]*Refresh Reviews/i);
  }
});

test('App, ReviewTab, and ReviewOverlay wire pending coordination, history inspection, and clientName display', () => {
  assert.match(APP_SOURCE, /PendingReviewCoordinator/);
  assert.match(APP_SOURCE, /evaluatePendingActivityTransition\(/);
  assert.match(APP_SOURCE, /onBeginPendingRead/);
  assert.match(REVIEW_TAB_SOURCE, /pendingRequesterName\(/);
  assert.match(REVIEW_TAB_SOURCE, /Check Saved Reviews/);
  assert.match(REVIEW_TAB_SOURCE, /Back to Draft/);
  assert.match(REVIEW_OVERLAY_SOURCE, /pendingRequesterName\(/);
});

test('loadReviewList settles pending when history refresh is cancelled by navigation across reversed replies without mutating cache', async () => {
  const conn = { id: 'conn-refresh' };
  const owner = '["host-1","dev-a","direct",null]';
  const p1: review.PendingReviewRequest = {
    id: 'p1',
    deviceId: DEVICE_A,
    deviceName: 'Test Phone',
    clientName: 'Client Five',
    message: 'Check refreshed screen',
    createdAt: '2026-12-20T00:05:00Z',
  };
  const pOther: review.PendingReviewRequest = {
    id: 'p-other',
    deviceId: DEVICE_B,
    deviceName: 'Other Phone',
    clientName: 'Other Client',
    message: 'Other device request',
    createdAt: '2026-12-20T00:05:01Z',
  };
  const loadListWithPending = review.loadReviewList as (params: {
    expected: review.ReviewTabScopeSnapshot;
    current: () => review.ReviewTabScopeSnapshot;
    cache: review.ReviewThumbnailCache;
    fetchList: () => Promise<ReturnType<typeof reply>>;
    onPending?: (pending: readonly review.PendingReviewRequest[]) => void;
  }) => Promise<review.LoadReviewListOutcome>;

  // Order A (reversed replies): activity limit:1 starts first, Refresh Reviews limit:20 starts second,
  // Copy Prompt invalidates the list token while loading, limit:20 resolves first, then limit:1 resolves.
  {
    const coord = new review.PendingReviewCoordinator();
    const cache = new review.ReviewThumbnailCache();
    const cachedSummary = makeSummary({ id: 'r1', editToken: 'tok-r1', firstScreenFile: 'screen-1-marked.png' });
    cache.syncFromDetail(DEVICE_A, makeDetail({
      id: 'r1',
      editToken: 'tok-r1',
      inlineImages: ['screen-1-marked.png'],
      images: [{ mimeType: 'image/png', data: PNG_SCREEN_1 }],
    }), { scope: conn });

    const actTok = coord.beginRead(owner);
    const tabTok = coord.beginRead(owner);
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn as unknown, active: true };
    const tabReq = deferred<ReturnType<typeof reply>>();
    const tabPromise = loadListWithPending({
      expected: { ...state },
      current: () => ({ ...state }),
      cache,
      fetchList: () => tabReq.promise,
      onPending: (pending) => { coord.commitRead(tabTok, DEVICE_A, pending); },
    });

    // Copy Prompt invokes changeView(), advancing the list token while limit:20 is still in flight.
    state.token = 2;

    // Cancelled limit:20 returns first with P1 (+ an unrelated device pending item and a changed summary list).
    tabReq.resolve(reply({
      reviews: [makeSummary({ id: 'r98', editToken: 'tok-98' })],
      pending: [p1, pOther],
    }));
    assert.deepEqual(await tabPromise, { status: 'stale' });
    assert.deepEqual(coord.list.map((item) => item.id), ['p1']);
    // History thumbnail cache for r1 must remain untouched by the cancelled list reply.
    assert.equal(cache.getForSummary(DEVICE_A, cachedSummary, { scope: conn }), SCREEN_1_URL);

    // Earlier activity limit:1 resolves second and is rejected as older while P1 stays settled.
    assert.equal(coord.commitRead(actTok, DEVICE_A, [p1]).applied, false);
    assert.deepEqual(coord.list.map((item) => item.id), ['p1']);
  }

  // Order B (forward replies): activity limit:1 resolves first (rejected behind newer limit:20),
  // then cancelled limit:20 resolves second and settles P1.
  {
    const coord = new review.PendingReviewCoordinator();
    const cache = new review.ReviewThumbnailCache();
    const actTok = coord.beginRead(owner);
    const tabTok = coord.beginRead(owner);
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn as unknown, active: true };
    const tabReq = deferred<ReturnType<typeof reply>>();
    const tabPromise = loadListWithPending({
      expected: { ...state },
      current: () => ({ ...state }),
      cache,
      fetchList: () => tabReq.promise,
      onPending: (pending) => { coord.commitRead(tabTok, DEVICE_A, pending); },
    });

    state.token = 2;
    assert.equal(coord.commitRead(actTok, DEVICE_A, [p1]).applied, false);
    assert.deepEqual(coord.list, []);

    tabReq.resolve(reply({ reviews: [makeSummary()], pending: [p1] }));
    assert.deepEqual(await tabPromise, { status: 'stale' });
    assert.deepEqual(coord.list.map((item) => item.id), ['p1']);
  }

  // ReviewTab wires the coordinator's commitPending callback into loadReviewList so pending settlement
  // runs independently of history view cancellation.
  assert.match(REVIEW_TAB_SOURCE, /loadReviewList\(\{[\s\S]*?onPending:\s*commitPending/);
});

test('cancelled history refresh preserves local answer, expiry, newer read, owner, target, and error protections', async () => {
  const conn1 = { id: 'conn-1' };
  const conn2 = { id: 'conn-2' };
  const owner1 = '["host-1","dev-a",12000,null]';
  const owner2 = '["host-1","dev-a",12200,null]';
  const p1: review.PendingReviewRequest = {
    id: 'p1',
    deviceId: DEVICE_A,
    deviceName: 'Test Phone',
    clientName: 'Client A',
    message: 'Original P1',
    createdAt: '2026-12-20T00:00:00Z',
  };
  const p2: review.PendingReviewRequest = {
    id: 'p2',
    deviceId: DEVICE_A,
    deviceName: 'Test Phone',
    clientName: 'Client B',
    message: 'Newer P2',
    createdAt: '2026-12-20T00:01:00Z',
  };
  const loadListWithPending = review.loadReviewList as (params: {
    expected: review.ReviewTabScopeSnapshot;
    current: () => review.ReviewTabScopeSnapshot;
    cache: review.ReviewThumbnailCache;
    fetchList: () => Promise<ReturnType<typeof reply>>;
    onPending?: (pending: readonly review.PendingReviewRequest[]) => void;
  }) => Promise<review.LoadReviewListOutcome>;

  // 1. Local answer protection: removeLocal before cancelled refresh returns prevents P1 resurrection.
  {
    const coord = new review.PendingReviewCoordinator();
    const initial = coord.beginRead(owner1);
    coord.commitRead(initial, DEVICE_A, [p1]);
    const tabTok = coord.beginRead(owner1);
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown, active: true };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = loadListWithPending({
      expected: { ...state },
      current: () => ({ ...state }),
      cache: new review.ReviewThumbnailCache(),
      fetchList: () => req.promise,
      onPending: (list) => { coord.commitRead(tabTok, DEVICE_A, list); },
    });
    state.token = 2;
    assert.equal(coord.removeLocal(owner1, 'p1').applied, true);
    req.resolve(reply({ reviews: [makeSummary()], pending: [p1] }));
    assert.deepEqual(await pending, { status: 'stale' });
    assert.deepEqual(coord.list, []);
  }

  // 2. Definite expiry protection: clearDefinite before cancelled refresh returns prevents P1 resurrection.
  {
    const coord = new review.PendingReviewCoordinator();
    const initial = coord.beginRead(owner1);
    coord.commitRead(initial, DEVICE_A, [p1]);
    const tabTok = coord.beginRead(owner1);
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown, active: true };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = loadListWithPending({
      expected: { ...state },
      current: () => ({ ...state }),
      cache: new review.ReviewThumbnailCache(),
      fetchList: () => req.promise,
      onPending: (list) => { coord.commitRead(tabTok, DEVICE_A, list); },
    });
    state.token = 2;
    assert.equal(coord.clearDefinite(owner1).applied, true);
    req.resolve(reply({ reviews: [makeSummary()], pending: [p1] }));
    assert.deepEqual(await pending, { status: 'stale' });
    assert.deepEqual(coord.list, []);
  }

  // 3. Newer pending replacement protection: newer read committing P2 rejects cancelled refresh with P1.
  {
    const coord = new review.PendingReviewCoordinator();
    const tabTok = coord.beginRead(owner1);
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown, active: true };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = loadListWithPending({
      expected: { ...state },
      current: () => ({ ...state }),
      cache: new review.ReviewThumbnailCache(),
      fetchList: () => req.promise,
      onPending: (list) => { coord.commitRead(tabTok, DEVICE_A, list); },
    });
    state.token = 2;
    const newerAct = coord.beginRead(owner1);
    assert.equal(coord.commitRead(newerAct, DEVICE_A, [p2]).applied, true);
    req.resolve(reply({ reviews: [makeSummary()], pending: [p1] }));
    assert.deepEqual(await pending, { status: 'stale' });
    assert.deepEqual(coord.list.map((item) => item.id), ['p2']);
  }

  // 4. New owner and disconnect reset protection: cancelled refresh from previous owner cannot leak into new owner.
  {
    const coord = new review.PendingReviewCoordinator();
    const tabTok = coord.beginRead(owner1);
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown, active: true };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = loadListWithPending({
      expected: { ...state },
      current: () => ({ ...state }),
      cache: new review.ReviewThumbnailCache(),
      fetchList: () => req.promise,
      onPending: (list) => { coord.commitRead(tabTok, DEVICE_A, list); },
    });
    state.active = false;
    state.token = 2;
    assert.equal(coord.syncOwner(owner2), true);
    req.resolve(reply({ reviews: [makeSummary()], pending: [p1] }));
    assert.deepEqual(await pending, { status: 'stale' });
    assert.deepEqual(coord.list, []);
  }

  // 5. Device switch, connection change, tool error, and malformed reply never invoke onPending on a stale read.
  for (const scenario of ['device', 'connection', 'toolError', 'malformed'] as const) {
    let called = 0;
    const state = { token: 1, deviceId: DEVICE_A as string | null, connection: conn1 as unknown, active: true };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = loadListWithPending({
      expected: { ...state },
      current: () => ({ ...state }),
      cache: new review.ReviewThumbnailCache(),
      fetchList: () => req.promise,
      onPending: () => { called += 1; },
    });
    state.token = 2;
    if (scenario === 'device') state.deviceId = DEVICE_B;
    if (scenario === 'connection') state.connection = conn2;
    if (scenario === 'toolError') {
      req.resolve({ type: 'tool', text: 'Temporary error', images: [], isError: true, truncated: false });
    } else if (scenario === 'malformed') {
      req.resolve({ type: 'tool', text: '{}', images: [], isError: false, truncated: false });
    } else {
      req.resolve(reply({ reviews: [makeSummary()], pending: [p1] }));
    }
    assert.deepEqual(await pending, { status: 'stale' }, `scenario ${scenario}`);
    assert.equal(called, 0, `unexpected onPending call in scenario ${scenario}`);
  }
});

test('reviewOwnerKey includes optional registrationId in direct and kept modes and preserves legacy/demo behavior', () => {
  const mod = review as Record<string, unknown>;
  assert.equal(typeof mod.normalizeDeviceRegistration, 'function');
  assert.equal(typeof mod.reviewOwnerKey, 'function');
  const normalizeDeviceRegistration = mod.normalizeDeviceRegistration as (value?: unknown) => string | null;
  const reviewOwnerKey = mod.reviewOwnerKey as (params: {
    hostId: string | null;
    deviceId: string | null;
    registrationId?: string | null;
    kept: boolean;
    holdSinceMs?: number | null;
    sessionLink?: string | null;
  }) => string | null;

  const REG_A = 'reg-synth-alpha-01';
  const REG_B = 'reg-synth-beta-02';

  assert.equal(normalizeDeviceRegistration(undefined), null);
  assert.equal(normalizeDeviceRegistration(null), null);
  assert.equal(normalizeDeviceRegistration(''), null);
  assert.equal(normalizeDeviceRegistration('   '), null);
  assert.equal(normalizeDeviceRegistration(REG_A), REG_A);

  // Direct mode: same host, device ID, socket with changed registrationId yields distinct owners.
  const directA = reviewOwnerKey({ hostId: 'host-1', deviceId: DEVICE_A, registrationId: REG_A, kept: false });
  const directB = reviewOwnerKey({ hostId: 'host-1', deviceId: DEVICE_A, registrationId: REG_B, kept: false });
  const directLegacy = reviewOwnerKey({ hostId: 'host-1', deviceId: DEVICE_A, kept: false });
  const directEmpty = reviewOwnerKey({ hostId: 'host-1', deviceId: DEVICE_A, registrationId: '', kept: false });
  assert.ok(directA && directB && directLegacy);
  assert.notEqual(directA, directB);
  assert.notEqual(directA, directLegacy);
  assert.equal(directLegacy, directEmpty);

  // Kept mode: same host, device ID, hold sinceMs, and session link with changed registrationId yields distinct owners.
  const keptA = reviewOwnerKey({
    hostId: 'host-1', deviceId: DEVICE_A, registrationId: REG_A, kept: true, holdSinceMs: 12000, sessionLink: 'link-1',
  });
  const keptB = reviewOwnerKey({
    hostId: 'host-1', deviceId: DEVICE_A, registrationId: REG_B, kept: true, holdSinceMs: 12000, sessionLink: 'link-1',
  });
  assert.ok(keptA && keptB);
  assert.notEqual(keptA, keptB);
  assert.notEqual(keptA, directA);

  // Missing host or device produces null owner.
  assert.equal(reviewOwnerKey({ hostId: null, deviceId: DEVICE_A, registrationId: REG_A, kept: false }), null);
  assert.equal(reviewOwnerKey({ hostId: 'host-1', deviceId: null, registrationId: REG_A, kept: false }), null);

  // PendingReviewCoordinator retires pending state on direct booted-to-booted registrationId change.
  const coord = new review.PendingReviewCoordinator();
  const readA = coord.beginRead(directA);
  const pA: review.PendingReviewRequest = {
    id: 'p-guest-a',
    deviceId: DEVICE_A,
    deviceName: 'Test Phone',
    clientName: 'Client A',
    message: 'Guest A waiting request',
    createdAt: '2026-12-21T00:00:00Z',
  };
  assert.equal(coord.commitRead(readA, DEVICE_A, [pA]).applied, true);
  assert.deepEqual(coord.list.map((p) => p.id), ['p-guest-a']);

  // Unchanged registrationId (ordinary rename / unrelated device) keeps pending intact.
  assert.equal(coord.syncOwner(directA), false);
  assert.deepEqual(coord.list.map((p) => p.id), ['p-guest-a']);

  // Token change to REG_B clears pending and rejects late reads pinned to REG_A.
  const staleReadA = coord.beginRead(directA);
  assert.equal(coord.syncOwner(directB), true);
  assert.deepEqual(coord.list, []);
  assert.equal(coord.commitRead(staleReadA, DEVICE_A, [pA]).applied, false);
  assert.deepEqual(coord.list, []);
});

test('save_review builders pass pinned top-level device_registration only when present and never leak it into saved data', () => {
  const REG_A = 'reg-synth-alpha-01';
  const note: DraftReviewNote = {
    id: 'n1',
    number: 1,
    kind: 'bug',
    text: 'Fix spacing',
    shapes: [{ kind: 'rect', frame: { x: 10, y: 20, width: 80, height: 40 }, color: '#ff3b30' }],
    elements: [{
      ref: '@e1',
      reference: '@e1',
      role: 'Button',
      label: 'Continue',
      frame: { x: 10, y: 20, width: 80, height: 40 },
    }],
    linkedNotes: [],
  };

  const buildSave = review.buildSaveReviewArgs as (options: Parameters<typeof review.buildSaveReviewArgs>[0] & {
    deviceRegistration?: string | null;
  }) => Record<string, unknown>;
  const buildDelete = review.buildDeleteReviewArgs as (
    reviewId: string,
    editToken?: string | null,
    deviceRegistration?: string | null,
  ) => Record<string, unknown>;
  const buildStatus = review.buildNoteStatusArgs as (
    reviewId: string,
    note: number,
    status: 'open' | 'accepted',
    editToken?: string | null,
    comment?: string,
    deviceRegistration?: string | null,
  ) => Record<string, unknown>;

  // 1. Standalone save with registrationId.
  const standaloneWithReg = buildSave({ notes: [note], deviceRegistration: REG_A });
  assert.equal(standaloneWithReg.device_registration, REG_A);
  assert.equal(JSON.stringify(standaloneWithReg.notes).includes(REG_A), false);
  assert.equal(JSON.stringify(standaloneWithReg.context).includes(REG_A), false);

  // 2. Pending answer (submit, approve, decline) with registrationId.
  const pendingSubmit = buildSave({ requestId: 'p1', prompt: 'Check CTA', notes: [note], deviceRegistration: REG_A });
  assert.equal(pendingSubmit.device_registration, REG_A);
  assert.equal(pendingSubmit.request_id, 'p1');
  assert.equal(String(pendingSubmit.prompt).includes(REG_A), false);

  const pendingApprove = buildSave({
    requestId: 'p1', outcome: 'approved', notes: [], deviceRegistration: REG_A,
  });
  assert.equal(pendingApprove.device_registration, REG_A);
  assert.equal(pendingApprove.outcome, 'approved');

  const pendingDecline = buildSave({
    requestId: 'p1', outcome: 'declined', notes: [], deviceRegistration: REG_A,
  });
  assert.equal(pendingDecline.device_registration, REG_A);
  assert.equal(pendingDecline.outcome, 'declined');

  // 3. Saved review edit, delete, and note-status update with registrationId.
  const editWithReg = buildSave({
    reviewId: 'r1', editToken: 'tok-1', notes: [note], deviceRegistration: REG_A,
  });
  assert.equal(editWithReg.device_registration, REG_A);

  const deleteWithReg = buildDelete('r1', 'tok-1', REG_A);
  assert.equal(deleteWithReg.device_registration, REG_A);
  assert.equal(deleteWithReg.remove, true);

  const statusWithReg = buildStatus('r1', 1, 'open', 'tok-1', 'Still misaligned', REG_A);
  assert.equal(statusWithReg.device_registration, REG_A);
  assert.equal(JSON.stringify(statusWithReg.note_status).includes(REG_A), false);

  // 4. Old hosts & demo (absent/empty registrationId) omit device_registration completely.
  for (const absent of [undefined, null, '', '   '] as const) {
    const s = buildSave({ notes: [note], deviceRegistration: absent });
    const d = buildDelete('r1', 'tok-1', absent);
    const u = buildStatus('r1', 1, 'accepted', 'tok-1', undefined, absent);
    assert.equal('device_registration' in s, false);
    assert.equal('device_registration' in d, false);
    assert.equal('device_registration' in u, false);
  }

  // 5. Copy Prompt never includes registration tokens.
  const promptText = review.formatCopyPrompt({
    reviewId: 'r1',
    deviceName: 'Test Phone',
    prompt: 'Check CTA',
    notes: [note],
  });
  assert.equal(promptText.includes(REG_A), false);
});

test('booted-to-booted registrationId change retires saves, mutations, list/detail/edit loads, and cancelled pending settlement', async () => {
  const conn = { id: 'conn-direct' };
  const REG_A = 'reg-synth-alpha-01';
  const REG_B = 'reg-synth-beta-02';
  const note: DraftReviewNote = {
    id: 'n1',
    number: 1,
    kind: 'change',
    text: 'Direct guest A note',
    shapes: [{ kind: 'rect', frame: { x: 4, y: 8, width: 32, height: 24 }, color: '#ff3b30' }],
    elements: [],
    linkedNotes: [],
  };
  const pA: review.PendingReviewRequest = {
    id: 'p-guest-a',
    deviceId: DEVICE_A,
    deviceName: 'Test Phone',
    clientName: 'Client A',
    message: 'Waiting on guest A',
    createdAt: '2026-12-21T00:00:00Z',
  };

  type RegSnapshot = review.ReviewTabScopeSnapshot & { deviceRegistration?: string | null };
  const isCurrent = review.isSavedReviewEditCurrent as (a: RegSnapshot, b: RegSnapshot) => boolean;

  // Same token, deviceId, connection, active, but registration changed A -> B: not current.
  assert.equal(isCurrent(
    { token: 1, deviceId: DEVICE_A, connection: conn, active: true, deviceRegistration: REG_A },
    { token: 1, deviceId: DEVICE_A, connection: conn, active: true, deviceRegistration: REG_B },
  ), false);
  // Same registration stays current (ordinary rename / unrelated device change).
  assert.equal(isCurrent(
    { token: 1, deviceId: DEVICE_A, connection: conn, active: true, deviceRegistration: REG_A },
    { token: 1, deviceId: DEVICE_A, connection: conn, active: true, deviceRegistration: REG_A },
  ), true);

  // 1. submitSavedReview refuses pre-send if registration already changed A -> B, and retires in-flight save if changed mid-flight.
  {
    let sent = 0;
    const preChanged = await review.submitSavedReview({
      expected: { token: 1, deviceId: DEVICE_A, connection: conn, deviceRegistration: REG_A } as RegSnapshot,
      current: () => ({ token: 1, deviceId: DEVICE_A, connection: conn, deviceRegistration: REG_B }) as RegSnapshot,
      options: { notes: [note], deviceRegistration: REG_A } as Parameters<typeof review.buildSaveReviewArgs>[0],
      sendSave: async () => { sent += 1; return reply(makeDetail({ id: 'r9', editToken: 'tok-9' })); },
    });
    assert.deepEqual(preChanged, { status: 'stale' });
    assert.equal(sent, 0);
  }
  {
    const state: RegSnapshot = { token: 1, deviceId: DEVICE_A, connection: conn, active: true, deviceRegistration: REG_A };
    const req = deferred<ReturnType<typeof reply>>();
    let sentArgs: Record<string, unknown> | null = null;
    const inflight = review.submitSavedReview({
      expected: { ...state },
      current: () => ({ ...state }),
      options: { notes: [note], deviceRegistration: REG_A } as Parameters<typeof review.buildSaveReviewArgs>[0],
      sendSave: (args) => { sentArgs = args; return req.promise; },
    });
    state.deviceRegistration = REG_B;
    req.resolve(reply(makeDetail({
      id: 'r9',
      editToken: 'tok-9',
      outcome: 'submitted',
      notes: [{ number: 1, screenIndex: 1, kind: 'change', text: 'Direct guest A note', shapes: [], elements: [], linkedNotes: [], status: 'open' }],
    })));
    assert.deepEqual(await inflight, { status: 'stale' });
    assert.equal((sentArgs as Record<string, unknown> | null)?.device_registration, REG_A);
  }

  // 2. mutateSavedReview (delete & update) refuses pre-send and retires mid-flight registration change while pinning REG_A.
  {
    const state: RegSnapshot = { token: 1, deviceId: DEVICE_A, connection: conn, active: true, deviceRegistration: REG_A };
    const req = deferred<ReturnType<typeof reply>>();
    let sentArgs: Record<string, unknown> | null = null;
    const buildDelete = review.buildDeleteReviewArgs as (
      reviewId: string,
      editToken?: string | null,
      deviceRegistration?: string | null,
    ) => Record<string, unknown>;
    const inflight = review.mutateSavedReview({
      action: 'delete',
      reviewId: 'r1',
      editToken: 'tok-1',
      expected: { ...state },
      current: () => ({ ...state }),
      buildArgs: (tok) => buildDelete('r1', tok, state.deviceRegistration),
      sendSave: (args) => { sentArgs = args; return req.promise; },
    });
    state.deviceRegistration = REG_B;
    req.resolve(reply('Deleted review r1.'));
    assert.deepEqual(await inflight, { status: 'stale' });
    assert.equal((sentArgs as Record<string, unknown> | null)?.device_registration, REG_A);
  }

  // 3. loadReviewList (including cancelled refresh onPending) does NOT settle guest A's pending into guest B.
  {
    let pendingCalls = 0;
    const state: RegSnapshot = { token: 1, deviceId: DEVICE_A, connection: conn, active: true, deviceRegistration: REG_A };
    const req = deferred<ReturnType<typeof reply>>();
    const pending = review.loadReviewList({
      expected: { ...state },
      current: () => ({ ...state }),
      cache: new review.ReviewThumbnailCache(),
      fetchList: () => req.promise,
      onPending: () => { pendingCalls += 1; },
    });
    state.token = 2;
    state.deviceRegistration = REG_B;
    req.resolve(reply({ reviews: [makeSummary()], pending: [pA] }));
    assert.deepEqual(await pending, { status: 'stale' });
    assert.equal(pendingCalls, 0);
  }

  // 4. loadReviewDetail and loadSavedReviewEdit return stale on registration change.
  {
    const state: RegSnapshot = { token: 1, deviceId: DEVICE_A, connection: conn, active: true, deviceRegistration: REG_A };
    const detailReq = deferred<ReturnType<typeof reply>>();
    const detailP = review.loadReviewDetail({
      reviewId: 'r1',
      expected: { ...state },
      current: () => ({ ...state }),
      cache: new review.ReviewThumbnailCache(),
      fetchDetail: () => detailReq.promise,
    });
    const editReq = deferred<ReturnType<typeof reply>>();
    const editP = review.loadSavedReviewEdit({
      reviewId: 'r1',
      expectedEditToken: 'tok-1',
      expected: { ...state },
      current: () => ({ ...state }),
      fetchReview: () => editReq.promise,
    });
    state.deviceRegistration = REG_B;
    const rec = makeDetail({ id: 'r1', editToken: 'tok-1' });
    detailReq.resolve(reply(rec));
    editReq.resolve(reply(rec));
    assert.deepEqual(await detailP, { status: 'stale' });
    assert.deepEqual(await editP, { status: 'stale' });
  }
});

test('types, App, ToolsPanel, and ReviewTab wire registrationId ownership, pinned device_registration, and stream/callback retirement without UI/diagnostics leaks', () => {
  assert.match(TYPES_SOURCE, /registrationId\?:\s*string;/);
  assert.match(APP_SOURCE, /reviewOwnerKey\(/);
  assert.match(APP_SOURCE, /normalizeDeviceRegistration\(/);
  assert.match(APP_SOURCE, /deviceRegistration:\s*expected\.deviceRegistration/);
  assert.match(APP_SOURCE, /shownRegistrationRef/);
  assert.match(APP_SOURCE, /selectedRegistrationChanged/);
  assert.match(APP_SOURCE, /currentDeviceRegistration=\{currentDeviceRegistration\}/);
  assert.match(TOOLS_PANEL_SOURCE, /normalizeDeviceRegistration\(/);
  assert.match(TOOLS_PANEL_SOURCE, /currentDeviceRegistration/);
  assert.match(REVIEW_TAB_SOURCE, /buildDeleteReviewArgs\(target\.id,\s*token,\s*expected\.deviceRegistration\)/);
  assert.match(REVIEW_TAB_SOURCE, /buildNoteStatusArgs\(target\.id,\s*noteNumber,\s*status,\s*token,\s*comment,\s*expected\.deviceRegistration\)/);
  assert.match(REVIEW_TAB_SOURCE, /currentDeviceRegistration/);

  // Guard against copying registrationId into diagnostics or UI copy.
  assert.doesNotMatch(APP_SOURCE, /tether stats[\s\S]{0,400}registrationId/);
  assert.doesNotMatch(REVIEW_TAB_SOURCE, /device\.registrationId\s*\}/);
});
