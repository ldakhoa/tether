import { useState } from 'react';
import { Download, PencilLine, Save } from 'lucide-react';
import { DraftNotes } from '../components/ReviewTab.tsx';
import { ReviewOverlay } from '../components/ReviewOverlay.tsx';
import {
  DEFAULT_REVIEW_COLOR, addShapeToNotes, deleteAndRenumberNotes,
  type DraftReviewNote, type ReviewTool,
} from '../lib/review.ts';
import { saveBlob } from '../lib/saving.ts';
import type { Rect } from '../types.ts';
import { MacDisclosure } from '../ui/MacCollapsible.tsx';
import type { LogEvent } from './diagnostics.ts';
import { reviewDocument, type Sheet, type Source } from './preview.ts';

// The overlay and the inspector act on the same draft, selection and undo stack.
export function usePreviewReview({ sheet, onChange, onStart, onDone, reviewing }: {
  sheet: Sheet;
  onChange: (notes: DraftReviewNote[]) => void;
  onStart: () => void;
  onDone: () => void;
  reviewing: boolean;
}) {
  const [tool, setTool] = useState<ReviewTool>('rect');
  const [color, setColor] = useState(DEFAULT_REVIEW_COLOR);
  const [editing, edit] = useState<string | null>(null);
  const [selected, select] = useState<string | null>(null);
  const [adding, addRegion] = useState<string | null>(null);
  const [undo, setUndo] = useState<DraftReviewNote[][]>([]);
  const { notes } = sheet;

  function selectNote(id: string | null, open = false) {
    select(id);
    edit(open ? id : null);
    addRegion(null);
  }

  function change(next: DraftReviewNote[]) {
    setUndo(prev => [...prev.slice(-39), notes]);
    onChange(next);
  }

  function begin(id: string | null = null, open = false) {
    if (!reviewing) {
      setUndo([]);
      setTool('rect');
      onStart();
    }
    selectNote(id, open);
  }

  function startRegion(id: string) {
    begin(id);
    addRegion(id);
    setTool('rect');
  }

  function remove(id: string) {
    change(deleteAndRenumberNotes(notes, id));
    selectNote(null);
  }

  const overlay = (rect: Rect, radius: string) => (
    <ReviewOverlay
      screenRect={rect} screenRadius={radius} uprightPoints={sheet.viewport}
      frozenDataUrl={null} livePreview
      elements={[]} snapToElements={false} pendingRequest={null} submitting={false}
      tool={tool} color={color} notes={notes}
      selectedNoteId={selected} editingNoteId={editing} addingToNoteId={adding}
      onToolChange={setTool} onColorChange={setColor} onSelectNote={selectNote}
      onStartAddRegion={startRegion}
      onCancelAddRegion={() => addRegion(null)}
      onAddShape={shape => {
        const next = addShapeToNotes(notes, shape, [], adding);
        change(next.notes);
        selectNote(next.activeId, true);
      }}
      onUpdateNote={(id, mutate) => onChange(notes.map(note => note.id === id ? mutate(note) : note))}
      onDeleteNote={remove}
      canUndo={undo.length > 0}
      onUndo={() => {
        if (!undo.length) return;
        onChange(undo[undo.length - 1]);
        setUndo(undo.slice(0, -1));
        selectNote(null);
      }}
      onCloseEditor={() => edit(null)} onDone={onDone}
      onApprove={onDone} onDecline={onDone} onSend={onDone}
    />
  );

  return { overlay, begin, startRegion, remove, selected: reviewing ? selected : null };
}

export function ReviewNotes({ source, sheets, current, review, reviewing, running, log }: {
  source: Source;
  sheets: Sheet[];
  current: Sheet;
  review: ReturnType<typeof usePreviewReview>;
  reviewing: boolean;
  running: boolean;
  log: LogEvent;
}) {
  const [saving, setSaving] = useState(false);
  const [result, setResult] = useState<{ body: string; message: string } | null>(null);
  const report = reviewDocument(source, sheets);
  const body = JSON.stringify(report);
  const other = sheets.filter(sheet => sheet !== current && sheet.notes.length);

  async function save() {
    if (!source.reviewToken || saving) return;
    setSaving(true);
    setResult(null);
    try {
      const response = await fetch('/reviews', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Tether-Review': source.reviewToken },
        body,
      });
      if (response.status !== 201) throw new Error();
      const { file } = await response.json();
      setResult({ body, message: 'Saved ' + file });
      log('Saved review for agent.', 'notice');
    } catch {
      setResult({ body, message: 'Could not save to the workspace. Download your notes to keep them.' });
      log('Could not save review.', 'error');
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="flex flex-col min-h-0 flex-1 gap-2 overflow-y-auto thin-scroll pb-2.5">
      <div className="flex items-center justify-between px-1">
        <h3 className="text-[13px] font-semibold">Review</h3>
        <span className="text-[11px] text-secondary">
          {report.notes.length} {report.notes.length === 1 ? 'note' : 'notes'} · {current.viewport.width} × {current.viewport.height}
        </span>
      </div>
      <div className="flex-none px-1 pt-0.5">
        <DraftNotes notes={current.notes} selectedNoteId={review.selected} submitting={!running || saving}
          onSelectNote={(id, open) => review.begin(id, open || id === review.selected)}
          onStartAddRegion={review.startRegion} onDeleteNote={review.remove}
          hint={!running ? 'Launch the app to mark it up.' : reviewing
            ? 'Drag on the preview to add a note.' : 'Mark a region or add a comment for your coding agent.'} />
        {other.length > 0 && (
          <MacDisclosure title="Other screens" className="text-[12px]">
            {other.map((sheet, index) => (
              <div key={index} className="py-1">
                <p className="text-secondary">{sheet.layout} · {sheet.viewport.width} × {sheet.viewport.height}</p>
                {sheet.notes.map(note => <p key={note.id} className="break-words">{note.number}. {note.text || 'Marked region'}</p>)}
              </div>
            ))}
          </MacDisclosure>
        )}
      </div>
      <div className="flex flex-none flex-col gap-2 border-t border-separator pt-2">
        {!reviewing && <button className="push-button" type="button" disabled={!running} onClick={() => review.begin()}>
          <PencilLine size={14} /> Mark Up
        </button>}
        {report.notes.length > 0 && (
          <>
            <button type="button" className="push-button" onClick={() =>
              saveBlob(new Blob([JSON.stringify(report, null, 2)], { type: 'application/json' }), 'tether-review.json')}>
              <Download size={14} /> Download Notes
            </button>
            {source.reviewToken && (
              <button type="button" className="push-button primary" disabled={saving} onClick={save}>
                <Save size={14} /> {saving ? 'Saving…' : 'Save for Agent'}
              </button>
            )}
            <p className="text-[11px] text-secondary" role="status">
              {result?.body === body ? result.message : 'Notes include the build, viewport and marked regions. No screenshot is captured.'}
            </p>
          </>
        )}
      </div>
    </div>
  );
}
