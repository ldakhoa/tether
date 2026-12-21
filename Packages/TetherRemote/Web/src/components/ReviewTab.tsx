// Inspector Review tab for Tether's paired browser UI: 1:1 parity with Mac ReviewViews —
// Active draft/edit mode with zero-jitter note rows + context toggles, and Saved Reviews
// Master → Detail with screen thumbnails, Copy Prompt, Edit in-place, Delete, and Accept/Reopen.

import {
  ArrowRight,
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  Image as ImageIcon,
  Pencil,
  PencilLine,
  RefreshCw,
  Sparkle,
  Trash2,
} from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import {
  DEFAULT_REVIEW_COLOR,
  NOTE_KIND_LABEL,
  buildDeleteReviewArgs,
  buildNoteStatusArgs,
  elementChipTitle,
  elementKey,
  formatCopyPrompt,
  formatRelativeReviewTime,
  parseReviewDetail,
  parseReviewList,
  reviewSummaryTitle,
  savedNoteToDraft,
} from '../lib/review.ts';
import type {
  DraftReviewNote,
  PendingReviewRequest,
  ReviewContextOptions,
  ReviewNoteKind,
  ReviewNoteStatus,
  ReviewSummaryRecord,
  SavedReviewNote,
  SavedReviewRecord,
} from '../lib/review.ts';
import { errorMessage } from '../types.ts';
import type { CallTool, Device } from '../types.ts';
import { MacSwitch } from '../ui/MacSwitch.tsx';

interface ReviewTabProps {
  device: Device;
  callTool: CallTool;
  active: boolean;
  isReviewing: boolean;
  editingReviewId: string | null;
  notes: readonly DraftReviewNote[];
  selectedNoteId: string | null;
  context: ReviewContextOptions;
  pendingRequest: PendingReviewRequest | null;
  submitting: boolean;
  submitError: string | null;
  onStartReview: (request?: PendingReviewRequest | null) => void;
  onEditSavedReview: (reviewId: string, initialNoteNumber?: number) => Promise<void>;
  onCancelReview: () => void;
  onSelectNote: (id: string, openEditor?: boolean) => void;
  onDeleteNote: (id: string) => void;
  onContextChange: (next: ReviewContextOptions) => void;
  onSubmit: () => Promise<SavedReviewRecord | null>;
  onApprove: (requestId?: string | null) => Promise<void>;
  onCopyText: (text: string) => Promise<void>;
  onPendingUpdated: (pending: PendingReviewRequest | null) => void;
}

const KIND_STYLE: Record<ReviewNoteKind, string> = {
  bug: 'bg-red-500/15 text-red-400',
  change: 'bg-amber-500/15 text-amber-400',
  question: 'bg-purple-500/15 text-purple-400',
};

const STATUS_STYLE: Record<ReviewNoteStatus, { label: string; cls: string }> = {
  open: { label: 'Open', cls: 'bg-hover text-secondary' },
  resolved: { label: 'To check', cls: 'bg-cyan-500/15 text-cyan-400' },
  accepted: { label: 'Accepted', cls: 'bg-emerald-500/15 text-emerald-400' },
  needsUser: { label: 'Needs you', cls: 'bg-amber-500/15 text-amber-400' },
};

/** Cached screen-1 marked thumbnails keyed by `${deviceId}|${reviewId}|${updatedAt}`. */
const thumbnailCache = new Map<string, string>();

export function ReviewTab({
  device,
  callTool,
  active,
  isReviewing,
  editingReviewId,
  notes,
  selectedNoteId,
  context,
  pendingRequest,
  submitting,
  submitError,
  onStartReview,
  onEditSavedReview,
  onCancelReview,
  onSelectNote,
  onDeleteNote,
  onContextChange,
  onSubmit,
  onApprove,
  onCopyText,
  onPendingUpdated,
}: ReviewTabProps) {
  const [summaries, setSummaries] = useState<ReviewSummaryRecord[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<SavedReviewRecord | null>(null);
  const [filter, setFilter] = useState<'all' | 'open'>('all');
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [thumbVersion, setThumbVersion] = useState(0);

  const flashCopied = useCallback((key: string) => {
    setCopiedKey(key);
    setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1600);
  }, []);

  const fetchDetail = useCallback(async (id: string): Promise<SavedReviewRecord | null> => {
    const detailReply = await callTool('get_review', { id, include_images: true, format: 'json' });
    const parsed = parseReviewDetail(detailReply);
    if (parsed?.imagesByFile) {
      const firstFile = parsed.screens?.[0]?.markedImageFile ?? parsed.screens?.[0]?.imageFile;
      const thumb = (firstFile && parsed.imagesByFile[firstFile]) || Object.values(parsed.imagesByFile)[0];
      if (thumb) {
        const cacheKey = `${device.id}|${parsed.id}|${parsed.updatedAt ?? parsed.createdAt}`;
        thumbnailCache.set(cacheKey, thumb);
        setThumbVersion((v) => v + 1);
      }
    }
    return parsed;
  }, [callTool, device.id]);

  const loadList = useCallback(async (openReviewId?: string | null) => {
    setLoading(true);
    setLoadError(null);
    try {
      const reply = await callTool('list_reviews', { format: 'json', limit: 20 });
      const parsed = parseReviewList(reply);
      setSummaries(parsed.reviews);
      onPendingUpdated(parsed.pending[0] ?? null);
      const targetId = openReviewId !== undefined ? openReviewId : selectedId;
      if (targetId && parsed.reviews.some((r) => r.id === targetId)) {
        setSelectedId(targetId);
        setDetail(await fetchDetail(targetId));
      } else if (targetId) {
        setSelectedId(null);
        setDetail(null);
      }
    } catch (error) {
      setLoadError(errorMessage(error));
    } finally {
      setLoading(false);
    }
  }, [callTool, fetchDetail, onPendingUpdated, selectedId]);

  useEffect(() => {
    setSelectedId(null);
    setDetail(null);
  }, [device.id]);

  useEffect(() => {
    if (active) void loadList();
  }, [active, device.id, isReviewing]);

  // Lazily fetch screen-1 marked thumbnails for visible summary cards (cached per updatedAt).
  useEffect(() => {
    if (!active || isReviewing || detail || summaries.length === 0) return;
    let cancelled = false;
    const missing = summaries.filter((item) => {
      if (!item.firstScreenFile && item.screenCount === 0) return false;
      const cacheKey = `${device.id}|${item.id}|${item.updatedAt ?? item.createdAt}`;
      return !thumbnailCache.has(cacheKey);
    });
    if (missing.length === 0) return;

    void (async () => {
      for (const item of missing.slice(0, 8)) {
        if (cancelled) return;
        const cacheKey = `${device.id}|${item.id}|${item.updatedAt ?? item.createdAt}`;
        try {
          const rep = await callTool('get_review', {
            id: item.id,
            include_images: true,
            screens_only: true,
            format: 'json',
          });
          const rec = parseReviewDetail(rep);
          if (!cancelled && rec?.imagesByFile) {
            const firstFile = rec.screens?.[0]?.markedImageFile ?? rec.screens?.[0]?.imageFile;
            const thumb = (firstFile && rec.imagesByFile[firstFile]) || Object.values(rec.imagesByFile)[0];
            if (thumb) {
              thumbnailCache.set(cacheKey, thumb);
              setThumbVersion((v) => v + 1);
            }
          }
        } catch {
          // Best-effort thumbnail preview.
        }
      }
    })();

    return () => { cancelled = true; };
  }, [active, isReviewing, detail, summaries, device.id, callTool]);

  async function selectSummary(id: string) {
    setSelectedId(id);
    setLoadError(null);
    try {
      setDetail(await fetchDetail(id));
    } catch (error) {
      setLoadError(errorMessage(error));
    }
  }

  function clearSelection() {
    setSelectedId(null);
    setDetail(null);
  }

  async function handleCopyDraft() {
    const text = formatCopyPrompt({
      deviceName: device.name,
      prompt: pendingRequest?.message,
      notes,
    });
    await onCopyText(text);
    flashCopied('draft');
  }

  async function handleCopySaved(review: SavedReviewRecord) {
    const asDrafts = review.notes.map((n) => savedNoteToDraft(n, review.id));
    const text = formatCopyPrompt({
      reviewId: review.id,
      deviceName: review.deviceName,
      screenTitle: review.screens?.[0]?.title ?? null,
      prompt: review.prompt,
      notes: asDrafts,
    });
    await onCopyText(text);
    flashCopied(review.id);
  }

  async function handleCopyById(reviewId: string) {
    try {
      const rep = await callTool('get_review', { id: reviewId, include_images: false, format: 'json' });
      const rec = parseReviewDetail(rep);
      if (rec) await handleCopySaved(rec);
    } catch (error) {
      setLoadError(errorMessage(error));
    }
  }

  async function handleDeleteReview(reviewId: string) {
    try {
      await callTool('save_review', buildDeleteReviewArgs(reviewId));
      if (selectedId === reviewId) {
        setSelectedId(null);
        setDetail(null);
      }
      await loadList(selectedId === reviewId ? null : undefined);
    } catch (error) {
      setLoadError(errorMessage(error));
    }
  }

  async function handleNoteStatus(
    reviewId: string,
    noteNumber: number,
    status: 'open' | 'accepted',
    comment?: string,
  ) {
    try {
      const rep = await callTool('save_review', buildNoteStatusArgs(reviewId, noteNumber, status, comment));
      const updated = parseReviewDetail(rep);
      if (updated) {
        setDetail((prev) => ({
          ...updated,
          imagesByFile: prev?.imagesByFile,
        }));
      }
      await loadList(reviewId);
    } catch (error) {
      setLoadError(errorMessage(error));
    }
  }

  // MARK: Active Review / Edit Mode (matches Mac ActiveReviewInspector)

  if (isReviewing) {
    return (
      <div className="flex flex-1 flex-col min-h-0">
        <div className="flex items-baseline justify-between py-2">
          <h3 className="text-[13px] font-semibold text-primary">
            {editingReviewId ? `Edit ${editingReviewId}` : 'Review'}
          </h3>
          <span className="text-[11px] text-secondary">
            {notes.length} {notes.length === 1 ? 'note' : 'notes'} · 1 screen
          </span>
        </div>

        <div className="flex-1 min-h-0 overflow-y-auto space-y-1.5 pb-2">
          {notes.length === 0 ? (
            <div className="py-10 px-3 text-center text-[12px] text-secondary">
              Click an element or drag on the frozen screen to add a note.
            </div>
          ) : (
            notes.map((note) => {
              const isSelected = selectedNoteId === note.id;
              return (
                <div key={note.id} className="group relative">
                  <button
                    type="button"
                    onClick={() => onSelectNote(note.id)}
                    className={`w-full text-left px-2.5 py-2 rounded-[11px] transition-colors ${
                      isSelected
                        ? 'bg-accent/18 ring-1 ring-accent/65'
                        : 'bg-hover hover:bg-pressed'
                    }`}
                  >
                    <div className="flex items-start gap-2">
                      <span
                        className="grid place-items-center w-[17px] h-[17px] rounded-full text-[10px] font-bold text-white flex-none mt-0.5"
                        style={{ backgroundColor: note.shapes[0]?.color ?? DEFAULT_REVIEW_COLOR }}
                      >
                        {note.number}
                      </span>
                      <div className="flex-1 min-w-0 space-y-1">
                        <div className="flex items-center gap-1.5 h-[20px] pr-11">
                          <span className={`px-1.5 py-0.5 rounded text-[9.5px] font-semibold ${KIND_STYLE[note.kind]}`}>
                            {NOTE_KIND_LABEL[note.kind]}
                          </span>
                          {note.shapes.length > 1 && (
                            <span className="text-[10px] text-secondary">{note.shapes.length} regions</span>
                          )}
                          {note.shapes.length === 1 && note.shapes[0]?.kind === 'text' && (
                            <span className="text-[10px] text-secondary">Text</span>
                          )}
                        </div>
                        <div className={`text-[12px] leading-snug break-words ${note.text ? 'text-primary' : 'text-secondary'}`}>
                          {note.text || 'Click again or press ⏎ to add note…'}
                        </div>
                        {note.elements.length > 0 && (
                          <div className="flex flex-wrap gap-1 pt-0.5">
                            {note.elements.map((el, idx) => (
                              <span
                                key={elementKey(el, idx)}
                                className="px-1.5 py-0.5 rounded bg-pressed font-mono text-[9.5px] text-primary/90 truncate max-w-full"
                              >
                                {elementChipTitle(el)}
                              </span>
                            ))}
                          </div>
                        )}
                      </div>
                    </div>
                  </button>
                  <div
                    className={`absolute top-2 right-2 flex items-center gap-0.5 transition-opacity ${
                      isSelected
                        ? 'opacity-100 pointer-events-auto'
                        : 'opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto'
                    }`}
                  >
                    <button
                      type="button"
                      title="Edit Note (⏎)"
                      className="grid place-items-center w-5 h-5 rounded text-secondary hover:text-primary"
                      onClick={(e) => {
                        e.stopPropagation();
                        onSelectNote(note.id, true);
                      }}
                    >
                      <Pencil className="w-3 h-3" />
                    </button>
                    <button
                      type="button"
                      title="Delete Note (⌫)"
                      className="grid place-items-center w-5 h-5 rounded text-secondary hover:text-error"
                      onClick={(e) => {
                        e.stopPropagation();
                        onDeleteNote(note.id);
                      }}
                    >
                      <Trash2 className="w-3 h-3" />
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>

        <div className="max-h-[70%] overflow-y-auto pt-2 pb-2.5 border-t border-separator space-y-2">
          {selectedNoteId && (
            <div className="text-[10.5px] text-secondary">⌫ Delete · ⏎ Edit · V/R/A/D/T Tools</div>
          )}
          <fieldset className="min-w-0">
            <legend className="mb-1.5 text-[11px] font-medium text-secondary">Send with each note</legend>
            <div className="divide-y divide-separator rounded-xl border border-card-border bg-card px-2.5">
              {([
                ['includeScreenshot', 'Screenshot'],
                ['includeCrops', 'Crops'],
                ['includeElements', 'Elements'],
                ['includeNetwork', 'Network 10 s'],
                ['includeLogs', 'Logs'],
              ] as const).map(([key, label]) => (
                <label key={key} className="flex min-h-7 items-center justify-between gap-2 text-[12px] text-primary has-disabled:text-secondary">
                  {label}
                  <MacSwitch
                    ariaLabel={label}
                    disabled={submitting}
                    checked={context[key]}
                    onCheckedChange={next => onContextChange({ ...context, [key]: next })}
                  />
                </label>
              ))}
            </div>
          </fieldset>

          {submitError && <div className="text-[11px] text-error">{submitError}</div>}

          {editingReviewId ? (
            <div className="flex items-center gap-2 pt-1">
              <button
                type="button"
                className="push-button text-[11px] px-2.5 py-1"
                disabled={submitting}
                onClick={onCancelReview}
              >
                Cancel
              </button>
              <div className="flex-1" />
              <button
                type="button"
                className="push-button primary text-[11px] px-2.5 py-1"
                disabled={notes.length === 0 || submitting}
                onClick={async () => {
                  const saved = await onSubmit();
                  if (saved) void loadList(saved.id);
                }}
              >
                {submitting ? 'Saving…' : 'Save Changes'}
              </button>
            </div>
          ) : (
            <div className="flex items-center gap-2 pt-1">
              <button
                type="button"
                className="push-button text-[11px] px-2.5 py-1 inline-flex items-center gap-1"
                disabled={notes.length === 0 || submitting}
                onClick={() => void handleCopyDraft()}
              >
                {copiedKey === 'draft' ? <Check className="w-3 h-3 text-emerald-400" /> : <Copy className="w-3 h-3" />}
                {copiedKey === 'draft' ? 'Copied' : 'Copy Prompt'}
              </button>
              <div className="flex-1" />
              {!pendingRequest && (
                <button
                  type="button"
                  className="push-button primary text-[11px] px-2.5 py-1"
                  disabled={notes.length === 0 || submitting}
                  onClick={async () => {
                    const saved = await onSubmit();
                    if (saved) void loadList(saved.id);
                  }}
                >
                  {notes.length <= 1 ? 'Save Note' : `Save ${notes.length} Notes`}
                </button>
              )}
            </div>
          )}
        </div>
      </div>
    );
  }

  // MARK: Saved Review Detail View (matches Mac SavedReviewDetailView 1:1)

  if (detail) {
    const timestamp = formatRelativeReviewTime(detail.updatedAt || detail.createdAt);
    const addressed = detail.notes.filter((n) => n.status === 'resolved' || n.status === 'accepted').length;
    const statusLine = detail.notes.length === 0 && detail.outcome === 'approved'
      ? 'Approved'
      : `${addressed}/${detail.notes.length} addressed`;
    const screens = detail.screens ?? [];
    const firstScreen = screens[0];
    const firstImg = firstScreen
      ? (detail.imagesByFile?.[firstScreen.markedImageFile ?? firstScreen.imageFile]
        ?? detail.imagesByFile?.[firstScreen.imageFile]
        ?? (detail.imagesByFile ? Object.values(detail.imagesByFile)[0] : undefined))
      : undefined;
    const isCopied = copiedKey === detail.id;

    return (
      <div className="flex flex-1 flex-col min-h-0">
        {/* Top bar: < Reviews on left; Edit and separated Delete on right (exact match with Mac) */}
        <div className="flex items-center justify-between py-2 gap-2 border-b border-separator mb-2.5">
          <button
            type="button"
            className="inline-flex items-center gap-1 text-[12px] font-medium text-secondary hover:text-primary"
            onClick={clearSelection}
          >
            <ChevronLeft className="w-3.5 h-3.5" />
            Reviews
          </button>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              className="push-button small inline-flex items-center gap-1"
              title="Reopen this review on the mirror to edit annotations"
              onClick={() => void onEditSavedReview(detail.id)}
            >
              <Pencil className="w-3 h-3" />
              Edit
            </button>
            <button
              type="button"
              title="Delete Review"
              aria-label="Delete Review"
              className="grid place-items-center w-6 h-6 rounded-md text-secondary hover:text-error hover:bg-hover transition-colors"
              onClick={() => void handleDeleteReview(detail.id)}
            >
              <Trash2 className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        {loadError && <div className="text-[11px] text-error mb-2">{loadError}</div>}

        <div className="flex-1 min-h-0 overflow-y-auto space-y-2 pb-3">
          {/* Summary card with clickable screen preview + unmistakable Copy Prompt button */}
          <div className="mac-card p-2.5">
            {screens.length <= 1 ? (
              <div className="flex items-start gap-2.5">
                {firstImg && (
                  <button
                    type="button"
                    title="Click to edit annotations on Screen 1"
                    onClick={() => void onEditSavedReview(detail.id)}
                    className="group relative w-[52px] h-[92px] rounded-[7px] overflow-hidden border border-separator hover:border-accent flex-none bg-hover cursor-pointer"
                  >
                    <img src={firstImg} alt="Screen 1" className="w-full h-full object-cover" />
                    <span className="absolute inset-0 bg-black/45 opacity-0 group-hover:opacity-100 transition-opacity flex items-center justify-center gap-1 text-[9.5px] font-semibold text-white">
                      <Pencil className="w-2.5 h-2.5" />
                      Edit
                    </span>
                  </button>
                )}
                <div className="flex-1 min-w-0 flex flex-col justify-between min-h-[92px] gap-1">
                  <div className="space-y-0.5">
                    <div className="flex items-baseline gap-1.5">
                      <span className="text-[12.5px] font-semibold text-primary">Review {detail.id}</span>
                      {timestamp && <span className="text-[10.5px] text-secondary">· {timestamp}</span>}
                    </div>
                    <div className="text-[11px] text-secondary">{statusLine}</div>
                    {detail.prompt && (
                      <div className="text-[11px] text-secondary line-clamp-2 pt-0.5">“{detail.prompt}”</div>
                    )}
                  </div>
                  <div className="pt-1">
                    <button
                      type="button"
                      className="push-button small inline-flex items-center gap-1.5"
                      title="Copy review as Markdown prompt for Claude Code, T3, or Cursor"
                      onClick={() => void handleCopySaved(detail)}
                    >
                      {isCopied ? <Check className="w-3 h-3 text-emerald-400" /> : <Copy className="w-3 h-3" />}
                      <span className={isCopied ? 'text-emerald-400' : undefined}>
                        {isCopied ? 'Copied' : 'Copy Prompt'}
                      </span>
                    </button>
                  </div>
                </div>
              </div>
            ) : (
              <div className="space-y-2">
                <div className="flex items-baseline justify-between gap-2">
                  <div className="flex items-baseline gap-1.5">
                    <span className="text-[12.5px] font-semibold text-primary">Review {detail.id}</span>
                    {timestamp && <span className="text-[10.5px] text-secondary">{timestamp}</span>}
                  </div>
                  <span className="text-[11px] text-secondary">{statusLine}</span>
                </div>
                {detail.prompt && <div className="text-[11px] text-secondary">“{detail.prompt}”</div>}
                <div className="flex gap-2 overflow-x-auto pb-0.5">
                  {screens.map((screen) => {
                    const imgUrl = detail.imagesByFile?.[screen.markedImageFile ?? screen.imageFile]
                      ?? detail.imagesByFile?.[screen.imageFile];
                    const count = detail.notes.filter((n) => n.screenIndex === screen.index).length;
                    return (
                      <button
                        key={screen.index}
                        type="button"
                        onClick={() => void onEditSavedReview(detail.id)}
                        className="group flex flex-col items-center gap-1 flex-none cursor-pointer"
                      >
                        <div className="relative w-[52px] h-[92px] rounded-[7px] overflow-hidden border border-separator group-hover:border-accent bg-hover">
                          {imgUrl ? (
                            <img src={imgUrl} alt={`Screen ${screen.index}`} className="w-full h-full object-cover" />
                          ) : (
                            <div className="w-full h-full grid place-items-center text-secondary">
                              <ImageIcon className="w-4 h-4" />
                            </div>
                          )}
                          <span className="absolute inset-0 bg-black/45 opacity-0 group-hover:opacity-100 transition-opacity flex items-center justify-center gap-1 text-[9.5px] font-semibold text-white">
                            <Pencil className="w-2.5 h-2.5" />
                            Edit
                          </span>
                        </div>
                        <span className="text-[9.5px] text-secondary">
                          Screen {screen.index}{count > 0 ? ` · ${count}` : ''}
                        </span>
                      </button>
                    );
                  })}
                </div>
                <button
                  type="button"
                  className="push-button small inline-flex items-center gap-1.5"
                  onClick={() => void handleCopySaved(detail)}
                >
                  {isCopied ? <Check className="w-3 h-3 text-emerald-400" /> : <Copy className="w-3 h-3" />}
                  <span className={isCopied ? 'text-emerald-400' : undefined}>
                    {isCopied ? 'Copied' : 'Copy Prompt'}
                  </span>
                </button>
              </div>
            )}
          </div>

          {detail.notes.length === 0 ? (
            <div className="mac-card p-3 text-[11.5px] text-secondary">
              {detail.outcome === 'approved' ? 'Approved with no notes.' : 'No notes recorded.'}
            </div>
          ) : (
            detail.notes.map((note) => (
              <SavedNoteRow
                key={note.number}
                review={detail}
                note={note}
                onEdit={() => void onEditSavedReview(detail.id, note.number)}
                onAccept={() => void handleNoteStatus(detail.id, note.number, 'accepted')}
                onReopen={(comment) => void handleNoteStatus(detail.id, note.number, 'open', comment)}
              />
            ))
          )}
        </div>
      </div>
    );
  }

  // MARK: Saved Reviews Master List (matches Mac SavedReviewsListView 1:1)

  const visibleSummaries = filter === 'open' ? summaries.filter((s) => s.openNotes > 0) : summaries;
  void thumbVersion;

  return (
    <div className="flex flex-1 flex-col min-h-0">
      <div className="flex items-center justify-between py-2 gap-2">
        <div className="flex items-center gap-1.5">
          <h3 className="text-[13px] font-semibold text-primary">Reviews</h3>
          {summaries.length > 0 && (
            <span className="px-1.5 py-0.5 rounded-full bg-hover text-[10px] font-semibold text-secondary tabular-nums leading-none">
              {summaries.length}
            </span>
          )}
        </div>
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            title="Refresh Reviews"
            className="grid place-items-center w-6 h-6 rounded-full text-secondary hover:text-primary hover:bg-hover"
            disabled={loading}
            onClick={() => void loadList()}
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
          </button>
          <button
            type="button"
            className="push-button primary text-[11px] px-2.5 py-1 inline-flex items-center gap-1"
            onClick={() => onStartReview(pendingRequest)}
          >
            <PencilLine className="w-3 h-3" />
            New
          </button>
        </div>
      </div>

      {summaries.length > 1 && (
        <div className="grid grid-cols-2 gap-1 p-0.5 mb-2 rounded-lg bg-hover text-[11px]">
          {(['all', 'open'] as const).map((mode) => (
            <button
              key={mode}
              type="button"
              className={`py-1 rounded-md font-medium transition-colors ${
                filter === mode ? 'bg-card text-primary shadow-xs' : 'text-secondary hover:text-primary'
              }`}
              onClick={() => setFilter(mode)}
            >
              {mode === 'all' ? 'All' : 'Open'}
            </button>
          ))}
        </div>
      )}

      {pendingRequest && (
        <div className="mb-2 p-2.5 rounded-xl border border-accent/40 bg-accent/10 space-y-1.5">
          <div className="flex items-center gap-1.5 text-[11.5px] font-semibold text-primary">
            <Sparkle className="w-3.5 h-3.5 text-pink-400" />
            {pendingRequest.client || 'Agent'} is waiting for review
          </div>
          <div className="text-[11px] text-secondary">“{pendingRequest.message}”</div>
          <div className="flex items-center gap-1.5 pt-0.5">
            <button
              type="button"
              className="push-button primary text-[11px] px-2 py-0.5"
              onClick={() => onStartReview(pendingRequest)}
            >
              Annotate
            </button>
            <button
              type="button"
              className="push-button text-[11px] px-2 py-0.5"
              onClick={async () => {
                await onApprove(pendingRequest.id);
                void loadList();
              }}
            >
              Approve
            </button>
          </div>
        </div>
      )}

      {loadError && <div className="text-[11px] text-error mb-2">{loadError}</div>}

      <div className="flex-1 min-h-0 overflow-y-auto space-y-1.5 pb-3">
        {summaries.length === 0 ? (
          // The waiting banner above already says what to do.
          pendingRequest ? null : <div className="py-10 px-3 text-center text-[12px] text-secondary">
            Click New to freeze the screen and mark changes for your agent, or let an agent call request_review.
          </div>
        ) : visibleSummaries.length === 0 ? (
          <div className="py-10 px-3 text-center text-[12px] text-secondary">
            All notes across your saved reviews are addressed.
          </div>
        ) : (
          visibleSummaries.map((item) => {
            const relTime = formatRelativeReviewTime(item.updatedAt || item.createdAt);
            const cacheKey = `${device.id}|${item.id}|${item.updatedAt ?? item.createdAt}`;
            const thumbUrl = thumbnailCache.get(cacheKey);
            return (
              <div key={item.id} className="group relative">
                <button
                  type="button"
                  onClick={() => void selectSummary(item.id)}
                  className="w-full text-left px-2.5 py-2 rounded-[11px] bg-hover hover:bg-pressed transition-colors flex items-start gap-2.5"
                >
                  <div className="relative flex-none mt-0.5">
                    <div className="w-[34px] h-[60px] rounded-[6px] overflow-hidden border border-separator bg-pressed grid place-items-center">
                      {thumbUrl ? (
                        <img src={thumbUrl} alt="" className="w-full h-full object-cover" />
                      ) : (
                        <ImageIcon className="w-3.5 h-3.5 text-tertiary" />
                      )}
                    </div>
                    {item.screenCount > 1 && (
                      <span className="absolute -right-1 -bottom-1 px-1 py-0.2 rounded-full bg-accent text-white text-[8.5px] font-bold tabular-nums leading-tight">
                        +{item.screenCount - 1}
                      </span>
                    )}
                  </div>

                  <div className="flex-1 min-w-0 space-y-1">
                    <div className="flex items-center gap-1 h-[18px] pr-[60px] text-[10.5px]">
                      <span className="font-mono font-semibold text-accent">{item.id}</span>
                      {relTime && (
                        <>
                          <span className="text-tertiary">·</span>
                          <span className="text-secondary truncate">{relTime}</span>
                        </>
                      )}
                    </div>
                    <div className="text-[12.5px] font-medium text-primary line-clamp-2 leading-snug break-words pr-3">
                      {reviewSummaryTitle(item)}
                    </div>
                    <div className="flex flex-wrap items-center gap-1.5 pr-4">
                      {item.outcome === 'approved' && item.noteCount === 0 ? (
                        <span className="px-1.5 py-0.5 rounded text-[9.5px] font-semibold bg-emerald-500/15 text-emerald-400">
                          Approved
                        </span>
                      ) : item.noteCount === 0 ? (
                        <span className="px-1.5 py-0.5 rounded text-[9.5px] font-semibold bg-pressed text-secondary">
                          No notes
                        </span>
                      ) : (
                        <>
                          {item.openNotes > 0 && (
                            <span className="px-1.5 py-0.5 rounded text-[9.5px] font-semibold bg-amber-500/15 text-amber-400">
                              {item.openNotes} open
                            </span>
                          )}
                          {item.resolvedNotes > 0 && (
                            <span className="px-1.5 py-0.5 rounded text-[9.5px] font-semibold bg-cyan-500/15 text-cyan-400">
                              {item.resolvedNotes} to check
                            </span>
                          )}
                          {item.openNotes === 0 && item.resolvedNotes === 0 && item.acceptedNotes > 0 && (
                            <span className="px-1.5 py-0.5 rounded text-[9.5px] font-semibold bg-emerald-500/15 text-emerald-400">
                              Accepted
                            </span>
                          )}
                          {(item.noteCount !== item.openNotes || item.resolvedNotes > 0 || item.acceptedNotes > 0) && (
                            <span className="text-[10px] text-secondary">{item.noteCount} total</span>
                          )}
                        </>
                      )}
                    </div>
                  </div>
                </button>

                <ChevronRight className="w-3 h-3 text-secondary opacity-45 group-hover:opacity-90 absolute right-2.5 bottom-2.5 pointer-events-none transition-opacity" />

                <div className="absolute top-2 right-2 flex items-center gap-0.5 opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto transition-opacity">
                  <button
                    type="button"
                    title="Edit Annotations"
                    className="grid place-items-center w-5 h-5 rounded text-secondary hover:text-primary"
                    onClick={(e) => {
                      e.stopPropagation();
                      void onEditSavedReview(item.id);
                    }}
                  >
                    <Pencil className="w-3 h-3" />
                  </button>
                  <button
                    type="button"
                    title="Copy Prompt"
                    className="grid place-items-center w-5 h-5 rounded text-secondary hover:text-primary"
                    onClick={(e) => {
                      e.stopPropagation();
                      void handleCopyById(item.id);
                    }}
                  >
                    {copiedKey === item.id ? <Check className="w-3 h-3 text-emerald-400" /> : <Copy className="w-3 h-3" />}
                  </button>
                  <button
                    type="button"
                    title="Delete Review"
                    className="grid place-items-center w-5 h-5 rounded text-secondary hover:text-error"
                    onClick={(e) => {
                      e.stopPropagation();
                      void handleDeleteReview(item.id);
                    }}
                  >
                    <Trash2 className="w-3 h-3" />
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}

function SavedNoteRow({
  review,
  note,
  onEdit,
  onAccept,
  onReopen,
}: {
  review: SavedReviewRecord;
  note: SavedReviewNote;
  onEdit: () => void;
  onAccept: () => void;
  onReopen: (comment: string) => void;
}) {
  const [reopening, setReopening] = useState(false);
  const [reopenComment, setReopenComment] = useState('');
  const statusBadge = STATUS_STYLE[note.status] ?? STATUS_STYLE.open;
  const badgeColor = note.shapes[0]?.color ?? DEFAULT_REVIEW_COLOR;
  const beforeImg = note.cropFile ? review.imagesByFile?.[note.cropFile] : undefined;
  const afterImg = note.resolution?.afterCropFile ? review.imagesByFile?.[note.resolution.afterCropFile] : undefined;

  return (
    <div className="mac-card group relative p-2.5 space-y-1.5">
      <div className="flex items-start gap-2">
        <span
          className="grid place-items-center w-[17px] h-[17px] rounded-full text-white text-[10px] font-bold flex-none mt-0.5"
          style={{ backgroundColor: badgeColor }}
        >
          {note.number}
        </span>
        <div className="flex-1 min-w-0 space-y-1">
          <div className="flex items-center gap-1.5 h-[18px] pr-6">
            <span className={`px-1.5 py-0.5 rounded text-[9.5px] font-semibold ${KIND_STYLE[note.kind]}`}>
              {NOTE_KIND_LABEL[note.kind]}
            </span>
            <span className={`px-1.5 py-0.5 rounded text-[9.5px] font-semibold ${statusBadge.cls}`}>
              {statusBadge.label}
            </span>
          </div>
          {note.text && <div className="text-[12px] text-primary break-words">{note.text}</div>}
          {note.elements.length > 0 && (
            <div className="flex flex-wrap gap-1 pt-0.5">
              {note.elements.map((el, idx) => (
                <span
                  key={elementKey(el, idx)}
                  className="px-1.5 py-0.5 rounded bg-hover font-mono text-[9.5px] text-primary/90 truncate max-w-full"
                >
                  {elementChipTitle(el)}
                </span>
              ))}
            </div>
          )}
        </div>
      </div>

      {note.resolution && (
        <div className="pl-[25px] space-y-1.5">
          <div className="text-[11px] text-secondary break-words">
            {note.resolution.resolvedBy || 'Agent'}: {note.resolution.summary}
          </div>
          {(beforeImg || afterImg) && (
            <div className="flex items-start gap-1.5">
              {beforeImg && (
                <div className="space-y-0.5">
                  <div className="text-[9.5px] text-secondary">Before</div>
                  <img
                    src={beforeImg}
                    alt="Before"
                    className="max-w-[96px] max-h-[68px] rounded-md border border-separator object-contain"
                  />
                </div>
              )}
              {beforeImg && afterImg && (
                <ArrowRight className="w-3 h-3 text-secondary mt-7 flex-none" />
              )}
              {afterImg && (
                <div className="space-y-0.5">
                  <div className="text-[9.5px] text-secondary">After</div>
                  <img
                    src={afterImg}
                    alt="After"
                    className="max-w-[96px] max-h-[68px] rounded-md border border-separator object-contain"
                  />
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {(note.status === 'resolved' || note.status === 'needsUser') && (
        reopening ? (
          <div className="pl-[25px] space-y-1.5 pt-1">
            <input
              type="text"
              value={reopenComment}
              onChange={(e) => setReopenComment(e.target.value)}
              placeholder="What still needs fixing?"
              className="w-full rounded-md border border-separator bg-hover px-2 py-1 text-[11.5px] text-primary outline-none focus:border-accent"
            />
            <div className="flex items-center justify-between">
              <button
                type="button"
                className="push-button small"
                onClick={() => {
                  setReopening(false);
                  setReopenComment('');
                }}
              >
                Cancel
              </button>
              <button
                type="button"
                className="push-button primary small"
                onClick={() => {
                  const text = reopenComment;
                  setReopening(false);
                  setReopenComment('');
                  onReopen(text);
                }}
              >
                Reopen
              </button>
            </div>
          </div>
        ) : (
          <div className="flex items-center justify-end gap-1.5 pt-0.5">
            <button type="button" className="push-button small" onClick={() => setReopening(true)}>
              Reopen…
            </button>
            <button type="button" className="push-button primary small" onClick={onAccept}>
              {note.status === 'needsUser' ? 'I’m Done' : 'Accept'}
            </button>
          </div>
        )
      )}

      <button
        type="button"
        title={`Edit Note #${note.number} on Mirror`}
        className="absolute top-2 right-2 grid place-items-center w-5 h-5 rounded text-secondary hover:text-primary opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto transition-opacity"
        onClick={onEdit}
      >
        <Pencil className="w-3 h-3" />
      </button>
    </div>
  );
}
