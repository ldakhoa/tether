// Pure visual-review state, element snapping, prompt formatting, and `save_review` / `list_reviews`
// / `get_review` protocol helpers for the paired browser page. Tested under Node without a browser.

import { RemoteRequestError, errorMessage } from '../types.ts';
import type { Point, Rect, RemoteResult, Size } from '../types.ts';
import { parseJSON, replyText } from './tools.ts';
import type { AgentsState } from './agents.ts';

export type ReviewTool = 'select' | 'rect' | 'arrow' | 'freehand' | 'text';
export type ReviewNoteKind = 'bug' | 'change' | 'question';
export type ReviewNoteStatus = 'open' | 'resolved' | 'accepted' | 'needsUser';

export interface ReviewColorPreset {
  hex: string;
  label: string;
}

export const REVIEW_COLORS: readonly ReviewColorPreset[] = [
  { hex: '#ff3b30', label: 'Red' },
  { hex: '#ff9f0a', label: 'Orange' },
  { hex: '#0a84ff', label: 'Blue' },
  { hex: '#30d158', label: 'Green' },
  { hex: '#bf5af2', label: 'Purple' },
  { hex: '#ffd60a', label: 'Yellow' },
];

export const DEFAULT_REVIEW_COLOR = '#ff3b30';

export interface ReviewElementAnchor {
  /** Ref from `describe_ui` (`@e9`). */
  ref?: string | null;
  /** Ref from Rust `ElementAnchor` JSON (`@e9`). */
  reference?: string | null;
  role: string;
  label?: string | null;
  identifier?: string | null;
  value?: string | null;
  frame: Rect;
  enabled?: boolean;
}

export type ReviewShape =
  | { kind: 'rect'; frame: Rect; color: string }
  | { kind: 'arrow'; from: Point; to: Point; color: string }
  | { kind: 'freehand'; points: Point[]; color: string }
  | { kind: 'text'; at: Point; text: string; color: string };

export interface DraftReviewNote {
  id: string;
  number: number;
  kind: ReviewNoteKind;
  text: string;
  shapes: ReviewShape[];
  elements: ReviewElementAnchor[];
  linkedNotes: number[];
}

export interface PendingReviewRequest {
  id: string;
  deviceId: string;
  deviceName: string;
  clientName?: string | null;
  client?: string | null;
  message: string;
  createdAt: string;
}

/** Displays the requester name from Rust's `clientName` (or legacy `client`), falling back to "Agent". */
export function pendingRequesterName(request: Pick<PendingReviewRequest, 'clientName' | 'client'>): string {
  for (const candidate of [request.clientName, request.client]) {
    if (typeof candidate === 'string' && candidate.trim()) return candidate.trim();
  }
  return 'Agent';
}

export interface ReviewSummaryRecord {
  id: string;
  createdAt: string;
  updatedAt?: string;
  editToken?: string | null;
  deviceId: string;
  deviceName: string;
  deviceKind: string;
  requestedBy?: string | null;
  prompt?: string | null;
  outcome: string;
  screenCount: number;
  noteCount: number;
  openNotes: number;
  resolvedNotes: number;
  acceptedNotes: number;
  needsUserNotes: number;
  firstScreenFile?: string | null;
  previewText?: string | null;
}

export interface ReviewListResult {
  reviews: ReviewSummaryRecord[];
  pending: PendingReviewRequest[];
}

export interface SavedReviewScreen {
  index: number;
  title?: string | null;
  bundleId?: string | null;
  size: Size;
  scale: number;
  imageFile: string;
  markedImageFile?: string | null;
  elements: ReviewElementAnchor[];
}

export interface SavedReviewNote {
  number: number;
  screenIndex: number;
  kind: ReviewNoteKind;
  text: string;
  shapes: ReviewShape[];
  elements: ReviewElementAnchor[];
  linkedNotes: number[];
  cropFile?: string | null;
  status: ReviewNoteStatus;
  resolution?: {
    summary: string;
    resolvedBy?: string | null;
    afterCropFile?: string | null;
  } | null;
}

export interface SavedReviewRecord {
  id: string;
  createdAt: string;
  updatedAt?: string;
  editToken?: string | null;
  deviceId: string;
  deviceName: string;
  deviceKind: string;
  requestedBy?: string | null;
  prompt?: string | null;
  outcome: string;
  context?: ReviewContextOptions;
  screens?: SavedReviewScreen[];
  notes: SavedReviewNote[];
  /** Inline PNG data URLs keyed by filename (`screen-1-marked.png`, `note-1.png`, etc.). */
  imagesByFile?: Record<string, string>;
}

export const NOTE_KIND_LABEL: Record<ReviewNoteKind, string> = {
  bug: 'Bug',
  change: 'Change',
  question: 'Question',
};

export interface ReviewContextOptions {
  includeScreenshot: boolean;
  includeCrops: boolean;
  includeElements: boolean;
  includeNetwork: boolean;
  includeLogs: boolean;
}

export const DEFAULT_REVIEW_CONTEXT: ReviewContextOptions = {
  includeScreenshot: true,
  includeCrops: true,
  includeElements: true,
  includeNetwork: false,
  includeLogs: false,
};

const CIRCLED = ['①', '②', '③', '④', '⑤', '⑥', '⑦', '⑧', '⑨', '⑩', '⑪', '⑫', '⑬', '⑭', '⑮', '⑯', '⑰', '⑱', '⑲', '⑳'];

export function circledNumber(n: number): string {
  return n >= 1 && n <= CIRCLED.length ? CIRCLED[n - 1] : `#${n}`;
}

export function reviewSummaryTitle(summary: ReviewSummaryRecord): string {
  const prompt = summary.prompt?.trim();
  if (prompt) return prompt;
  const preview = summary.previewText?.trim();
  if (preview) return preview;
  return `Review ${summary.id}`;
}

export function formatRelativeReviewTime(iso?: string | null, nowMs: number = Date.now()): string {
  if (!iso) return '';
  const ts = Date.parse(iso);
  if (!Number.isFinite(ts)) return '';
  const deltaSec = Math.max(0, (nowMs - ts) / 1000);
  if (deltaSec < 45) return 'Just now';
  if (deltaSec < 3600) return `${Math.floor(deltaSec / 60)}m ago`;
  if (deltaSec < 86_400) return `${Math.floor(deltaSec / 3600)}h ago`;
  return new Date(ts).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

export function elementRef(el: Pick<ReviewElementAnchor, 'ref' | 'reference'>): string {
  const raw = typeof el.ref === 'string' && el.ref.trim()
    ? el.ref.trim()
    : (typeof el.reference === 'string' ? el.reference.trim() : '');
  return raw;
}

export function elementKey(el: ReviewElementAnchor, index: number): string {
  const ref = elementRef(el);
  if (ref) return ref;
  const f = el.frame;
  return `${el.role}:${el.label ?? ''}:${el.identifier ?? ''}:${f ? `${Math.round(f.x)},${Math.round(f.y)}` : index}`;
}

export function elementChipTitle(el: ReviewElementAnchor): string {
  const parts: string[] = [];
  const ref = elementRef(el);
  if (ref) parts.push(ref);
  parts.push(el.role || 'Element');
  const label = el.label?.trim();
  const identifier = el.identifier?.trim();
  if (label) {
    const short = label.length > 26 ? `${label.slice(0, 25)}…` : label;
    parts.push(`“${short}”`);
  } else if (identifier) {
    parts.push(`#${identifier}`);
  }
  return parts.join(' ');
}

/** The 3D renderer stops updating the hidden flat canvas. It can still hold the other display. */
export function captureReviewCanvas(canvas: Pick<HTMLCanvasElement, 'hidden' | 'width' | 'height' | 'toDataURL'> | null): string | null {
  if (!canvas || canvas.hidden || !canvas.width || !canvas.height) return null;
  try {
    return canvas.toDataURL('image/png');
  } catch {
    return null; // Request an upright screenshot from the host instead.
  }
}

export function bytesToDataUrl(bytes: Uint8Array, mimeType = 'image/png'): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return `data:${mimeType};base64,${btoa(binary)}`;
}

export function normalizeElementAnchor(el: ReviewElementAnchor): ReviewElementAnchor {
  const ref = elementRef(el);
  return {
    ...el,
    ref: ref || null,
    reference: ref || null,
  };
}

export function savedNoteToDraft(note: SavedReviewNote, reviewId: string): DraftReviewNote {
  return {
    id: `${reviewId}-n${note.number}-${Math.random().toString(36).slice(2, 6)}`,
    number: note.number,
    kind: note.kind,
    text: note.text,
    shapes: Array.isArray(note.shapes) ? note.shapes : [],
    elements: Array.isArray(note.elements) ? note.elements.map(normalizeElementAnchor) : [],
    linkedNotes: Array.isArray(note.linkedNotes) ? [...note.linkedNotes] : [],
  };
}

function asRect(value: unknown): Rect | null {
  if (!value || typeof value !== 'object') return null;
  const obj = value as Record<string, unknown>;
  const x = Number(obj.x);
  const y = Number(obj.y);
  const width = Number(obj.width);
  const height = Number(obj.height);
  if (![x, y, width, height].every(Number.isFinite)) return null;
  return { x, y, width, height };
}

/** Parses `describe_ui({ refs: true, format: 'json' })` into flat `@e…` element anchors. */
export function parseRefElements(reply: RemoteResult): { screen: Size | null; elements: ReviewElementAnchor[] } {
  const text = replyText(reply, 'UI elements');
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { screen: null, elements: [] };
  }
  if (!parsed || typeof parsed !== 'object') return { screen: null, elements: [] };
  const obj = parsed as Record<string, unknown>;
  let screen: Size | null = null;
  if (obj.screen && typeof obj.screen === 'object') {
    const s = obj.screen as Record<string, unknown>;
    const width = Number(s.width);
    const height = Number(s.height);
    if (Number.isFinite(width) && Number.isFinite(height) && width > 0 && height > 0) {
      screen = { width, height };
    }
  }
  const list = Array.isArray(obj.elements) ? obj.elements : [];
  const elements: ReviewElementAnchor[] = [];
  for (const item of list) {
    if (!item || typeof item !== 'object') continue;
    const rec = item as Record<string, unknown>;
    const ref = typeof rec.ref === 'string' ? rec.ref : '';
    const role = typeof rec.role === 'string' ? rec.role : 'Element';
    const frame = asRect(rec.frame);
    if (!ref || !frame || frame.width <= 0 || frame.height <= 0) continue;
    elements.push({
      ref,
      role,
      label: typeof rec.label === 'string' ? rec.label : null,
      identifier: typeof rec.identifier === 'string' ? rec.identifier : null,
      value: typeof rec.value === 'string' ? rec.value : null,
      frame,
      enabled: typeof rec.enabled === 'boolean' ? rec.enabled : true,
    });
  }
  return { screen, elements };
}

/** Returns the smallest non-full-screen element containing `point` (upright device points). */
export function elementAtPoint(
  elements: readonly ReviewElementAnchor[],
  screen: Size | null,
  point: Point,
): ReviewElementAnchor | null {
  const screenArea = screen ? Math.max(1, screen.width * screen.height) : Infinity;
  let best: ReviewElementAnchor | null = null;
  let bestArea = Infinity;
  for (const el of elements) {
    const f = el.frame;
    const area = f.width * f.height;
    if (f.width < 4 || f.height < 4 || area >= screenArea * 0.85) continue;
    if (point.x >= f.x && point.x <= f.x + f.width && point.y >= f.y && point.y <= f.y + f.height) {
      if (area < bestArea) {
        best = el;
        bestArea = area;
      }
    }
  }
  return best;
}

/** Returns up to 4 most-specific elements overlapping `rect` (upright device points). */
export function elementsOverlappingRect(
  elements: readonly ReviewElementAnchor[],
  screen: Size | null,
  rect: Rect,
): ReviewElementAnchor[] {
  const nx = rect.width < 0 ? rect.x + rect.width : rect.x;
  const ny = rect.height < 0 ? rect.y + rect.height : rect.y;
  const nw = Math.abs(rect.width);
  const nh = Math.abs(rect.height);
  if (nw < 4 || nh < 4) {
    const hit = elementAtPoint(elements, screen, { x: nx, y: ny });
    return hit ? [hit] : [];
  }
  const screenArea = screen ? Math.max(1, screen.width * screen.height) : Infinity;
  const boxArea = Math.max(1, nw * nh);
  const matched: ReviewElementAnchor[] = [];
  for (const el of elements) {
    const f = el.frame;
    const area = f.width * f.height;
    if (f.width < 4 || f.height < 4 || area >= screenArea * 0.85) continue;
    const ix1 = Math.max(f.x, nx);
    const iy1 = Math.max(f.y, ny);
    const ix2 = Math.min(f.x + f.width, nx + nw);
    const iy2 = Math.min(f.y + f.height, ny + nh);
    if (ix2 <= ix1 || iy2 <= iy1) continue;
    const interArea = (ix2 - ix1) * (iy2 - iy1);
    const overlap = interArea / area;
    const boxCoverage = interArea / boxArea;
    if (overlap >= 0.45 || (boxCoverage >= 0.6 && area <= boxArea * 3.5)) {
      matched.push(el);
    }
  }
  matched.sort((a, b) => (a.frame.width * a.frame.height) - (b.frame.width * b.frame.height));
  return matched.slice(0, 4);
}

export function shapeBounds(shape: ReviewShape): Rect | null {
  switch (shape.kind) {
    case 'rect':
      return shape.frame;
    case 'arrow': {
      const x = Math.min(shape.from.x, shape.to.x);
      const y = Math.min(shape.from.y, shape.to.y);
      return {
        x,
        y,
        width: Math.max(1, Math.abs(shape.to.x - shape.from.x)),
        height: Math.max(1, Math.abs(shape.to.y - shape.from.y)),
      };
    }
    case 'freehand': {
      if (!shape.points.length) return null;
      let minX = Infinity;
      let minY = Infinity;
      let maxX = -Infinity;
      let maxY = -Infinity;
      for (const p of shape.points) {
        if (p.x < minX) minX = p.x;
        if (p.y < minY) minY = p.y;
        if (p.x > maxX) maxX = p.x;
        if (p.y > maxY) maxY = p.y;
      }
      return { x: minX, y: minY, width: Math.max(1, maxX - minX), height: Math.max(1, maxY - minY) };
    }
    case 'text':
      return { x: shape.at.x - 16, y: shape.at.y - 16, width: 32, height: 32 };
  }
}

export function shapeAnchor(shape: ReviewShape): Point | null {
  switch (shape.kind) {
    case 'rect':
      return { x: shape.frame.x, y: shape.frame.y };
    case 'arrow':
      return shape.from;
    case 'freehand':
      return shape.points[0] ?? null;
    case 'text':
      return shape.at;
  }
}

export function matchedElementsForShape(
  shape: ReviewShape,
  elements: readonly ReviewElementAnchor[],
  screen: Size | null,
  snap: boolean,
): ReviewElementAnchor[] {
  if (!snap) return [];
  switch (shape.kind) {
    case 'rect':
      return elementsOverlappingRect(elements, screen, shape.frame);
    case 'arrow': {
      const hit = elementAtPoint(elements, screen, shape.to);
      return hit ? [hit] : [];
    }
    case 'freehand': {
      const b = shapeBounds(shape);
      return b ? elementsOverlappingRect(elements, screen, b) : [];
    }
    case 'text': {
      const hit = elementAtPoint(elements, screen, shape.at);
      return hit ? [hit] : [];
    }
  }
}

export function addShapeToNotes(
  notes: readonly DraftReviewNote[],
  shape: ReviewShape,
  elements: readonly ReviewElementAnchor[],
  targetNoteId?: string | null,
  makeId: () => string = () => `n-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
): { notes: DraftReviewNote[]; activeId: string } {
  if (targetNoteId) {
    const idx = notes.findIndex((n) => n.id === targetNoteId);
    if (idx >= 0) {
      const existing = notes[idx];
      const merged = [...existing.elements];
      for (const el of elements) {
        const key = elementRef(el);
        if (!merged.some((e) => (key ? elementRef(e) === key : e === el))) merged.push(el);
      }
      const next = notes.slice();
      next[idx] = { ...existing, shapes: [...existing.shapes, shape], elements: merged };
      return { notes: next, activeId: existing.id };
    }
  }
  const number = notes.reduce((max, n) => Math.max(max, n.number), 0) + 1;
  const created: DraftReviewNote = {
    id: makeId(),
    number,
    kind: 'change',
    text: shape.kind === 'text' ? shape.text : '',
    shapes: [shape],
    elements: [...elements],
    linkedNotes: [],
  };
  return { notes: [...notes, created], activeId: created.id };
}

export function deleteAndRenumberNotes(notes: readonly DraftReviewNote[], noteId: string): DraftReviewNote[] {
  const removed = notes.find((n) => n.id === noteId);
  if (!removed) return [...notes];
  const remaining = notes.filter((n) => n.id !== noteId);
  const mapping = new Map<number, number>();
  remaining.forEach((n, index) => mapping.set(n.number, index + 1));
  return remaining.map((n, index) => ({
    ...n,
    number: index + 1,
    linkedNotes: n.linkedNotes
      .filter((num) => num !== removed.number)
      .map((num) => mapping.get(num))
      .filter((num): num is number => num !== undefined),
  }));
}

export type ReviewMutationAction = 'save' | 'delete' | 'update';

export function normalizeEditToken(value?: unknown): string | null {
  return typeof value === 'string' && value.trim().length > 0 ? value : null;
}

/** Normalizes an optional opaque host-supplied guest registration token without mutating it. */
export function normalizeDeviceRegistration(value?: unknown): string | null {
  return typeof value === 'string' && value.trim().length > 0 ? value : null;
}

/**
 * Builds the in-memory review ownership tuple for both direct and kept-session modes, including
 * the optional per-guest registration token so a booted-to-booted replacement on the same host,
 * device ID, and socket retires stale review state while ordinary renames stay unaffected.
 */
export function reviewOwnerKey(params: {
  hostId: string | null;
  deviceId: string | null;
  registrationId?: string | null;
  kept: boolean;
  holdSinceMs?: number | null;
  sessionLink?: string | null;
}): string | null {
  if (!params.hostId || !params.deviceId) return null;
  return JSON.stringify([
    params.hostId,
    params.deviceId,
    params.kept ? (params.holdSinceMs ?? null) : 'direct',
    params.sessionLink ?? null,
    normalizeDeviceRegistration(params.registrationId),
  ]);
}

export function missingEditTokenMessage(action: ReviewMutationAction = 'save'): string {
  switch (action) {
    case 'delete':
      return 'This review is missing its version token. Refresh Reviews and try deleting again.';
    case 'update':
      return 'This review is missing its version token. Refresh Reviews and reopen it before updating.';
    case 'save':
      return 'This review is missing its version token. Refresh Reviews and reopen it before saving.';
  }
}

export function staleReviewConflictMessage(action: ReviewMutationAction = 'save'): string {
  switch (action) {
    case 'delete':
      return 'This review changed since you loaded it. Refresh Reviews and check it before deleting.';
    case 'update':
      return 'This review changed since you opened it. Refresh Reviews and reopen it before updating.';
    case 'save':
      return 'This review changed since you opened it. Refresh Reviews and reopen it to apply your changes.';
  }
}

/** The clicked review is no longer the version the list showed. */
export function changedSinceSelectedMessage(): string {
  return 'This review changed since you selected it. Refresh Reviews and open it again.';
}

/**
 * A write whose reply does not prove the outcome. The host may or may not have applied it, so the
 * page keeps the draft and the person checks the list before trying again.
 */
export function unconfirmedWriteMessage(action: ReviewMutationAction = 'save'): string {
  const what = action === 'delete' ? 'deleted' : action === 'update' ? 'updated' : 'saved';
  return `Tether’s reply could not be confirmed, so the review may or may not have been ${what}. Your changes are kept here. Refresh Reviews and check before trying again.`;
}

/** Narrows `selected` to what the saved review originally shared; an edit can never widen it. */
export function limitReviewContext(selected: ReviewContextOptions, limits: ReviewContextOptions): ReviewContextOptions {
  return {
    includeScreenshot: selected.includeScreenshot && limits.includeScreenshot,
    includeCrops: selected.includeCrops && limits.includeCrops,
    includeElements: selected.includeElements && limits.includeElements,
    includeNetwork: selected.includeNetwork && limits.includeNetwork,
    includeLogs: selected.includeLogs && limits.includeLogs,
  };
}

export function formatReviewMutationError(error: unknown, action: ReviewMutationAction = 'save'): string {
  const raw = errorMessage(error).trim();
  if (!raw) return staleReviewConflictMessage(action);
  if (/\brefresh\b/i.test(raw)) return raw;
  if (/edit[_ ]?token|stale|conflict|changed|out of date|outdated|not found|deleted|replaced|version|mismatch/i.test(raw)) {
    return `${raw.replace(/\.?$/, '.')} Refresh Reviews to see the latest version.`;
  }
  return raw;
}

export function checkReviewVersionMatch(
  expectedToken: string | null | undefined,
  latestSummary?: Pick<ReviewSummaryRecord, 'editToken'> | null,
  action: ReviewMutationAction = 'save',
): string | null {
  const token = normalizeEditToken(expectedToken);
  if (!token) return missingEditTokenMessage(action);
  const latest = normalizeEditToken(latestSummary?.editToken);
  if (latest && latest !== token) return staleReviewConflictMessage(action);
  return null;
}

function isStaleReplyError(error: unknown): boolean {
  return error instanceof Error && error.name === 'StaleReply';
}

/** Builds arguments for the remote `save_review` host tool (new review or in-place update). */
export function buildSaveReviewArgs(options: {
  reviewId?: string | null;
  editToken?: string | null;
  requestId?: string | null;
  outcome?: 'submitted' | 'approved' | 'declined';
  prompt?: string | null;
  title?: string | null;
  notes: readonly DraftReviewNote[];
  context?: ReviewContextOptions;
  /** What the saved review originally shared; the host never widens past it, and neither does this. */
  contextLimits?: ReviewContextOptions;
  /** Pinned opaque guest registration token for host verification before live capture/save. */
  deviceRegistration?: string | null;
}): Record<string, unknown> {
  const requested = options.context ?? DEFAULT_REVIEW_CONTEXT;
  const context = options.contextLimits ? limitReviewContext(requested, options.contextLimits) : requested;
  const args: Record<string, unknown> = {
    outcome: options.outcome ?? (options.notes.length === 0 ? 'approved' : 'submitted'),
    format: 'json',
    context: {
      includeScreenshot: context.includeScreenshot,
      includeCrops: context.includeCrops,
      includeElements: context.includeElements,
      includeNetwork: context.includeNetwork,
      includeLogs: context.includeLogs,
    },
  };
  if (options.reviewId) {
    const token = normalizeEditToken(options.editToken);
    if (!token) throw new Error(missingEditTokenMessage('save'));
    args.review_id = options.reviewId;
    args.edit_token = token;
  }
  if (options.requestId) args.request_id = options.requestId;
  if (options.prompt) args.prompt = options.prompt;
  if (options.title) args.title = options.title;
  const registration = normalizeDeviceRegistration(options.deviceRegistration);
  if (registration) args.device_registration = registration;
  if (options.notes.length > 0) {
    args.notes = options.notes.map((n) => ({
      number: n.number,
      kind: n.kind,
      text: n.text.trim(),
      shapes: n.shapes,
      elements: context.includeElements
        ? n.elements.map((el) => {
            const ref = elementRef(el);
            return ref ? { ...el, ref, reference: ref } : el;
          })
        : [],
      linked_notes: n.linkedNotes,
    }));
  }
  return args;
}

export function buildDeleteReviewArgs(
  reviewId: string,
  editToken?: string | null,
  deviceRegistration?: string | null,
): Record<string, unknown> {
  const token = normalizeEditToken(editToken);
  if (!token) throw new Error(missingEditTokenMessage('delete'));
  const args: Record<string, unknown> = { review_id: reviewId, edit_token: token, remove: true };
  const registration = normalizeDeviceRegistration(deviceRegistration);
  if (registration) args.device_registration = registration;
  return args;
}

export function buildNoteStatusArgs(
  reviewId: string,
  note: number,
  status: 'open' | 'accepted',
  editToken?: string | null,
  comment?: string,
  deviceRegistration?: string | null,
): Record<string, unknown> {
  const token = normalizeEditToken(editToken);
  if (!token) throw new Error(missingEditTokenMessage('update'));
  const note_status: Record<string, unknown> = { note, status };
  const trimmed = comment?.trim();
  if (trimmed) note_status.comment = trimmed;
  const args: Record<string, unknown> = { review_id: reviewId, edit_token: token, format: 'json', note_status };
  const registration = normalizeDeviceRegistration(deviceRegistration);
  if (registration) args.device_registration = registration;
  return args;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

/**
 * Parses `list_reviews({ format: 'json' })`. Throws when the reply is not a list the host could have
 * sent (empty, truncated, not JSON, missing `reviews` or `pending`, a missing device or an
 * ambiguous id), so a broken reply is never taken for an empty list.
 */
export function parseReviewList(reply: RemoteResult): ReviewListResult {
  const unreadable = () => new Error('Tether sent a review list the page cannot read. Refresh Reviews to try again.');
  const parsed = parseJSON<unknown>(reply, 'review list');
  if (!isRecord(parsed) || !Array.isArray(parsed.reviews) || !Array.isArray(parsed.pending)) {
    throw unreadable();
  }
  const seen = new Set<string>();
  function entry(item: unknown): Record<string, unknown> {
    if (!isRecord(item) || typeof item.id !== 'string' || !item.id.trim() || seen.has(item.id)
        || typeof item.deviceId !== 'string' || !item.deviceId.trim()) {
      throw unreadable();
    }
    seen.add(item.id);
    return item;
  }
  const reviews = parsed.reviews.map((value) => {
    const item = entry(value);
    return {
      ...(item as unknown as ReviewSummaryRecord),
      editToken: normalizeEditToken(item.editToken),
    };
  });
  seen.clear();
  const pending = parsed.pending.map((value) => {
    const item = entry(value);
    const requester = typeof item.clientName === 'string' && item.clientName.trim()
      ? item.clientName.trim()
      : (typeof item.client === 'string' && item.client.trim() ? item.client.trim() : null);
    return {
      ...(item as unknown as PendingReviewRequest),
      clientName: requester,
      client: requester,
    };
  });
  return { reviews, pending };
}

/** Parses `get_review({ format: 'json', ... })`, normalizing `@e…` element refs and inline PNG images. */
export function parseReviewDetail(reply: RemoteResult): SavedReviewRecord | null {
  const text = replyText(reply, 'review');
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== 'object') return null;
  const obj = parsed as Record<string, unknown>;
  if (typeof obj.id !== 'string' || !obj.id.trim()) return null;
  const rawRecord = obj as unknown as SavedReviewRecord & { inlineImages?: string[] };

  const screens = Array.isArray(rawRecord.screens)
    ? rawRecord.screens.map((s) => ({
        ...s,
        imageFile: typeof s.imageFile === 'string' ? s.imageFile : '',
        markedImageFile: typeof s.markedImageFile === 'string' ? s.markedImageFile : null,
        elements: Array.isArray(s.elements) ? s.elements.map(normalizeElementAnchor) : [],
      }))
    : undefined;

  const notes = Array.isArray(rawRecord.notes)
    ? rawRecord.notes.map((n) => ({
        ...n,
        shapes: Array.isArray(n.shapes) ? n.shapes : [],
        elements: Array.isArray(n.elements) ? n.elements.map(normalizeElementAnchor) : [],
        linkedNotes: Array.isArray(n.linkedNotes) ? n.linkedNotes : [],
      }))
    : [];

  const imagesByFile: Record<string, string> = {};
  if (reply.type === 'tool' && Array.isArray(reply.images) && reply.images.length > 0) {
    const names = Array.isArray(rawRecord.inlineImages) ? rawRecord.inlineImages : [];
    for (let i = 0; i < reply.images.length; i += 1) {
      const img = reply.images[i];
      if (!img?.data?.length) continue;
      // The host names every inline file. An unnamed picture is never assumed to be a screen.
      const filename = nonEmptyFilename(names[i]) ?? `image-${i}.png`;
      imagesByFile[filename] = bytesToDataUrl(img.data, img.mimeType || 'image/png');
    }
  }

  return {
    ...rawRecord,
    editToken: normalizeEditToken((rawRecord as unknown as Record<string, unknown>).editToken),
    screens,
    notes,
    imagesByFile: Object.keys(imagesByFile).length > 0 ? imagesByFile : undefined,
  };
}

function nonEmptyFilename(file?: string | null): string | null {
  return typeof file === 'string' && file.trim().length > 0 ? file : null;
}

/** Returns the shared screenshot preview for `screen`, never falling back to a note crop. */
export function screenPreviewImage(
  review: Pick<SavedReviewRecord, 'context' | 'imagesByFile'>,
  screen?: Pick<SavedReviewScreen, 'imageFile' | 'markedImageFile'> | null,
): string | null {
  if (!screen || review.context?.includeScreenshot === false || !review.imagesByFile) {
    return null;
  }
  for (const candidate of [screen.markedImageFile, screen.imageFile]) {
    const file = nonEmptyFilename(candidate);
    if (file && review.imagesByFile[file]) {
      return review.imagesByFile[file];
    }
  }
  return null;
}

/**
 * Returns the shared screenshot for editing `screen`, preferring the raw screen over the marked
 * render and never falling back to a note crop.
 */
export function screenEditImage(
  review: Pick<SavedReviewRecord, 'context' | 'imagesByFile'>,
  screen?: Pick<SavedReviewScreen, 'imageFile' | 'markedImageFile'> | null,
): string | null {
  if (!screen || review.context?.includeScreenshot === false || !review.imagesByFile) {
    return null;
  }
  for (const candidate of [screen.imageFile, screen.markedImageFile]) {
    const file = nonEmptyFilename(candidate);
    if (file && review.imagesByFile[file]) {
      return review.imagesByFile[file];
    }
  }
  return null;
}

export interface PreparedSavedReviewEdit {
  reviewId: string;
  editToken: string | null;
  frozenUrl: string | null;
  elements: ReviewElementAnchor[];
  notes: DraftReviewNote[];
  initialTargetId: string | null;
  context: ReviewContextOptions;
}

/**
 * Converts a `get_review` record into editor state for `deviceId`, rejecting replies belonging
 * to another device, keeping raw ahead of marked for screen editing, and honoring screenshot and
 * element exclusions without promoting note crops.
 */
export function prepareSavedReviewEdit(
  saved: SavedReviewRecord,
  options: {
    deviceId: string;
    initialNoteNumber?: number;
  },
): PreparedSavedReviewEdit | null {
  if (saved.deviceId !== options.deviceId) {
    return null;
  }
  const context: ReviewContextOptions = saved.context
    ? { ...DEFAULT_REVIEW_CONTEXT, ...saved.context }
    : { ...DEFAULT_REVIEW_CONTEXT };
  const includeElements = context.includeElements;
  const firstScreen = saved.screens?.[0];
  const frozenUrl = screenEditImage({ context, imagesByFile: saved.imagesByFile }, firstScreen);
  const elements = includeElements && firstScreen ? [...firstScreen.elements] : [];
  const notes = saved.notes.map((note) => {
    const draft = savedNoteToDraft(note, saved.id);
    return includeElements ? draft : { ...draft, elements: [] };
  });
  const initialTargetId = options.initialNoteNumber
    ? (notes.find((n) => n.number === options.initialNoteNumber)?.id ?? null)
    : null;
  return {
    reviewId: saved.id,
    editToken: normalizeEditToken(saved.editToken),
    frozenUrl,
    elements,
    notes,
    initialTargetId,
    context,
  };
}

export interface SavedReviewEditSnapshot {
  token: number;
  deviceId: string | null;
  connection: unknown;
  /** Pinned opaque guest registration token when supplied by the host; null/undefined on older hosts. */
  deviceRegistration?: string | null;
  /** Set by the Review tab: a reply that arrives while the tab is hidden or unmounted is stale. */
  active?: boolean;
}

export type ReviewTabScopeSnapshot = SavedReviewEditSnapshot & { active: boolean };

export type SavedReviewEditOutcome =
  | { status: 'ready'; edit: PreparedSavedReviewEdit }
  | { status: 'stale' }
  | { status: 'unavailable' }
  | { status: 'error'; error: unknown };

/**
 * Checks whether an in-flight reply still belongs to the active request token, selected device,
 * guest registration, connection and (for the Review tab) visible view.
 */
export function isSavedReviewEditCurrent(
  expected: SavedReviewEditSnapshot,
  current: SavedReviewEditSnapshot,
): boolean {
  return (
    expected.connection !== null &&
    expected.deviceId !== null &&
    expected.active !== false &&
    current.active !== false &&
    current.token === expected.token &&
    current.deviceId === expected.deviceId &&
    current.connection === expected.connection &&
    normalizeDeviceRegistration(current.deviceRegistration) === normalizeDeviceRegistration(expected.deviceRegistration)
  );
}

/** Why a saved review cannot be edited here, or null: the page edits one screen. */
export function unsupportedSavedReviewEditMessage(saved: Pick<SavedReviewRecord, 'screens' | 'notes'>): string | null {
  const screens = saved.screens?.length ?? 0;
  if (screens > 1) {
    return `This review has ${screens} screens. Editing several screens is only available on the Mac, so open it there to change it.`;
  }
  const later = saved.notes.find((note) => Number((note as { screenIndex?: unknown }).screenIndex ?? 1) !== 1);
  if (later) {
    return `Note ${later.number} belongs to screen ${String(later.screenIndex)}. Editing it is only available on the Mac, so open the review there to change it.`;
  }
  return null;
}

/**
 * Fetches and prepares a saved review for editing, returning `{ status: 'stale' }` whenever the
 * selected device, connection, or edit token changed before the reply arrived, or if the reply
 * belongs to another review or device (or names no device). `expectedEditToken` is the version the
 * person clicked: an absent or different version, or a missing `editToken` on the reply, is an
 * error with refresh advice, and so is a review with several screens or notes on a later screen.
 */
export async function loadSavedReviewEdit(options: {
  reviewId: string;
  /** The `editToken` of the summary or detail that was clicked. */
  expectedEditToken: string | null | undefined;
  initialNoteNumber?: number;
  expected: SavedReviewEditSnapshot;
  current: () => SavedReviewEditSnapshot;
  fetchReview: () => Promise<RemoteResult>;
}): Promise<SavedReviewEditOutcome> {
  if (!options.expected.connection || !options.expected.deviceId) {
    return { status: 'stale' };
  }
  try {
    const reply = await options.fetchReview();
    if (!isSavedReviewEditCurrent(options.expected, options.current())) {
      return { status: 'stale' };
    }
    if (reply.type === 'tool' && reply.isError) {
      return { status: 'error', error: new Error(formatReviewMutationError(reply.text, 'save')) };
    }
    const saved = parseReviewDetail(reply);
    if (!saved) {
      return { status: 'unavailable' };
    }
    if (saved.id !== options.reviewId || saved.deviceId !== options.expected.deviceId) {
      return { status: 'stale' };
    }
    const expectedToken = normalizeEditToken(options.expectedEditToken);
    const savedToken = normalizeEditToken(saved.editToken);
    if (!expectedToken || !savedToken) {
      return { status: 'error', error: new Error(missingEditTokenMessage('save')) };
    }
    if (expectedToken !== savedToken) {
      return { status: 'error', error: new Error(changedSinceSelectedMessage()) };
    }
    const unsupported = unsupportedSavedReviewEditMessage(saved);
    if (unsupported) {
      return { status: 'error', error: new Error(unsupported) };
    }
    const edit = prepareSavedReviewEdit(saved, {
      deviceId: options.expected.deviceId,
      initialNoteNumber: options.initialNoteNumber,
    });
    if (!edit) {
      return { status: 'stale' };
    }
    return { status: 'ready', edit };
  } catch (error) {
    if (isStaleReplyError(error) || !isSavedReviewEditCurrent(options.expected, options.current())) {
      return { status: 'stale' };
    }
    return { status: 'error', error };
  }
}

export type SubmitSavedReviewOutcome =
  | { status: 'saved'; review: SavedReviewRecord | null; acknowledged?: 'approved' | 'declined' }
  | { status: 'stale' }
  /** `unconfirmed`: the reply did not prove the outcome, so the draft must be kept and not resent. */
  | { status: 'error'; message: string; unconfirmed?: boolean };

const ACKNOWLEDGEMENT = {
  declined: 'Declined the review request.',
  approved: 'Approved the screen with no notes.',
} as const;

function toolReply(reply: RemoteResult): Extract<RemoteResult, { type: 'tool' }> | null {
  return reply.type === 'tool' && !reply.isError && !reply.truncated ? reply : null;
}

function acknowledged(reply: RemoteResult, text: string): boolean {
  return toolReply(reply)?.text.trim() === text;
}

/**
 * Reads a write's JSON record and keeps it only when it proves the write: the right review (when
 * one is named) on the selected device, with a rotated version token, and the notes or note status
 * that were sent. Returns null for anything else, including `{}`, prose, truncated text and an
 * empty id.
 */
function confirmedRecord(reply: RemoteResult, check: {
  deviceId: string;
  reviewId?: string;
  previousToken?: string | null;
  outcome?: unknown;
  noteNumbers?: number[];
  note?: { number: number; status: string };
}): SavedReviewRecord | null {
  if (!toolReply(reply)) return null;
  let record: SavedReviewRecord | null;
  try {
    record = parseReviewDetail(reply);
  } catch {
    return null;
  }
  if (!record) return null;
  if (check.reviewId !== undefined && record.id !== check.reviewId) return null;
  if (record.deviceId !== check.deviceId) return null;
  const token = normalizeEditToken(record.editToken);
  if (!token || (check.previousToken && token === check.previousToken)) return null;
  if (typeof check.outcome === 'string' && record.outcome !== check.outcome) return null;
  if (check.noteNumbers) {
    const numbers = record.notes.map((note) => note.number);
    if (numbers.length !== check.noteNumbers.length || numbers.some((n, i) => n !== check.noteNumbers![i])) return null;
  }
  if (check.note) {
    const note = record.notes.find((item) => item.number === check.note!.number);
    if (!note || note.status !== check.note.status) return null;
  }
  return record;
}

/** Whether a write failure is a timeout after work may already have started on the host. */
export function isUncertainWriteTimeoutError(error: unknown): boolean {
  if (error instanceof RemoteRequestError && /time[_ ]?out/i.test(error.code)) {
    return true;
  }
  return /took longer than \d+ seconds|timed?\s*out|timeout/i.test(errorMessage(error));
}

/**
 * Submits a new review, pending answer, or versioned edit while refusing cross-session drafts,
 * requiring `edit_token` only for existing reviews, and formatting conflicts with refresh guidance.
 * The reply must prove the write for its kind (see the host's `save_review`): a pending approval
 * or decline is the host's acknowledgement text, a new review or an edit is the saved record on
 * this device (an edit also with a rotated token and the sent notes). Any other non-error reply is
 * an unconfirmed error, so the page keeps the draft and never resends it.
 */
export async function submitSavedReview(params: {
  expected: SavedReviewEditSnapshot;
  current: () => SavedReviewEditSnapshot;
  options: Parameters<typeof buildSaveReviewArgs>[0];
  sendSave: (args: Record<string, unknown>) => Promise<RemoteResult>;
}): Promise<SubmitSavedReviewOutcome> {
  if (!isSavedReviewEditCurrent(params.expected, params.current())) {
    return { status: 'stale' };
  }
  let args: Record<string, unknown>;
  try {
    args = buildSaveReviewArgs(params.options);
  } catch (error) {
    return { status: 'error', message: formatReviewMutationError(error, 'save') };
  }
  const unconfirmed = (): SubmitSavedReviewOutcome =>
    ({ status: 'error', message: unconfirmedWriteMessage('save'), unconfirmed: true });
  try {
    const reply = await params.sendSave(args);
    if (!isSavedReviewEditCurrent(params.expected, params.current())) {
      return { status: 'stale' };
    }
    if (reply.type === 'tool' && reply.isError) {
      if (isUncertainWriteTimeoutError(reply.text)) return unconfirmed();
      return { status: 'error', message: formatReviewMutationError(reply.text, 'save') };
    }
    // An edit wins over a pending request id: the host answers the review it is editing.
    const answers = args.review_id === undefined && typeof args.request_id === 'string'
      ? (args.outcome === 'declined' ? 'declined' : args.outcome === 'approved' && args.notes === undefined ? 'approved' : null)
      : null;
    if (answers) {
      return acknowledged(reply, ACKNOWLEDGEMENT[answers])
        ? { status: 'saved', review: null, acknowledged: answers }
        : unconfirmed();
    }
    const sentNotes = Array.isArray(args.notes) ? (args.notes as Array<{ number: number }>) : [];
    const record = confirmedRecord(reply, {
      deviceId: params.expected.deviceId!,
      reviewId: typeof args.review_id === 'string' ? args.review_id : undefined,
      previousToken: typeof args.edit_token === 'string' ? args.edit_token : null,
      outcome: args.outcome,
      noteNumbers: sentNotes.map((note) => note.number),
    });
    return record ? { status: 'saved', review: record } : unconfirmed();
  } catch (error) {
    if (isStaleReplyError(error) || !isSavedReviewEditCurrent(params.expected, params.current())) {
      return { status: 'stale' };
    }
    if (isUncertainWriteTimeoutError(error)) {
      return unconfirmed();
    }
    return { status: 'error', message: formatReviewMutationError(error, 'save') };
  }
}

export type MutateSavedReviewOutcome =
  | { status: 'ok'; review: SavedReviewRecord | null }
  | { status: 'stale' }
  /** `unconfirmed`: the reply did not prove the outcome, so nothing may be cleared or resent. */
  | { status: 'error'; message: string; unconfirmed?: boolean };

/**
 * Runs a versioned delete or note-status `save_review` mutation using the exact `editToken` from
 * the summary or detail acted on. Refuses absent or locally detectable stale tokens before sending
 * and never retries with a freshly fetched token. A delete must be acknowledged with the host's
 * "Deleted review <id>." sentence (`review: null`); a note-status change must return that review's
 * record on this device with a rotated token and the requested status on the requested note.
 * Anything else is an unconfirmed error.
 */
export async function mutateSavedReview(params: {
  action: 'delete' | 'update';
  reviewId: string;
  editToken: string | null | undefined;
  latestSummary?: Pick<ReviewSummaryRecord, 'editToken'> | null;
  expected: SavedReviewEditSnapshot;
  current: () => SavedReviewEditSnapshot;
  buildArgs: (editToken: string) => Record<string, unknown>;
  sendSave: (args: Record<string, unknown>) => Promise<RemoteResult>;
}): Promise<MutateSavedReviewOutcome> {
  if (!isSavedReviewEditCurrent(params.expected, params.current())) {
    return { status: 'stale' };
  }
  const versionError = checkReviewVersionMatch(params.editToken, params.latestSummary, params.action);
  if (versionError) {
    return { status: 'error', message: versionError };
  }
  const token = normalizeEditToken(params.editToken)!;
  const unconfirmed = (): MutateSavedReviewOutcome =>
    ({ status: 'error', message: unconfirmedWriteMessage(params.action), unconfirmed: true });
  try {
    const args = params.buildArgs(token);
    const reply = await params.sendSave(args);
    if (!isSavedReviewEditCurrent(params.expected, params.current())) {
      return { status: 'stale' };
    }
    if (reply.type === 'tool' && reply.isError) {
      if (isUncertainWriteTimeoutError(reply.text)) return unconfirmed();
      return { status: 'error', message: formatReviewMutationError(reply.text, params.action) };
    }
    const reviewId = typeof args.review_id === 'string' ? args.review_id : params.reviewId;
    if (params.action === 'delete') {
      return acknowledged(reply, `Deleted review ${reviewId}.`) ? { status: 'ok', review: null } : unconfirmed();
    }
    const update = isRecord(args.note_status) ? args.note_status : null;
    const record = confirmedRecord(reply, {
      deviceId: params.expected.deviceId!,
      reviewId,
      previousToken: token,
      note: update && typeof update.note === 'number' && typeof update.status === 'string'
        ? { number: update.note, status: update.status }
        : undefined,
    });
    return record ? { status: 'ok', review: record } : unconfirmed();
  } catch (error) {
    if (isStaleReplyError(error) || !isSavedReviewEditCurrent(params.expected, params.current())) {
      return { status: 'stale' };
    }
    if (isUncertainWriteTimeoutError(error)) {
      return unconfirmed();
    }
    return { status: 'error', message: formatReviewMutationError(error, params.action) };
  }
}

export type LoadReviewListOutcome =
  | { status: 'ready'; list: ReviewListResult; cacheChanged: boolean }
  | { status: 'stale' }
  | { status: 'error'; message: string };

export async function loadReviewList(params: {
  expected: ReviewTabScopeSnapshot;
  current: () => ReviewTabScopeSnapshot;
  cache: ReviewThumbnailCache;
  fetchList: () => Promise<RemoteResult>;
  onPending?: (pending: readonly PendingReviewRequest[]) => void;
}): Promise<LoadReviewListOutcome> {
  if (!isSavedReviewEditCurrent(params.expected, params.current())) {
    return { status: 'stale' };
  }
  try {
    const reply = await params.fetchList();
    const latest = params.current();
    if (!isSavedReviewEditCurrent(params.expected, latest)) {
      const sameTarget = (
        params.expected.connection !== null &&
        params.expected.deviceId !== null &&
        latest.deviceId === params.expected.deviceId &&
        latest.connection === params.expected.connection &&
        normalizeDeviceRegistration(latest.deviceRegistration) === normalizeDeviceRegistration(params.expected.deviceRegistration)
      );
      if (sameTarget && params.onPending && !(reply.type === 'tool' && reply.isError)) {
        try {
          const parsed = parseReviewList(reply);
          const deviceId = params.expected.deviceId!;
          params.onPending(parsed.pending.filter((item) => item.deviceId === deviceId));
        } catch {
          // History view was already cancelled; ignore unreadable replies.
        }
      }
      return { status: 'stale' };
    }
    if (reply.type === 'tool' && reply.isError) {
      return { status: 'error', message: errorMessage(reply.text) };
    }
    const parsed = parseReviewList(reply);
    const deviceId = params.expected.deviceId!;
    const reviews = parsed.reviews.filter((item) => item.deviceId === deviceId);
    const pending = parsed.pending.filter((item) => item.deviceId === deviceId);
    const cacheChanged = params.cache.reconcileSummaries(deviceId, reviews, {
      scope: params.expected.connection as object | string,
    });
    params.onPending?.(pending);
    return { status: 'ready', list: { reviews, pending }, cacheChanged };
  } catch (error) {
    if (isStaleReplyError(error) || !isSavedReviewEditCurrent(params.expected, params.current())) {
      return { status: 'stale' };
    }
    return { status: 'error', message: errorMessage(error) };
  }
}

export type LoadReviewDetailOutcome =
  | { status: 'ready'; detail: SavedReviewRecord; cacheChanged: boolean }
  | { status: 'stale' }
  | { status: 'unavailable' }
  /** `cacheChanged`: the obsolete thumbnail of a changed version was evicted. */
  | { status: 'error'; message: string; cacheChanged?: boolean };

/**
 * Fetches a review's detail. `expectedSummary` returns the summary that was clicked: a detail of
 * another version (token, or revision when neither has a token) is reported as an error with
 * refresh advice, and the thumbnail cached for the older version is evicted.
 */
export async function loadReviewDetail(params: {
  reviewId: string;
  expected: ReviewTabScopeSnapshot;
  current: () => ReviewTabScopeSnapshot;
  cache: ReviewThumbnailCache;
  expectedSummary?: () => Pick<ReviewSummaryRecord, 'id' | 'createdAt' | 'updatedAt' | 'editToken' | 'firstScreenFile'> | null;
  fetchDetail: () => Promise<RemoteResult>;
}): Promise<LoadReviewDetailOutcome> {
  if (!isSavedReviewEditCurrent(params.expected, params.current())) {
    return { status: 'stale' };
  }
  try {
    const reply = await params.fetchDetail();
    if (!isSavedReviewEditCurrent(params.expected, params.current())) {
      return { status: 'stale' };
    }
    if (reply.type === 'tool' && reply.isError) {
      return { status: 'error', message: errorMessage(reply.text) };
    }
    const detail = parseReviewDetail(reply);
    if (!detail) {
      return { status: 'unavailable' };
    }
    const deviceId = params.expected.deviceId!;
    if (detail.deviceId !== deviceId || detail.id !== params.reviewId) {
      return { status: 'stale' };
    }
    const scope = params.expected.connection as object | string;
    const expectedSummary = params.expectedSummary?.() ?? null;
    if (expectedSummary) {
      if (expectedSummary.id !== detail.id) {
        return { status: 'stale' };
      }
      if (
        normalizeEditToken(expectedSummary.editToken) !== normalizeEditToken(detail.editToken)
        || reviewVersion(expectedSummary) !== reviewVersion(detail)
      ) {
        const cacheChanged = params.cache.delete(deviceId, detail.id, { scope });
        return { status: 'error', message: changedSinceSelectedMessage(), cacheChanged };
      }
    }
    const cacheChanged = params.cache.syncFromDetail(deviceId, detail, { scope, expectedSummary });
    return { status: 'ready', detail, cacheChanged };
  } catch (error) {
    if (isStaleReplyError(error) || !isSavedReviewEditCurrent(params.expected, params.current())) {
      return { status: 'stale' };
    }
    return { status: 'error', message: errorMessage(error) };
  }
}

/** Returns screen 1's shared filename and data URL for list thumbnails, or null if unshared. */
export function reviewThumbnailEntry(
  review: Pick<SavedReviewRecord, 'context' | 'screens' | 'imagesByFile'>,
): { file: string; dataUrl: string } | null {
  if (review.context?.includeScreenshot === false || !review.imagesByFile) {
    return null;
  }
  const firstScreen = review.screens?.[0];
  if (!firstScreen) return null;
  for (const candidate of [firstScreen.markedImageFile, firstScreen.imageFile]) {
    const file = nonEmptyFilename(candidate);
    if (file && review.imagesByFile[file]) {
      return { file, dataUrl: review.imagesByFile[file] };
    }
  }
  return null;
}

/** Returns a note's shared before/after crops, respecting `context.includeCrops`. */
export function noteCropImages(
  review: Pick<SavedReviewRecord, 'context' | 'imagesByFile'>,
  note: Pick<SavedReviewNote, 'cropFile' | 'resolution'>,
): { before?: string; after?: string } {
  if (review.context?.includeCrops === false || !review.imagesByFile) {
    return {};
  }
  const beforeFile = nonEmptyFilename(note.cropFile);
  const afterFile = nonEmptyFilename(note.resolution?.afterCropFile);
  const before = beforeFile ? review.imagesByFile[beforeFile] : undefined;
  const after = afterFile ? review.imagesByFile[afterFile] : undefined;
  const out: { before?: string; after?: string } = {};
  if (before) out.before = before;
  if (after) out.after = after;
  return out;
}

/** Keeps only previously fetched inline images still permitted and referenced by `review`. */
export function retainReviewImages(
  review: Pick<SavedReviewRecord, 'context' | 'screens' | 'notes'>,
  prevImages?: Record<string, string>,
): Record<string, string> | undefined {
  if (!prevImages) return undefined;
  const allowed = new Set<string>();
  if (review.context?.includeScreenshot !== false) {
    for (const screen of review.screens ?? []) {
      const marked = nonEmptyFilename(screen.markedImageFile);
      const raw = nonEmptyFilename(screen.imageFile);
      if (marked) allowed.add(marked);
      if (raw) allowed.add(raw);
    }
  }
  if (review.context?.includeCrops !== false) {
    for (const note of review.notes) {
      const before = nonEmptyFilename(note.cropFile);
      const after = nonEmptyFilename(note.resolution?.afterCropFile);
      if (before) allowed.add(before);
      if (after) allowed.add(after);
    }
  }
  const retained: Record<string, string> = {};
  for (const [file, dataUrl] of Object.entries(prevImages)) {
    if (allowed.has(file)) retained[file] = dataUrl;
  }
  return Object.keys(retained).length > 0 ? retained : undefined;
}

interface CachedReviewThumbnail {
  version: string;
  editToken: string | null;
  file: string;
  dataUrl: string;
}

export interface ReviewThumbnailCacheOptions {
  scope?: object | string;
}

export interface ReviewThumbnailSyncOptions extends ReviewThumbnailCacheOptions {
  expectedSummary?: Pick<ReviewSummaryRecord, 'id' | 'createdAt' | 'updatedAt' | 'editToken' | 'firstScreenFile'> | null;
}

function reviewVersion(item: Pick<ReviewSummaryRecord, 'createdAt' | 'updatedAt'>): string {
  return item.updatedAt ?? item.createdAt;
}

/**
 * Caches shared screen-1 thumbnails per connection scope, device, and review, keyed by revision,
 * editToken, and filename so reconnecting, disabling Screenshot, or replacing a review ID evicts
 * stale thumbnails and never caches crops.
 */
export class ReviewThumbnailCache {
  readonly #entries = new Map<string, CachedReviewThumbnail>();
  readonly #scopeIds = new WeakMap<object, number>();
  #nextScopeId = 1;

  #scopeKey(scope?: object | string): string {
    if (scope === undefined) return 'default';
    if (typeof scope === 'string') return `s:${scope}`;
    let id = this.#scopeIds.get(scope);
    if (!id) {
      id = this.#nextScopeId++;
      this.#scopeIds.set(scope, id);
    }
    return `o:${id}`;
  }

  #key(deviceId: string, reviewId: string, scope?: object | string): string {
    return `${this.#scopeKey(scope)}|${deviceId}|${reviewId}`;
  }

  getForSummary(
    deviceId: string,
    summary: Pick<ReviewSummaryRecord, 'id' | 'createdAt' | 'updatedAt' | 'editToken' | 'firstScreenFile'>,
    options?: ReviewThumbnailCacheOptions,
  ): string | undefined {
    const file = nonEmptyFilename(summary.firstScreenFile);
    if (!file) return undefined;
    const entry = this.#entries.get(this.#key(deviceId, summary.id, options?.scope));
    if (!entry) return undefined;
    if (
      entry.version !== reviewVersion(summary) ||
      entry.editToken !== normalizeEditToken(summary.editToken) ||
      entry.file !== file
    ) {
      return undefined;
    }
    return entry.dataUrl;
  }

  needsFetchForSummary(
    deviceId: string,
    summary: Pick<ReviewSummaryRecord, 'id' | 'createdAt' | 'updatedAt' | 'editToken' | 'firstScreenFile'>,
    options?: ReviewThumbnailCacheOptions,
  ): boolean {
    const file = nonEmptyFilename(summary.firstScreenFile);
    if (!file) return false;
    return this.getForSummary(deviceId, summary, options) === undefined;
  }

  syncFromDetail(
    deviceId: string,
    detail: Pick<SavedReviewRecord, 'id' | 'deviceId' | 'createdAt' | 'updatedAt' | 'editToken' | 'context' | 'screens' | 'imagesByFile'>,
    options?: ReviewThumbnailSyncOptions,
  ): boolean {
    if (detail.deviceId !== deviceId) {
      return false;
    }
    const key = this.#key(deviceId, detail.id, options?.scope);
    const detailToken = normalizeEditToken(detail.editToken);
    if (options?.expectedSummary) {
      const expected = options.expectedSummary;
      if (expected.id !== detail.id) return false;
      const expectedToken = normalizeEditToken(expected.editToken);
      if (expectedToken && detailToken !== expectedToken) {
        // The detail is another version than the summary, so what is cached for it is obsolete.
        return this.#entries.delete(key);
      }
      if (!nonEmptyFilename(expected.firstScreenFile)) {
        return this.#entries.delete(key);
      }
    }
    const thumb = reviewThumbnailEntry(detail);
    if (!thumb) {
      return this.#entries.delete(key);
    }
    const version = reviewVersion(detail);
    const prev = this.#entries.get(key);
    if (
      prev &&
      prev.version === version &&
      prev.editToken === detailToken &&
      prev.file === thumb.file &&
      prev.dataUrl === thumb.dataUrl
    ) {
      return false;
    }
    this.#entries.set(key, { version, editToken: detailToken, file: thumb.file, dataUrl: thumb.dataUrl });
    return true;
  }

  reconcileSummaries(
    deviceId: string,
    summaries: readonly Pick<ReviewSummaryRecord, 'id' | 'createdAt' | 'updatedAt' | 'editToken' | 'firstScreenFile'>[],
    options?: ReviewThumbnailCacheOptions,
  ): boolean {
    let changed = false;
    for (const summary of summaries) {
      const key = this.#key(deviceId, summary.id, options?.scope);
      const entry = this.#entries.get(key);
      if (!entry) continue;
      const file = nonEmptyFilename(summary.firstScreenFile);
      if (
        !file ||
        entry.version !== reviewVersion(summary) ||
        entry.editToken !== normalizeEditToken(summary.editToken) ||
        entry.file !== file
      ) {
        this.#entries.delete(key);
        changed = true;
      }
    }
    return changed;
  }

  delete(deviceId: string, reviewId: string, options?: ReviewThumbnailCacheOptions): boolean {
    return this.#entries.delete(this.#key(deviceId, reviewId, options?.scope));
  }

  clear(): void {
    this.#entries.clear();
  }
}

/** Formats a self-contained Markdown prompt for pasting into any AI coding agent. */
export function formatCopyPrompt(options: {
  reviewId?: string | null;
  deviceName: string;
  screenTitle?: string | null;
  prompt?: string | null;
  notes: readonly DraftReviewNote[];
  context?: Partial<ReviewContextOptions>;
}): string {
  const includeElements = options.context?.includeElements ?? DEFAULT_REVIEW_CONTEXT.includeElements;
  const lines: string[] = [];
  const heading = [
    options.reviewId ? `Review ${options.reviewId}` : 'Visual Review',
    options.deviceName,
    options.screenTitle || null,
    `${options.notes.length} ${options.notes.length === 1 ? 'note' : 'notes'}`,
  ]
    .filter(Boolean)
    .join(' · ');
  lines.push(heading);
  if (options.prompt) lines.push(`Context: "${options.prompt}"`);
  lines.push('');
  for (const note of options.notes) {
    const sharedElements = includeElements ? note.elements : [];
    const anchor = sharedElements.length
      ? sharedElements.map((e) => elementChipTitle(e)).join(', ')
      : (() => {
          let b: Rect | null = null;
          for (const shape of note.shapes) {
            b = shapeBounds(shape);
            if (b) break;
          }
          return b
            ? `region (${Math.round(b.x)},${Math.round(b.y)} ${Math.round(b.width)}×${Math.round(b.height)})`
            : 'screen';
        })();
    const linkSuffix = note.linkedNotes.length
      ? ` · linked to ${note.linkedNotes.map(circledNumber).join(', ')}`
      : '';
    lines.push(`${circledNumber(note.number)} ${note.kind}  ${anchor}${linkSuffix}`);
    if (note.text.trim()) {
      lines.push(`   "${note.text.trim()}"`);
    }
  }
  return `${lines.join('\n').trim()}\n`;
}

/**
 * The id of the agent's `request_review` call still waiting on `deviceId`, from the pushed agent
 * activity, or null. The page uses it to learn that an agent is waiting without polling
 * `list_reviews`.
 */
export function runningReviewRequest(state: AgentsState, deviceId: string | null): string | null {
  if (!deviceId) return null;
  const entry = state.entries.find(
    (e) => e.tool === 'request_review' && e.outcome === 'running' && e.deviceId === deviceId && !e.byThisClient,
  );
  return entry?.id ?? null;
}

/**
 * Ids of every agent `request_review` call still waiting on `deviceId`, sorted for stable
 * change detection when one of several requests starts, ends, or is replaced.
 */
export function runningReviewRequestIds(state: AgentsState, deviceId: string | null): string[] {
  if (!deviceId) return [];
  return state.entries
    .filter((e) => e.tool === 'request_review' && e.outcome === 'running' && e.deviceId === deviceId && !e.byThisClient)
    .map((e) => e.id)
    .sort();
}

/**
 * Reconciles an active draft's bound pending request against the device's live pending list.
 * Keeps the draft bound only while the same request id is still pending on the same device
 * (or while a write is in flight); detaches to null if that request ended or was replaced,
 * and never attaches a different request automatically.
 */
export function reconcileDraftPendingRequest(params: {
  draftRequest: PendingReviewRequest | null;
  livePending: readonly PendingReviewRequest[];
  deviceId: string | null;
  submitting?: boolean;
}): PendingReviewRequest | null {
  const { draftRequest, livePending, deviceId, submitting = false } = params;
  if (!draftRequest) return null;
  if (!deviceId || draftRequest.deviceId !== deviceId) return null;
  if (submitting) return draftRequest;
  return livePending.find((pending) => pending.id === draftRequest.id && pending.deviceId === deviceId) ?? null;
}

/** Whether a definite host refusal says the targeted pending review request is already gone. */
export function isMissingPendingRequestError(message?: string | null): boolean {
  return typeof message === 'string' && /no matching pending review request/i.test(message);
}

/** Whether the host says another answer for this pending review request is already in flight. */
export function isBusyPendingRequestError(message?: string | null): boolean {
  return typeof message === 'string' && /already being answered/i.test(message);
}

export type PendingActivityTransition = 'unchanged' | 'fetch' | 'clear';

export interface PendingActivityStep {
  transition: PendingActivityTransition;
  runningIds: string[];
  ambiguous: boolean;
}

/**
 * Classifies a change in pushed `request_review` activity for `deviceId`:
 * - `clear` only when every previously running call is observed with a terminal outcome in the
 *   bounded activity window and no older unbacked pending request is known (no extra fetch).
 * - `fetch` when new requests appear or a running call disappeared ambiguously (e.g. evicted by
 *   newer calls) or an older unbacked pending request may still be waiting on the host.
 */
export function evaluatePendingActivityTransition(params: {
  state: AgentsState;
  deviceId: string | null;
  prevRunningIds: readonly string[];
  prevAmbiguous: boolean;
  knownPendingCount: number;
}): PendingActivityStep {
  const { state, deviceId, prevRunningIds, prevAmbiguous, knownPendingCount } = params;
  if (!deviceId) {
    return {
      transition: prevRunningIds.length > 0 ? 'clear' : 'unchanged',
      runningIds: [],
      ambiguous: false,
    };
  }
  const runningIds = runningReviewRequestIds(state, deviceId);
  const unchanged = runningIds.length === prevRunningIds.length
    && runningIds.every((id, index) => id === prevRunningIds[index]);
  if (unchanged) {
    return {
      transition: 'unchanged',
      runningIds,
      ambiguous: prevAmbiguous || knownPendingCount > runningIds.length,
    };
  }
  const runningSet = new Set(runningIds);
  const dropped = prevRunningIds.filter((id) => !runningSet.has(id));
  const evicted = dropped.some((id) => !state.entries.some(
    (entry) => entry.id === id
      && entry.tool === 'request_review'
      && entry.deviceId === deviceId
      && !entry.byThisClient
      && entry.outcome !== 'running',
  ));
  const unbackedBefore = prevAmbiguous || knownPendingCount > prevRunningIds.length;
  const nextAmbiguous = unbackedBefore || evicted;
  if (runningIds.length === 0) {
    return nextAmbiguous
      ? { transition: 'fetch', runningIds: [], ambiguous: true }
      : { transition: 'clear', runningIds: [], ambiguous: false };
  }
  return { transition: 'fetch', runningIds, ambiguous: nextAmbiguous };
}

export interface PendingReadToken {
  readonly owner: string;
  readonly epoch: number;
  readonly seq: number;
}

export interface PendingApplyResult {
  applied: boolean;
  list: PendingReviewRequest[];
}

/**
 * Shared ordering across ReviewTab refreshes (`limit: 20`), activity-driven reads (`limit: 1`),
 * definite completion clears, and local answers within one review owner scope.
 */
export class PendingReviewCoordinator {
  #owner: string | null = null;
  #epoch = 0;
  #seq = 0;
  #list: PendingReviewRequest[] = [];
  #ambiguous = false;

  get owner(): string | null { return this.#owner; }
  get list(): PendingReviewRequest[] { return this.#list; }
  get ambiguous(): boolean { return this.#ambiguous; }

  setAmbiguous(value: boolean): void {
    this.#ambiguous = value;
  }

  syncOwner(owner: string | null): boolean {
    if (owner === this.#owner) return false;
    this.#owner = owner;
    this.#epoch += 1;
    this.#seq = 0;
    this.#list = [];
    this.#ambiguous = false;
    return true;
  }

  reset(owner: string | null = this.#owner): void {
    this.#owner = owner;
    this.#epoch += 1;
    this.#seq = 0;
    this.#list = [];
    this.#ambiguous = false;
  }

  beginRead(owner: string | null): PendingReadToken | null {
    this.syncOwner(owner);
    if (!owner) return null;
    this.#seq += 1;
    return { owner, epoch: this.#epoch, seq: this.#seq };
  }

  commitRead(
    token: PendingReadToken | null,
    deviceId: string | null,
    pending: readonly PendingReviewRequest[],
  ): PendingApplyResult {
    if (
      !token || !deviceId ||
      token.owner !== this.#owner ||
      token.epoch !== this.#epoch ||
      token.seq !== this.#seq
    ) {
      return { applied: false, list: this.#list };
    }
    const filtered = pending.filter((item) => item.deviceId === deviceId);
    this.#list = filtered;
    if (filtered.length === 0) this.#ambiguous = false;
    return { applied: true, list: filtered };
  }

  clearDefinite(owner: string | null): PendingApplyResult {
    this.syncOwner(owner);
    if (!owner) return { applied: false, list: this.#list };
    this.#seq += 1;
    this.#list = [];
    this.#ambiguous = false;
    return { applied: true, list: [] };
  }

  removeLocal(owner: string | null, requestId: string): PendingApplyResult {
    this.syncOwner(owner);
    if (!owner) return { applied: false, list: this.#list };
    this.#seq += 1;
    this.#list = this.#list.filter((item) => item.id !== requestId);
    return { applied: true, list: this.#list };
  }
}

export function endedPendingRequestMessage(hasDraftNotes: boolean): string {
  return hasDraftNotes
    ? 'That review request has ended. Your notes are kept here; click Save to save them as a standalone review.'
    : 'That review request has ended.';
}

export interface ReviewSubmitPlan {
  isUpdate: boolean;
  outcome: 'submitted' | 'approved' | 'declined';
  request: PendingReviewRequest | null;
  requestId: string | null;
  prompt: string | null;
}

/**
 * Resolves what a review submission will target — a saved-review edit, a bound pending request,
 * or a standalone review — and returns null if the action is not allowed in the current state.
 * When `overrideRequestId` is supplied, a string requires that exact pending request id (refusing
 * stale or replaced ids) and `null` requires no bound request (allowing explicit standalone saves
 * while still refusing `approved`/`declined` without a live request).
 */
export function resolveReviewSubmitPlan(params: {
  deviceId: string | null;
  reviewActive: boolean;
  editingReviewId: string | null;
  draftRequest: PendingReviewRequest | null;
  pendingRequest: PendingReviewRequest | null;
  livePending?: readonly PendingReviewRequest[];
  noteCount: number;
  overrideOutcome?: 'submitted' | 'approved' | 'declined';
  overrideRequestId?: string | null;
}): ReviewSubmitPlan | null {
  const {
    deviceId,
    reviewActive,
    editingReviewId,
    draftRequest,
    pendingRequest,
    livePending,
    noteCount,
    overrideOutcome,
    overrideRequestId,
  } = params;
  if (!deviceId) return null;
  const isUpdate = Boolean(editingReviewId);
  const effectiveDraftRequest = livePending
    ? reconcileDraftPendingRequest({ draftRequest, livePending, deviceId })
    : draftRequest;
  const request = isUpdate ? null : (reviewActive ? effectiveDraftRequest : pendingRequest);
  if (request && request.deviceId !== deviceId) return null;
  if (overrideRequestId !== undefined && overrideRequestId !== (request?.id ?? null)) return null;
  const outcome = overrideOutcome ?? 'submitted';
  if (outcome !== 'submitted' && (isUpdate || !request)) return null;
  if (outcome === 'submitted' && (!reviewActive || noteCount === 0)) return null;
  return {
    isUpdate,
    outcome,
    request,
    requestId: isUpdate ? null : (request?.id ?? null),
    prompt: isUpdate ? null : (request?.message ?? null),
  };
}
