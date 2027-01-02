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
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  DEFAULT_REVIEW_COLOR,
  NOTE_KIND_LABEL,
  ReviewThumbnailCache,
  buildDeleteReviewArgs,
  buildNoteStatusArgs,
  elementChipTitle,
  elementKey,
  formatCopyPrompt,
  formatRelativeReviewTime,
  isBusyPendingRequestError,
  isSavedReviewEditCurrent,
  loadReviewDetail,
  loadReviewList,
  mutateSavedReview,
  normalizeDeviceRegistration,
  noteCropImages,
  parseReviewDetail,
  pendingRequesterName,
  loadSavedReviewEdit,
  changedSinceSelectedMessage,
  reviewSummaryTitle,
  savedNoteToDraft,
  screenPreviewImage,
} from '../lib/review.ts';
import type {
  DraftReviewNote,
  PendingReviewRequest,
  PreparedSavedReviewEdit,
  ReviewContextOptions,
  ReviewNoteKind,
  ReviewNoteStatus,
  ReviewSummaryRecord,
  ReviewTabScopeSnapshot,
  SavedReviewNote,
  SavedReviewRecord,
} from '../lib/review.ts';
import { errorMessage } from '../types.ts';
import type { CallTool, Device } from '../types.ts';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { GlassControls } from '../ui/WindowGlass.tsx';
import { DestructiveButton, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacContextMenu, MacMenuItem, MacMenuSeparator } from '../ui/MacMenu.tsx';

export interface ReviewTabProps {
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
  submitUnconfirmed?: boolean;
  onStartReview: (request?: PendingReviewRequest | null) => void;
  onEditSavedReview: (edit: PreparedSavedReviewEdit, deviceId: string, deviceRegistration?: string | null) => void;
  currentDeviceRegistration?: (deviceId: string) => string | null;
  contextLimits?: ReviewContextOptions;
  savedReview: SavedReviewRecord | null;
  onSavedReviewShown: (review: null) => void;
  recoveredText: string | null;
  onDiscardText: () => void;
  onCancelReview: () => void;
  onSelectNote: (id: string, openEditor?: boolean) => void;
  onStartAddRegion: (id: string) => void;
  onDeleteNote: (id: string) => void;
  onContextChange: (next: ReviewContextOptions) => void;
  onSubmit: () => Promise<SavedReviewRecord | null>;
  onApprove: (requestId?: string | null) => Promise<void>;
  onCopyText: (text: string) => Promise<boolean>;
  onPendingUpdated: (pending: readonly PendingReviewRequest[]) => void;
  onBeginPendingRead?: () => (pending: readonly PendingReviewRequest[]) => void;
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

export function DraftNotes({
  notes, selectedNoteId, submitting, onSelectNote, onStartAddRegion, onDeleteNote,
  hint = 'Click an element or drag on the frozen screen to add a note.',
}: Pick<ReviewTabProps, 'notes' | 'selectedNoteId' | 'submitting' | 'onSelectNote' | 'onStartAddRegion' | 'onDeleteNote'>
  & { hint?: string }) {
  return (
    <div className="flex-1 min-h-0 overflow-y-auto space-y-1.5 pb-2">
      {notes.length === 0 ? (
        <div className="py-10 px-3 text-center text-[12px] text-secondary">
          {hint}
        </div>
      ) : (
        notes.map((note) => {
          const isSelected = selectedNoteId === note.id;
          const row = (
            <div className="group relative">
              <button
                type="button"
                disabled={submitting}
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
                className={`absolute top-2 right-2 flex items-center gap-0.5 transition-opacity pointer-coarse:opacity-100 pointer-coarse:pointer-events-auto ${
                  isSelected
                    ? 'opacity-100 pointer-events-auto'
                    : 'opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto group-focus-within:opacity-100 group-focus-within:pointer-events-auto'
                }`}
              >
                <button
                  type="button"
                  title="Edit Note (⏎)"
                  disabled={submitting}
                  className="grid place-items-center w-5 h-5 rounded text-secondary hover:text-primary"
                  onClick={(e) => {
                    e.stopPropagation();
                    onSelectNote(note.id, true);
                  }}
                >
                  <Pencil className="w-3 h-3" />
                </button>
                <DestructiveButton icon={Trash2} className="size-5! [&>svg]:size-3"
                  aria-label="Delete Note" title="Delete Note (⌫)"
                  disabled={submitting}
                  onClick={(e) => {
                    e.stopPropagation();
                    onDeleteNote(note.id);
                  }} />
              </div>
            </div>
          );
          return (
            <MacContextMenu key={note.id} trigger={row}>
              <MacMenuItem label="Edit Note" disabled={submitting} onClick={() => onSelectNote(note.id, true)} />
              <MacMenuItem label="Add Another Region" disabled={submitting} onClick={() => onStartAddRegion(note.id)} />
              <MacMenuSeparator />
              <MacMenuItem label="Delete Note" disabled={submitting} destructive onClick={() => onDeleteNote(note.id)} />
            </MacContextMenu>
          );
        })
      )}
    </div>
  );
}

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
  submitUnconfirmed = false,
  onStartReview,
  onEditSavedReview,
  currentDeviceRegistration,
  contextLimits,
  savedReview,
  onSavedReviewShown,
  recoveredText,
  onDiscardText,
  onCancelReview,
  onSelectNote,
  onStartAddRegion,
  onDeleteNote,
  onContextChange,
  onSubmit,
  onApprove,
  onCopyText,
  onPendingUpdated,
  onBeginPendingRead,
}: ReviewTabProps) {
  const [summaries, setSummaries] = useState<ReviewSummaryRecord[]>([]);
  const [detail, setDetail] = useState<SavedReviewRecord | null>(null);
  const [checkingHistory, setCheckingHistory] = useState(false);
  const [filter, setFilter] = useState<'all' | 'open'>('all');
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [, setThumbVersion] = useState(0);

  const deviceRegistration = normalizeDeviceRegistration(device.registrationId);
  // Scoped per `callTool` and guest registration so reconnecting, switching devices, or guest replacement starts clean.
  const thumbnailCache = useMemo(() => new ReviewThumbnailCache(), [callTool, deviceRegistration]);
  const mountedRef = useRef(true);
  const activeRef = useRef(active);
  activeRef.current = active && (!isReviewing || checkingHistory);
  const deviceIdRef = useRef(device.id);
  deviceIdRef.current = device.id;
  const deviceRegistrationRef = useRef<string | null>(deviceRegistration);
  deviceRegistrationRef.current = deviceRegistration;
  const callToolRef = useRef(callTool);
  callToolRef.current = callTool;
  const summariesRef = useRef(summaries);
  summariesRef.current = summaries;
  const listTokenRef = useRef(0);
  const detailTokenRef = useRef(0);

  useLayoutEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      listTokenRef.current += 1;
      detailTokenRef.current += 1;
    };
  }, []);

  const liveDeviceRegistration = useCallback((): string | null => (
    currentDeviceRegistration ? currentDeviceRegistration(deviceIdRef.current) : deviceRegistrationRef.current
  ), [currentDeviceRegistration]);

  const expectedListScope = useCallback((): ReviewTabScopeSnapshot => ({
    token: listTokenRef.current,
    deviceId: deviceIdRef.current,
    connection: callToolRef.current,
    deviceRegistration: deviceRegistrationRef.current,
    active: mountedRef.current && activeRef.current,
  }), []);

  const currentListScope = useCallback((): ReviewTabScopeSnapshot => ({
    token: listTokenRef.current,
    deviceId: deviceIdRef.current,
    connection: callToolRef.current,
    deviceRegistration: liveDeviceRegistration(),
    active: mountedRef.current && activeRef.current,
  }), [liveDeviceRegistration]);

  const expectedDetailScope = useCallback((): ReviewTabScopeSnapshot => ({
    token: detailTokenRef.current,
    deviceId: deviceIdRef.current,
    connection: callToolRef.current,
    deviceRegistration: deviceRegistrationRef.current,
    active: mountedRef.current && activeRef.current,
  }), []);

  const currentDetailScope = useCallback((): ReviewTabScopeSnapshot => ({
    token: detailTokenRef.current,
    deviceId: deviceIdRef.current,
    connection: callToolRef.current,
    deviceRegistration: liveDeviceRegistration(),
    active: mountedRef.current && activeRef.current,
  }), [liveDeviceRegistration]);

  useEffect(() => {
    if (copiedKey === null) return;
    const timer = setTimeout(() => setCopiedKey(null), 1600);
    return () => clearTimeout(timer);
  }, [copiedKey]);

  // A back action or a new selection retires every outstanding read, including
  // a list refresh started by an earlier write. A list never changes navigation.
  const changeView = useCallback(() => {
    listTokenRef.current += 1;
    detailTokenRef.current += 1;
    setLoading(false);
    setLoadError(null);
  }, []);

  const discardPreview = useCallback((id: string) => {
    if (thumbnailCache.delete(device.id, id, { scope: callTool })) setThumbVersion((v) => v + 1);
  }, [device.id, callTool, thumbnailCache]);

  const loadList = useCallback(async () => {
    listTokenRef.current += 1;
    const expected = expectedListScope();
    const commitPending = onBeginPendingRead?.();
    setLoading(true);
    setLoadError(null);
    const outcome = await loadReviewList({
      expected,
      current: currentListScope,
      cache: thumbnailCache,
      fetchList: () => callTool('list_reviews', { format: 'json', limit: 20 }),
      onPending: commitPending,
    });
    if (outcome.status === 'stale') return;
    setLoading(false);
    if (outcome.status === 'error') {
      setLoadError(outcome.message);
      return;
    }
    if (outcome.cacheChanged) setThumbVersion((v) => v + 1);
    const { reviews, pending } = outcome.list;
    setSummaries(reviews);
    summariesRef.current = reviews;
    if (!commitPending) onPendingUpdated(pending);
    // A replacement with the same id cannot inherit a Reopen comment or picture.
    setDetail((current) => {
      if (!current) return null;
      const listed = reviews.find((item) => item.id === current.id);
      return listed && listed.editToken === current.editToken ? current : null;
    });
  }, [callTool, currentListScope, expectedListScope, onBeginPendingRead, onPendingUpdated, thumbnailCache]);

  // All edit paths, including Save on the mirror, publish the host's accepted
  // record at once. Filenames can be reused, so never graft the old images on it.
  const showAcceptedReview = useCallback((saved: SavedReviewRecord) => {
    changeView();
    discardPreview(saved.id);
    setDetail(saved);
    setSummaries((previous) => previous.map((item) => item.id !== saved.id ? item : {
      ...item,
      editToken: saved.editToken,
      updatedAt: saved.updatedAt,
      prompt: saved.prompt,
      previewText: saved.notes[0]?.text,
      firstScreenFile: null,
      noteCount: saved.notes.length,
      openNotes: saved.notes.filter((n) => n.status === 'open').length,
      acceptedNotes: saved.notes.filter((n) => n.status === 'accepted').length,
      resolvedNotes: saved.notes.filter((n) => n.status === 'resolved').length,
    }));
  }, [changeView, discardPreview]);

  useLayoutEffect(() => {
    changeView();
    setSummaries([]);
    setDetail(null);
    setCheckingHistory(false);
    setFilter('all');
  }, [device.id, deviceRegistration, callTool, changeView]);

  useLayoutEffect(() => {
    if (!savedReview) return;
    if (savedReview.deviceId === device.id) showAcceptedReview(savedReview);
    onSavedReviewShown(null);
  }, [device.id, savedReview, showAcceptedReview, onSavedReviewShown]);

  useLayoutEffect(() => {
    changeView();
    if (!isReviewing && checkingHistory) {
      setCheckingHistory(false);
      return;
    }
    if (active && (!isReviewing || checkingHistory)) void loadList();
  }, [active, isReviewing, checkingHistory, changeView, loadList]);

  // Lazily fetch screen-1 marked thumbnails for visible summary cards (cached per connection, device, version + file).
  useEffect(() => {
    if (!active || (isReviewing && !checkingHistory) || detail || summaries.length === 0) return;
    let cancelled = false;
    const missing = summaries.filter((item) =>
      thumbnailCache.needsFetchForSummary(device.id, item, { scope: callTool }),
    );
    if (missing.length === 0) return;
    const expected = expectedListScope();

    void (async () => {
      for (const item of missing.slice(0, 8)) {
        if (cancelled || !isSavedReviewEditCurrent(expected, currentListScope())) return;
        try {
          const rep = await callTool('get_review', {
            id: item.id,
            include_images: true,
            screens_only: true,
            format: 'json',
          });
          if (cancelled || !isSavedReviewEditCurrent(expected, currentListScope())) return;
          if (rep.type === 'tool' && rep.isError) continue;
          const rec = parseReviewDetail(rep);
          if (!rec || rec.id !== item.id || rec.deviceId !== device.id) continue;
          const latest = summariesRef.current.find((s) => s.id === item.id) ?? item;
          if (thumbnailCache.syncFromDetail(device.id, rec, { scope: callTool, expectedSummary: latest })) {
            setThumbVersion((v) => v + 1);
          }
        } catch {
          // Best-effort thumbnail preview.
        }
      }
    })();

    return () => { cancelled = true; };
  }, [active, isReviewing, checkingHistory, detail, summaries, device.id, deviceRegistration, callTool, currentListScope, expectedListScope, thumbnailCache]);

  async function readSummary(item: ReviewSummaryRecord, copy = false) {
    changeView();
    const outcome = await loadReviewDetail({
      reviewId: item.id,
      expected: expectedDetailScope(),
      current: currentDetailScope,
      cache: thumbnailCache,
      expectedSummary: () => item,
      fetchDetail: () => callTool('get_review', { id: item.id, include_images: !copy, format: 'json' }),
    });
    if (outcome.status === 'stale') return;
    if (outcome.status === 'unavailable') {
      discardPreview(item.id);
      setLoadError(changedSinceSelectedMessage());
      return;
    }
    if (outcome.cacheChanged) setThumbVersion((v) => v + 1);
    if (outcome.status === 'error') {
      setLoadError(outcome.message);
      return;
    }
    if (copy) await handleCopySaved(outcome.detail);
    else setDetail(outcome.detail);
  }

  async function editReview(target: Pick<ReviewSummaryRecord, 'id' | 'editToken'>, initialNoteNumber?: number) {
    changeView();
    const expected = expectedDetailScope();
    const outcome = await loadSavedReviewEdit({
      reviewId: target.id,
      expectedEditToken: target.editToken,
      initialNoteNumber,
      expected,
      current: currentDetailScope,
      fetchReview: () => callTool('get_review', {
        id: target.id, include_images: true, raw_screens: true, format: 'json',
      }),
    });
    if (outcome.status === 'stale') return;
    if (outcome.status === 'ready') {
      onEditSavedReview(outcome.edit, device.id, expected.deviceRegistration);
      return;
    }
    discardPreview(target.id);
    const message = outcome.status === 'error' ? errorMessage(outcome.error) : changedSinceSelectedMessage();
    if (message === changedSinceSelectedMessage()) setDetail(null);
    setLoadError(message);
  }

  function clearSelection() {
    changeView();
    setDetail(null);
  }

  async function handleCopyDraft() {
    const text = formatCopyPrompt({
      deviceName: device.name,
      prompt: pendingRequest?.message,
      notes,
      context,
    });
    setCopiedKey(await onCopyText(text) ? 'draft' : null);
  }

  async function handleCopySaved(review: SavedReviewRecord) {
    const asDrafts = review.notes.map((n) => savedNoteToDraft(n, review.id));
    const text = formatCopyPrompt({
      reviewId: review.id,
      deviceName: review.deviceName,
      screenTitle: review.screens?.[0]?.title ?? null,
      prompt: review.prompt,
      notes: asDrafts,
      context: review.context,
    });
    setCopiedKey(await onCopyText(text) ? review.id : null);
  }

  async function handleDeleteReview(target: Pick<ReviewSummaryRecord, 'id' | 'editToken'>) {
    changeView();
    const expected = expectedListScope();
    const outcome = await mutateSavedReview({
      action: 'delete',
      reviewId: target.id,
      editToken: target.editToken,
      latestSummary: summariesRef.current.find((s) => s.id === target.id) ?? null,
      expected,
      current: currentListScope,
      buildArgs: (token) => buildDeleteReviewArgs(target.id, token, expected.deviceRegistration),
      sendSave: (args) => callTool('save_review', args),
    });
    if (outcome.status === 'stale') return;
    if (outcome.status === 'error') {
      setLoadError(outcome.message);
      return;
    }
    discardPreview(target.id);
    setDetail((current) => current?.id === target.id ? null : current);
    setSummaries((list) => list.filter((item) => item.id !== target.id));
    await loadList();
  }

  async function handleNoteStatus(
    target: Pick<SavedReviewRecord, 'id' | 'editToken'>,
    noteNumber: number,
    status: 'open' | 'accepted',
    comment?: string,
  ): Promise<boolean> {
    changeView();
    const expected = expectedDetailScope();
    const outcome = await mutateSavedReview({
      action: 'update',
      reviewId: target.id,
      editToken: target.editToken,
      latestSummary: summariesRef.current.find((s) => s.id === target.id) ?? null,
      expected,
      current: currentDetailScope,
      buildArgs: (token) => buildNoteStatusArgs(target.id, noteNumber, status, token, comment, expected.deviceRegistration),
      sendSave: (args) => callTool('save_review', args),
    });
    if (outcome.status === 'stale') return false;
    if (outcome.status === 'error') {
      setLoadError(outcome.message);
      return false;
    }
    if (!outcome.review) return false;
    showAcceptedReview(outcome.review);
    void loadList();
    return true;
  }

  // MARK: Active Review / Edit Mode (matches Mac ActiveReviewInspector)

  const readOnlyHistory = isReviewing && checkingHistory;
  const canInspectHistory = Boolean(
    submitError && (submitUnconfirmed || /\brefresh\b/i.test(submitError) || isBusyPendingRequestError(submitError)),
  );

  if (isReviewing && !checkingHistory) {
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

        <DraftNotes notes={notes} selectedNoteId={selectedNoteId} submitting={submitting}
          onSelectNote={onSelectNote} onStartAddRegion={onStartAddRegion} onDeleteNote={onDeleteNote} />

        <div className="max-h-[70%] overflow-y-auto pt-2 pb-2.5 border-t border-separator space-y-2">
          {selectedNoteId && (
            <div className="text-[10.5px] text-secondary">⌫ Delete · ⏎ Edit · V/R/A/D/T Tools</div>
          )}
          <fieldset className="min-w-0">
            <legend className="mb-1.5 text-[11px] font-medium text-secondary">Send with each note</legend>
            <GlassControls className="divide-y divide-separator overflow-clip rounded-xl border border-card-border bg-card px-2.5">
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
                    disabled={submitting || contextLimits?.[key] === false}
                    checked={context[key]}
                    onCheckedChange={next => onContextChange({ ...context, [key]: next })}
                  />
                </label>
              ))}
            </GlassControls>
          </fieldset>

          {submitError && (
            <div className="space-y-1.5">
              <div role="alert" className="text-[11px] text-error">{submitError}</div>
              {canInspectHistory && (
                <button
                  type="button"
                  className="push-button small"
                  disabled={submitting}
                  onClick={() => {
                    setDetail(null);
                    setCheckingHistory(true);
                  }}
                >
                  Check Saved Reviews
                </button>
              )}
            </div>
          )}

          {editingReviewId ? (
            <div className="flex items-center gap-2 pt-1">
              <DestructiveButton icon={Trash2} className="small" disabled={submitting} onClick={onCancelReview}>
                Discard Edits
              </DestructiveButton>
              <div className="flex-1" />
              <button
                type="button"
                className="push-button small primary"
                disabled={notes.length === 0 || submitting}
                onClick={() => void onSubmit()}
              >
                {submitting ? 'Saving…' : 'Save Changes'}
              </button>
            </div>
          ) : (
            <div className="flex items-center gap-2 pt-1">
              <button
                type="button"
                className="push-button small"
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
                  className="push-button small primary"
                  disabled={notes.length === 0 || submitting}
                  onClick={() => void onSubmit()}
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
    const firstImg = screenPreviewImage(detail, firstScreen);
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
            {readOnlyHistory ? (
              <button
                type="button"
                className="push-button small"
                onClick={() => {
                  setDetail(null);
                  setCheckingHistory(false);
                }}
              >
                Back to Draft
              </button>
            ) : (
              <>
                <button
                  type="button"
                  className="push-button small inline-flex items-center gap-1"
                  title="Reopen this review on the mirror to edit annotations"
                  onClick={() => void editReview(detail)}
                >
                  <Pencil className="w-3 h-3" />
                  Edit
                </button>
                <DestructiveButton icon={Trash2} className="size-6!"
                  title="Delete Review"
                  aria-label="Delete Review"
                  onClick={() => void handleDeleteReview(detail)} />
              </>
            )}
          </div>
        </div>

        {loadError && <div role="alert" className="text-[11px] text-error mb-2">{loadError}</div>}

        <div className="flex-1 min-h-0 overflow-y-auto space-y-2 pb-3">
          {/* Summary card with clickable screen preview + unmistakable Copy Prompt button */}
          <div className="mac-card p-2.5">
            {screens.length <= 1 ? (
              <div className="flex items-start gap-2.5">
                {firstImg && (
                  readOnlyHistory ? (
                    <div className="relative w-[52px] h-[92px] rounded-[7px] overflow-hidden border border-separator flex-none bg-hover">
                      <img src={firstImg} alt="Screen 1" className="w-full h-full object-cover" />
                    </div>
                  ) : (
                    <button
                      type="button"
                      title="Click to edit annotations on Screen 1"
                      onClick={() => void editReview(detail)}
                      className="group relative w-[52px] h-[92px] rounded-[7px] overflow-hidden border border-separator hover:border-accent flex-none bg-hover cursor-pointer"
                    >
                      <img src={firstImg} alt="Screen 1" className="w-full h-full object-cover" />
                      <span className="absolute inset-0 bg-black/45 opacity-0 group-hover:opacity-100 transition-opacity flex items-center justify-center gap-1 text-[9.5px] font-semibold text-white">
                        <Pencil className="w-2.5 h-2.5" />
                        Edit
                      </span>
                    </button>
                  )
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
                      className="push-button small"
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
                    const imgUrl = screenPreviewImage(detail, screen);
                    const count = detail.notes.filter((n) => n.screenIndex === screen.index).length;
                    return (
                      <button
                        key={screen.index}
                        type="button"
                        disabled={readOnlyHistory}
                        onClick={() => { if (!readOnlyHistory) void editReview(detail); }}
                        className="group flex flex-col items-center gap-1 flex-none cursor-pointer disabled:cursor-default"
                      >
                        <div className="relative w-[52px] h-[92px] rounded-[7px] overflow-hidden border border-separator group-hover:border-accent bg-hover">
                          {imgUrl ? (
                            <img src={imgUrl} alt={`Screen ${screen.index}`} className="w-full h-full object-cover" />
                          ) : (
                            <div className="w-full h-full grid place-items-center text-secondary">
                              <ImageIcon className="w-4 h-4" />
                            </div>
                          )}
                          {!readOnlyHistory && (
                            <span className="absolute inset-0 bg-black/45 opacity-0 group-hover:opacity-100 transition-opacity flex items-center justify-center gap-1 text-[9.5px] font-semibold text-white">
                              <Pencil className="w-2.5 h-2.5" />
                              Edit
                            </span>
                          )}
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
                  className="push-button small"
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
                key={JSON.stringify([device.id, detail.id, detail.editToken, note.number])}
                review={detail}
                note={note}
                readOnly={readOnlyHistory}
                onEdit={() => void editReview(detail, note.number)}
                onAccept={() => handleNoteStatus(detail, note.number, 'accepted')}
                onReopen={(comment) => handleNoteStatus(detail, note.number, 'open', comment)}
              />
            ))
          )}
        </div>
      </div>
    );
  }

  // MARK: Saved Reviews Master List (matches Mac SavedReviewsListView 1:1)

  const visibleSummaries = filter === 'open' ? summaries.filter((s) => s.openNotes > 0) : summaries;

  return (
    <div className="flex flex-1 flex-col min-h-0">
      <div className="flex items-center justify-between py-2 gap-2">
        <div className="flex items-center gap-1.5">
          {readOnlyHistory ? (
            <button
              type="button"
              className="inline-flex items-center gap-1 text-[12px] font-medium text-secondary hover:text-primary"
              onClick={() => {
                setDetail(null);
                setCheckingHistory(false);
              }}
            >
              <ChevronLeft className="w-3.5 h-3.5" />
              Back to Draft
            </button>
          ) : (
            <h3 className="text-[13px] font-semibold text-primary">Reviews</h3>
          )}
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
          {!readOnlyHistory && (
            <button
              type="button"
              className="push-button primary text-[11px] px-2.5 py-1 inline-flex items-center gap-1"
              disabled={submitting}
              onClick={() => onStartReview(null)}
            >
              <PencilLine className="w-3 h-3" />
              New
            </button>
          )}
        </div>
      </div>

      {readOnlyHistory && (
        <div className="mb-2 rounded-lg border border-separator bg-hover/60 px-2.5 py-1.5 text-[11px] text-secondary">
          Your draft is kept while you check saved reviews.
        </div>
      )}

      {recoveredText && (
        <div className="mb-2 rounded-xl border border-separator p-2 text-[12px]">
          <label>
            Draft text from before the disconnect
            <textarea readOnly value={recoveredText} className="mac-textarea mt-1 block min-h-14 select-text font-sans text-[12px]" />
          </label>
          <p>Check your saved reviews before sending these notes again.</p>
          <DestructiveButton icon={Trash2} className="small mt-1" onClick={onDiscardText}>Discard Text</DestructiveButton>
        </div>
      )}

      {(summaries.length > 1 || filter === 'open') && (
        <GlassControls className="mb-2">
          <MacSegmentedControl
            ariaLabel="Reviews"
            value={filter}
            options={[{ value: 'all', label: 'All' }, { value: 'open', label: 'Open' }]}
            onChange={setFilter}
          />
        </GlassControls>
      )}

      {pendingRequest && (
        <div className="mb-2 p-2.5 rounded-xl border border-accent/40 bg-accent/10 space-y-1.5">
          <div className="flex items-center gap-1.5 text-[11.5px] font-semibold text-primary">
            <Sparkle className="w-3.5 h-3.5 text-pink-400" />
            {pendingRequesterName(pendingRequest)} is waiting for review
          </div>
          <div className="text-[11px] text-secondary">“{pendingRequest.message}”</div>
          {!readOnlyHistory && (
            <div className="flex items-center gap-1.5 pt-0.5">
              <button
                type="button"
                className="push-button primary text-[11px] px-2 py-0.5"
                disabled={submitting}
                onClick={() => onStartReview(pendingRequest)}
              >
                Annotate
              </button>
              <button
                type="button"
                className="push-button text-[11px] px-2 py-0.5"
                disabled={submitting}
                onClick={async () => {
                  const expected = expectedListScope();
                  await onApprove(pendingRequest.id);
                  if (isSavedReviewEditCurrent(expected, currentListScope())) void loadList();
                }}
              >
                Approve
              </button>
            </div>
          )}
        </div>
      )}

      {(loadError || submitError) && <div role="alert" className="text-[11px] text-error mb-2">{loadError || submitError}</div>}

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
            const thumbUrl = thumbnailCache.getForSummary(device.id, item, { scope: callTool });
            const row = (
              <div className="group relative">
                <button
                  type="button"
                  onClick={() => void readSummary(item)}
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
                      <span className="absolute -right-1 -bottom-1 px-1 py-0.2 rounded-full bg-accent text-on-accent text-[8.5px] font-bold tabular-nums leading-tight">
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

                <div className="absolute top-2 right-2 flex items-center gap-0.5 opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto group-focus-within:opacity-100 group-focus-within:pointer-events-auto transition-opacity">
                  {!readOnlyHistory && (
                    <button
                      type="button"
                      title="Edit Annotations"
                      className="grid place-items-center w-5 h-5 rounded text-secondary hover:text-primary"
                      onClick={(e) => {
                        e.stopPropagation();
                        void editReview(item);
                      }}
                    >
                      <Pencil className="w-3 h-3" />
                    </button>
                  )}
                  <button
                    type="button"
                    title="Copy Prompt"
                    className="grid place-items-center w-5 h-5 rounded text-secondary hover:text-primary"
                    onClick={(e) => {
                      e.stopPropagation();
                      void readSummary(item, true);
                    }}
                  >
                    {copiedKey === item.id ? <Check className="w-3 h-3 text-emerald-400" /> : <Copy className="w-3 h-3" />}
                  </button>
                  {!readOnlyHistory && (
                    <DestructiveButton icon={Trash2} className="size-5! [&>svg]:size-3"
                      aria-label="Delete Review" title="Delete Review"
                      onClick={(e) => {
                        e.stopPropagation();
                        void handleDeleteReview(item);
                      }} />
                  )}
                </div>
              </div>
            );
            return (
              <MacContextMenu key={item.id} trigger={row}>
                <MacMenuItem label="Open Review" onClick={() => void readSummary(item)} />
                {!readOnlyHistory && <MacMenuItem label="Edit Annotations" onClick={() => void editReview(item)} />}
                <MacMenuItem label="Copy Prompt" onClick={() => void readSummary(item, true)} />
                {!readOnlyHistory && <>
                  <MacMenuSeparator />
                  <MacMenuItem label="Delete Review" destructive onClick={() => void handleDeleteReview(item)} />
                </>}
              </MacContextMenu>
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
  readOnly = false,
  onEdit,
  onAccept,
  onReopen,
}: {
  review: SavedReviewRecord;
  note: SavedReviewNote;
  readOnly?: boolean;
  onEdit: () => void;
  onAccept: () => Promise<boolean>;
  onReopen: (comment: string) => Promise<boolean>;
}) {
  const [reopening, setReopening] = useState(false);
  const [reopenComment, setReopenComment] = useState('');
  const statusBadge = STATUS_STYLE[note.status] ?? STATUS_STYLE.open;
  const badgeColor = note.shapes[0]?.color ?? DEFAULT_REVIEW_COLOR;
  const { before: beforeImg, after: afterImg } = noteCropImages(review, note);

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
          {review.context?.includeElements !== false && note.elements.length > 0 && (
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
          {note.code && <div className="font-mono text-[9.5px] text-secondary break-words">{note.code}</div>}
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

      {!readOnly && (note.status === 'resolved' || note.status === 'needsUser') && (
        reopening ? (
          <div className="pl-[25px] space-y-1.5 pt-1">
            <input
              type="text"
              value={reopenComment}
              onChange={(e) => setReopenComment(e.target.value)}
              placeholder="What still needs fixing?"
              aria-label="What still needs fixing?"
              className="mac-input"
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
                onClick={async () => {
                  const text = reopenComment;
                  const ok = await onReopen(text);
                  if (ok) {
                    setReopening(false);
                    setReopenComment('');
                  }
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
            <button type="button" className="push-button primary small" onClick={() => void onAccept()}>
              {note.status === 'needsUser' ? 'I’m Done' : 'Accept'}
            </button>
          </div>
        )
      )}

      {!readOnly && (
        <button
          type="button"
          title={`Edit Note #${note.number} on Mirror`}
          className="absolute top-2 right-2 grid place-items-center w-5 h-5 rounded text-secondary hover:text-primary opacity-0 pointer-events-none group-hover:opacity-100 group-hover:pointer-events-auto transition-opacity"
          onClick={onEdit}
        >
          <Pencil className="w-3 h-3" />
        </button>
      )}
    </div>
  );
}
