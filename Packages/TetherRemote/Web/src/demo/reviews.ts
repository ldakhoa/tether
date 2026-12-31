// The browser builds share the paired client's review protocol, including version
// checks, consent limits, note status changes and edits. Each simulator owns a list.
import { json, type ToolOutput } from './network.ts';
import { refused, said } from './memory.ts';

export interface ReviewDevice {
  key: object;
  title: string;
  spec: { id: string; name: string; kind: string; bundleId: string; scale: number };
  refs(): {
    screen: { width: number; height: number };
    elements: Array<{
      ref: string; role: string; label?: string | null; identifier?: string | null;
      value?: string | null; enabled: boolean; frame: DemoRect;
    }>;
  };
}

interface DemoContext {
  includeScreenshot: boolean;
  includeCrops: boolean;
  includeElements: boolean;
  includeNetwork: boolean;
  includeLogs: boolean;
}

interface DemoPoint { x: number; y: number }
interface DemoRect extends DemoPoint { width: number; height: number }

type DemoShape =
  | { kind: 'rect'; frame: DemoRect; color: string }
  | { kind: 'arrow'; from: DemoPoint; to: DemoPoint; color: string }
  | { kind: 'freehand'; points: DemoPoint[]; color: string }
  | { kind: 'text'; at: DemoPoint; text: string; color: string };

interface DemoElement {
  reference?: string;
  role: string;
  label?: string;
  value?: string;
  identifier?: string;
  enabled: boolean;
  frame: DemoRect;
}

interface DemoNote {
  number: number;
  screenIndex: number;
  kind: string;
  text: string;
  status: 'open' | 'accepted';
  shapes: DemoShape[];
  elements: DemoElement[];
  linkedNotes: number[];
}

interface DemoSavedReview {
  id: string;
  createdAt: string;
  updatedAt: string;
  editToken: string;
  deviceId: string;
  deviceName: string;
  deviceKind: string;
  prompt: string | null;
  outcome: string;
  /** What the review shares: an edit can narrow it and never widen it, as on a Mac. */
  context: DemoContext;
  screen: { title: string; bundleId: string; size: { width: number; height: number }; scale: number; elements: DemoElement[] };
  notes: DemoNote[];
}

const DEFAULT_CONTEXT: DemoContext = {
  includeScreenshot: true, includeCrops: true, includeElements: true, includeNetwork: false, includeLogs: false,
};
const DEFAULT_SHAPE_COLOR = '#ff3b30';
const MAX_NOTES_PER_REVIEW = 50;

const demoReviews = new WeakMap<object, DemoSavedReview[]>();
export function reviewCheckpoint(key: object) {
  const saved = structuredClone(demoReviews.get(key) ?? []);
  return () => { demoReviews.set(key, saved); };
}

let demoReviewTokenSeq = 0;

function nextDemoEditToken(device: ReviewDevice): string {
  demoReviewTokenSeq += 1;
  return `demo-${device.spec.id}-v${demoReviewTokenSeq}`;
}

function reviewsOf(device: ReviewDevice): DemoSavedReview[] {
  let list = demoReviews.get(device.key);
  if (!list) {
    list = [];
    demoReviews.set(device.key, list);
  }
  return list;
}

/** A review tool's refusal, in the host's words. */
class ReviewFailure extends Error {}

const invalid = (tool: string, key: string, expected: string) =>
  new ReviewFailure(`${tool}: "${key}" must be ${expected}.`);

/** The arguments a browser may pass, as on a Mac (`tools/remote.rs`). */
const REVIEW_ARGUMENTS: Record<string, readonly string[]> = {
  list_reviews: ['open_only', 'limit', 'format'],
  get_review: ['id', 'include_images', 'raw_screens', 'screens_only', 'format'],
  save_review: ['review_id', 'edit_token', 'remove', 'note_status', 'request_id', 'outcome', 'prompt', 'title', 'notes', 'context', 'format'],
};

function onlyKnownArguments(tool: string, args: Record<string, unknown>): void {
  const unknown = Object.keys(args).find((key) => !REVIEW_ARGUMENTS[tool].includes(key));
  if (unknown !== undefined) throw new ReviewFailure(`${tool}: a browser cannot pass "${unknown.slice(0, 64)}".`);
}

function stringArg(tool: string, args: Record<string, unknown>, key: string): string | undefined {
  const value = args[key];
  if (value === undefined || value === null) return undefined;
  if (typeof value !== 'string') throw invalid(tool, key, 'a string');
  return value;
}

function nonEmptyArg(tool: string, args: Record<string, unknown>, key: string): string | undefined {
  return stringArg(tool, args, key) || undefined;
}

function boolArg(tool: string, args: Record<string, unknown>, key: string): boolean | undefined {
  const value = args[key];
  if (value === undefined || value === null) return undefined;
  if (typeof value === 'boolean') return value;
  if (typeof value === 'string' && /^(true|false)$/i.test(value)) return value.toLowerCase() === 'true';
  throw invalid(tool, key, 'true or false');
}

function intArg(tool: string, args: Record<string, unknown>, key: string, min: number, max: number): number | undefined {
  const value = args[key];
  if (value === undefined || value === null) return undefined;
  const number = typeof value === 'number' ? value : typeof value === 'string' && value.trim() ? Number(value) : Number.NaN;
  if (!Number.isFinite(number) || number !== Math.round(number) || number < min || number > max) {
    throw invalid(tool, key, `a whole number from ${min} to ${max}`);
  }
  return number;
}

function choiceArg<T extends string>(tool: string, args: Record<string, unknown>, key: string, choices: readonly T[]): T | undefined {
  const value = stringArg(tool, args, key);
  if (value === undefined) return undefined;
  const found = choices.find((choice) => choice.toLowerCase() === value.toLowerCase());
  if (!found) throw invalid(tool, key, `one of ${choices.map((choice) => `"${choice}"`).join(', ')}`);
  return found;
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  Boolean(value) && typeof value === 'object' && !Array.isArray(value);
const finite = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value);
const positiveInt = (value: unknown): number | null =>
  typeof value === 'number' && Number.isInteger(value) && value >= 1 ? value : null;
const optionalText = (value: unknown): string | undefined =>
  typeof value === 'string' && value ? value : undefined;

function parsePoint(value: unknown): DemoPoint | null {
  return isObject(value) && finite(value.x) && finite(value.y) ? { x: value.x, y: value.y } : null;
}

function parseRect(value: unknown): DemoRect | null {
  return isObject(value) && finite(value.x) && finite(value.y) && finite(value.width) && finite(value.height)
    ? { x: value.x, y: value.y, width: value.width, height: value.height }
    : null;
}

function parseShapes(value: unknown): DemoShape[] {
  if (!Array.isArray(value)) return [];
  const shapes: DemoShape[] = [];
  for (const item of value) {
    if (!isObject(item)) continue;
    const color = optionalText(item.color) ?? DEFAULT_SHAPE_COLOR;
    const kind = typeof item.kind === 'string' ? item.kind : 'rect';
    if (kind === 'rect') {
      const frame = parseRect(item.frame);
      if (frame) shapes.push({ kind, frame, color });
    } else if (kind === 'arrow') {
      const from = parsePoint(item.from);
      const to = parsePoint(item.to);
      if (from && to) shapes.push({ kind, from, to, color });
    } else if (kind === 'freehand') {
      const points = (Array.isArray(item.points) ? item.points : []).map(parsePoint).filter((p): p is DemoPoint => p !== null);
      if (points.length) shapes.push({ kind, points, color });
    } else if (kind === 'text') {
      const at = parsePoint(item.at);
      if (at) shapes.push({ kind, at, text: typeof item.text === 'string' ? item.text : '', color });
    } else {
      throw new ReviewFailure(`save_review: unknown shape kind "${kind}".`);
    }
  }
  return shapes;
}

function parseElements(value: unknown): DemoElement[] {
  if (!Array.isArray(value)) return [];
  const elements: DemoElement[] = [];
  for (const item of value) {
    if (!isObject(item)) continue;
    const frame = parseRect(item.frame);
    if (!frame) continue;
    const element: DemoElement = {
      role: typeof item.role === 'string' ? item.role : 'Element',
      enabled: typeof item.enabled === 'boolean' ? item.enabled : true,
      frame,
    };
    const reference = optionalText(item.reference) ?? optionalText(item.ref);
    if (reference) element.reference = reference;
    for (const key of ['label', 'value', 'identifier'] as const) {
      const text = optionalText(item[key]);
      if (text) element[key] = text;
    }
    elements.push(element);
  }
  return elements;
}

function parseNotes(args: Record<string, unknown>): DemoNote[] {
  const items = args.notes;
  if (items === undefined || items === null) return [];
  if (!Array.isArray(items) || items.some((item) => !isObject(item))) throw invalid('save_review', 'notes', 'an array of objects');
  if (items.length > MAX_NOTES_PER_REVIEW) throw invalid('save_review', 'notes', `at most ${MAX_NOTES_PER_REVIEW} notes`);
  return items.map((item: Record<string, unknown>, index) => {
    const kind = typeof item.kind === 'string' ? item.kind.trim().toLowerCase() : '';
    const linked = item.linkedNotes ?? item.linked_notes;
    return {
      number: positiveInt(item.number) ?? index + 1,
      screenIndex: positiveInt(item.screenIndex) ?? positiveInt(item.screen_index) ?? 1,
      kind: ['bug', 'change', 'question'].includes(kind) ? kind : 'change',
      text: typeof item.text === 'string' ? item.text.trim() : '',
      status: 'open',
      shapes: parseShapes(item.shapes),
      elements: parseElements(item.elements),
      linkedNotes: Array.isArray(linked) ? linked.map(positiveInt).filter((n): n is number => n !== null) : [],
    };
  });
}

function parseContext(args: Record<string, unknown>): DemoContext | null {
  const value = args.context;
  if (value === undefined || value === null) return null;
  if (!isObject(value)) throw invalid('save_review', 'context', 'a JSON object');
  const flag = (key: keyof DemoContext, fallback: boolean) => {
    const snake = key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
    const found = value[key] ?? value[snake];
    return typeof found === 'boolean' ? found : fallback;
  };
  return {
    includeScreenshot: flag('includeScreenshot', true),
    includeCrops: flag('includeCrops', true),
    includeElements: flag('includeElements', true),
    includeNetwork: flag('includeNetwork', false),
    includeLogs: flag('includeLogs', false),
  };
}

function parseNoteStatus(args: Record<string, unknown>): { note: number; status: 'open' | 'accepted'; comment: string } | null {
  const value = args.note_status;
  if (value === undefined || value === null) return null;
  if (!isObject(value)) throw invalid('save_review', 'note_status', 'a JSON object');
  const note = positiveInt(value.note);
  if (note === null) throw invalid('save_review', 'note_status.note', 'a positive note number');
  if (value.status !== 'open' && value.status !== 'accepted') {
    throw invalid('save_review', 'note_status.status', '"open" or "accepted"');
  }
  return { note, status: value.status, comment: typeof value.comment === 'string' ? value.comment.trim() : '' };
}

const sameElement = (a: DemoElement, b: DemoElement) =>
  a.role === b.role && (a.label ?? '') === (b.label ?? '') && (a.identifier ?? '') === (b.identifier ?? '')
  && (a.value ?? '') === (b.value ?? '') && a.frame.x === b.frame.x && a.frame.y === b.frame.y
  && a.frame.width === b.frame.width && a.frame.height === b.frame.height;

/** What a record keeps of a note under its sharing choices, with element refs bound to its screen. */
function sharedNote(note: DemoNote, context: DemoContext, screen: DemoSavedReview['screen']): DemoNote {
  if (!context.includeElements) return { ...note, elements: [] };
  return {
    ...note,
    elements: note.elements.map((element) => {
      const matches = screen.elements.filter((candidate) => sameElement(candidate, element));
      const rebound: DemoElement = { ...element };
      delete rebound.reference;
      if (matches.length === 1 && matches[0].reference) rebound.reference = matches[0].reference;
      return rebound;
    }),
  };
}

/** The record as `get_review` and `save_review` answer it (`review/format.rs`). */
function reviewJson(review: DemoSavedReview): Record<string, unknown> {
  const { context, screen } = review;
  return {
    id: review.id,
    editToken: review.editToken,
    deviceId: review.deviceId,
    deviceName: review.deviceName,
    deviceKind: review.deviceKind,
    requestedBy: null,
    prompt: review.prompt,
    createdAt: review.createdAt,
    updatedAt: review.updatedAt,
    outcome: review.outcome,
    context,
    screens: [{
      index: 1,
      title: screen.title,
      bundleId: screen.bundleId,
      size: screen.size,
      scale: screen.scale,
      capturedAt: review.createdAt,
      imageFile: context.includeScreenshot ? 'screen-1.png' : null,
      markedImageFile: context.includeScreenshot ? 'screen-1-marked.png' : null,
      elements: context.includeElements ? screen.elements : [],
    }],
    notes: review.notes.map((note) => ({
      ...note,
      elements: context.includeElements ? note.elements : [],
      network: [],
      cropRect: null,
      cropFile: null,
      resolution: null,
    })),
    networkSummary: null,
    logsSummary: null,
  };
}

function reviewSummary(review: DemoSavedReview): Record<string, unknown> {
  const count = (status: string) => review.notes.filter((note) => note.status === status).length;
  return {
    id: review.id,
    createdAt: review.createdAt,
    updatedAt: review.updatedAt,
    editToken: review.editToken,
    deviceId: review.deviceId,
    deviceName: review.deviceName,
    deviceKind: review.deviceKind,
    requestedBy: null,
    prompt: review.prompt,
    outcome: review.outcome,
    screenCount: 1,
    noteCount: review.notes.length,
    openNotes: count('open'),
    resolvedNotes: 0,
    acceptedNotes: count('accepted'),
    previewText: review.notes.find((note) => note.text.trim())?.text.trim() ?? null,
  };
}

function guarded(run: () => ToolOutput): ToolOutput {
  try {
    return run();
  } catch (error) {
    if (error instanceof ReviewFailure) return refused(error.message);
    throw error;
  }
}

export function listDemoReviews(device: ReviewDevice, args: Record<string, unknown>): ToolOutput {
  return guarded(() => {
    onlyKnownArguments('list_reviews', args);
    const openOnly = boolArg('list_reviews', args, 'open_only') ?? false;
    const limit = intArg('list_reviews', args, 'limit', 1, 100) ?? 20;
    choiceArg('list_reviews', args, 'format', ['text', 'json']);
    const reviews = reviewsOf(device)
      .filter((review) => !openOnly || review.notes.some((note) => note.status === 'open'))
      .slice(0, limit)
      .map(reviewSummary);
    return said(json({ reviews, pending: [] }));
  });
}

export function getDemoReview(device: ReviewDevice, args: Record<string, unknown>): ToolOutput {
  return guarded(() => {
    onlyKnownArguments('get_review', args);
    const id = nonEmptyArg('get_review', args, 'id');
    if (!id) throw new ReviewFailure('get_review: "id" is required.');
    boolArg('get_review', args, 'include_images');
    boolArg('get_review', args, 'raw_screens');
    boolArg('get_review', args, 'screens_only');
    choiceArg('get_review', args, 'format', ['text', 'json']);
    const list = reviewsOf(device);
    const latest = id.toLowerCase() === 'latest';
    const found = latest ? list[0] : list.find((review) => review.id === id);
    if (!found) throw new ReviewFailure(latest ? 'No saved reviews found.' : `Review "${id}" was not found.`);
    return said(json(reviewJson(found)));
  });
}

const validReviewId = (id: string) => id.length > 0 && id.length <= 64 && /^[A-Za-z0-9_-]+$/.test(id);

/** The live ids are unique: the next one is after the highest live number, as the Mac's store does. */
function nextReviewId(list: readonly DemoSavedReview[]): string {
  const highest = list.reduce((max, review) => {
    const match = /^r(\d+)$/.exec(review.id);
    return match ? Math.max(max, Number(match[1])) : max;
  }, 0);
  return `r${highest + 1}`;
}

export function saveDemoReview(device: ReviewDevice, args: Record<string, unknown>, now: number): ToolOutput {
  return guarded(() => {
    const tool = 'save_review';
    onlyKnownArguments(tool, args);
    const list = reviewsOf(device);
    const asked = (key: string) => typeof args[key] === 'string' && (args[key] as string).trim().length > 0;
    // A change to a saved review names the review and its version, as a paired browser must.
    if ((Object.hasOwn(args, 'review_id') || Object.hasOwn(args, 'note_status') || args.remove === true)
      && !(asked('review_id') && asked('edit_token'))) {
      throw new ReviewFailure('save_review: reopen the saved review to supply its review_id and edit_token.');
    }
    const reviewId = nonEmptyArg(tool, args, 'review_id');
    const editToken = stringArg(tool, args, 'edit_token');
    if (editToken !== undefined && (!editToken.trim() || !reviewId)) {
      throw invalid(tool, 'edit_token', 'a nonempty version with review_id');
    }
    const remove = boolArg(tool, args, 'remove') ?? false;
    const noteStatus = parseNoteStatus(args);
    const requestId = nonEmptyArg(tool, args, 'request_id');
    const prompt = nonEmptyArg(tool, args, 'prompt');
    const title = nonEmptyArg(tool, args, 'title');
    const notes = parseNotes(args);
    const requested = choiceArg(tool, args, 'outcome', ['submitted', 'approved', 'declined']);
    const outcome = requested ?? (notes.length === 0 && requestId ? 'approved' : 'submitted');
    const context = parseContext(args);
    choiceArg(tool, args, 'format', ['text', 'json']);
    const iso = new Date(now).toISOString();

    if (!reviewId) {
      if (remove || noteStatus) throw new ReviewFailure('save_review: reopen the saved review to supply its review_id and edit_token.');
      // The demo has no agent waiting on a review, so a request id never matches.
      if (requestId) throw new ReviewFailure('No matching pending review request.');
      const shared = context ?? DEFAULT_CONTEXT;
      const ui = device.refs();
      const screenElements: DemoElement[] = shared.includeElements && outcome !== 'declined'
        ? ui.elements.map((element) => ({
          reference: element.ref,
          role: element.role,
          ...(element.label ? { label: element.label } : {}),
          ...(element.identifier ? { identifier: element.identifier } : {}),
          ...(element.value ? { value: element.value } : {}),
          enabled: element.enabled,
          frame: element.frame,
        }))
        : [];
      const screen = {
        title: title ?? device.title,
        bundleId: device.spec.bundleId,
        size: ui.screen,
        scale: device.spec.scale,
        elements: screenElements,
      };
      const record: DemoSavedReview = {
        id: nextReviewId(list),
        createdAt: iso,
        updatedAt: iso,
        editToken: nextDemoEditToken(device),
        deviceId: device.spec.id,
        deviceName: device.spec.name,
        deviceKind: device.spec.kind,
        prompt: prompt ?? null,
        outcome,
        context: shared,
        screen,
        notes: notes.map((note) => sharedNote(note, shared, screen)),
      };
      list.unshift(record);
      return said(json(reviewJson(record)));
    }

    if (!validReviewId(reviewId)) throw new ReviewFailure(`Invalid review id "${reviewId}".`);
    const index = list.findIndex((review) => review.id === reviewId);
    if (index < 0) throw new ReviewFailure(`Review "${reviewId}" was not found.`);
    const found = list[index];
    if (found.editToken !== editToken) {
      throw new ReviewFailure(`Review ${reviewId} changed. Open it again before editing it.`);
    }
    if (remove) {
      list.splice(index, 1);
      return said(`Deleted review ${reviewId}.`);
    }
    if (noteStatus) {
      const target = found.notes.find((note) => note.number === noteStatus.note);
      if (!target) throw new ReviewFailure(`Review ${reviewId} has no note #${noteStatus.note}.`);
      target.status = noteStatus.status;
      if (noteStatus.status === 'open' && noteStatus.comment) {
        target.text = target.text ? `${target.text}\nFollow-up: ${noteStatus.comment}` : noteStatus.comment;
      }
      found.updatedAt = iso;
      found.editToken = nextDemoEditToken(device);
      return said(json(reviewJson(found)));
    }

    // An edit can narrow what the review shares and never widen it.
    const wanted = context ?? found.context;
    const narrowed: DemoContext = {
      includeScreenshot: wanted.includeScreenshot && found.context.includeScreenshot,
      includeCrops: wanted.includeCrops && found.context.includeCrops,
      includeElements: wanted.includeElements && found.context.includeElements,
      includeNetwork: wanted.includeNetwork && found.context.includeNetwork,
      includeLogs: wanted.includeLogs && found.context.includeLogs,
    };
    // With only crops shared, moving a mark could reveal more of the private screen.
    if (!found.context.includeScreenshot && narrowed.includeCrops) {
      for (const note of notes) {
        if (!note.shapes.length && !note.elements.length) continue;
        const kept = found.notes.some((saved) => saved.number === note.number
          && saved.screenIndex === note.screenIndex
          && JSON.stringify(saved.shapes) === JSON.stringify(note.shapes)
          && (!narrowed.includeElements
            || JSON.stringify(saved.elements.map((e) => e.frame)) === JSON.stringify(note.elements.map((e) => e.frame))));
        if (!kept) throw new ReviewFailure('To change crop regions on a private screenshot, edit the review on the Mac.');
      }
    }
    list[index] = {
      ...found,
      updatedAt: iso,
      editToken: nextDemoEditToken(device),
      prompt: prompt ?? found.prompt,
      outcome,
      context: narrowed,
      notes: notes.map((note) => sharedNote(note, narrowed, found.screen)),
    };
    return said(json(reviewJson(list[index])));
  });
}
