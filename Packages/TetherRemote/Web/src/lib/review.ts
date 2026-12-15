// Pure visual-review state, element snapping, prompt formatting, and `save_review` / `list_reviews`
// / `get_review` protocol helpers for the paired browser page. Tested under Node without a browser.

import type { Point, Rect, RemoteResult, Size } from '../types.ts';
import { replyText } from './tools.ts';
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
  client?: string | null;
  message: string;
  createdAt: string;
}

export interface ReviewSummaryRecord {
  id: string;
  createdAt: string;
  updatedAt?: string;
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

/** Builds arguments for the remote `save_review` host tool (new review or in-place update). */
export function buildSaveReviewArgs(options: {
  reviewId?: string | null;
  requestId?: string | null;
  outcome?: 'submitted' | 'approved' | 'declined';
  prompt?: string | null;
  title?: string | null;
  notes: readonly DraftReviewNote[];
  context?: ReviewContextOptions;
}): Record<string, unknown> {
  const context = options.context ?? DEFAULT_REVIEW_CONTEXT;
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
  if (options.reviewId) args.review_id = options.reviewId;
  if (options.requestId) args.request_id = options.requestId;
  if (options.prompt) args.prompt = options.prompt;
  if (options.title) args.title = options.title;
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

export function buildDeleteReviewArgs(reviewId: string): Record<string, unknown> {
  return { review_id: reviewId, remove: true };
}

export function buildNoteStatusArgs(
  reviewId: string,
  note: number,
  status: 'open' | 'accepted',
  comment?: string,
): Record<string, unknown> {
  const note_status: Record<string, unknown> = { note, status };
  const trimmed = comment?.trim();
  if (trimmed) note_status.comment = trimmed;
  return { review_id: reviewId, format: 'json', note_status };
}

/** Parses `list_reviews({ format: 'json' })`. */
export function parseReviewList(reply: RemoteResult): ReviewListResult {
  const text = replyText(reply, 'reviews');
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { reviews: [], pending: [] };
  }
  if (!parsed || typeof parsed !== 'object') return { reviews: [], pending: [] };
  const obj = parsed as Record<string, unknown>;
  const reviews = Array.isArray(obj.reviews) ? (obj.reviews as ReviewSummaryRecord[]) : [];
  const pending = Array.isArray(obj.pending) ? (obj.pending as PendingReviewRequest[]) : [];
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
  if (typeof obj.id !== 'string') return null;
  const rawRecord = obj as unknown as SavedReviewRecord & { inlineImages?: string[] };

  const screens = Array.isArray(rawRecord.screens)
    ? rawRecord.screens.map((s) => ({
        ...s,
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
      const filename = names[i]
        ?? (i === 0 && screens?.[0] ? (screens[0].markedImageFile ?? screens[0].imageFile) : `image-${i}.png`);
      imagesByFile[filename] = bytesToDataUrl(img.data, img.mimeType || 'image/png');
    }
  }

  return {
    ...rawRecord,
    screens,
    notes,
    imagesByFile: Object.keys(imagesByFile).length > 0 ? imagesByFile : undefined,
  };
}

/** Formats a self-contained Markdown prompt for pasting into any AI coding agent. */
export function formatCopyPrompt(options: {
  reviewId?: string | null;
  deviceName: string;
  screenTitle?: string | null;
  prompt?: string | null;
  notes: readonly DraftReviewNote[];
}): string {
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
    const anchor = note.elements.length
      ? note.elements.map((e) => elementChipTitle(e)).join(', ')
      : (() => {
          const b = note.shapes[0] ? shapeBounds(note.shapes[0]) : null;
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
