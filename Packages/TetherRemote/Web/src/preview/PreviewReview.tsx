import { useState } from 'react';
import { Download, PencilLine, Save } from 'lucide-react';
import { ReviewOverlay } from '../components/ReviewOverlay.tsx';
import {
  DEFAULT_REVIEW_COLOR, NOTE_KIND_LABEL, addShapeToNotes, deleteAndRenumberNotes,
  type DraftReviewNote, type ReviewTool,
} from '../lib/review.ts';
import { saveBlob } from '../lib/saving.ts';
import type { Rect } from '../types.ts';
import { MacSection } from '../ui/MacControls.tsx';
import { reviewDocument, type Sheet, type Source } from './preview.ts';

export function PreviewReview({ sheet, rect, radius, editId, onChange, onDone }: {
  sheet: Sheet;
  rect: Rect;
  radius: string;
  editId: string | null;
  onChange: (notes: DraftReviewNote[]) => void;
  onDone: () => void;
}) {
  const [tool, setTool] = useState<ReviewTool>('rect');
  const [color, setColor] = useState(DEFAULT_REVIEW_COLOR);
  const [editing, edit] = useState(editId);
  const [selected, select] = useState(editId);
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

  return (
    <ReviewOverlay
      screenRect={rect} screenRadius={radius} uprightPoints={sheet.viewport}
      frozenDataUrl={null} livePreview
      elements={[]} snapToElements={false} pendingRequest={null} submitting={false}
      tool={tool} color={color} notes={notes}
      selectedNoteId={selected} editingNoteId={editing} addingToNoteId={adding}
      onToolChange={setTool} onColorChange={setColor} onSelectNote={selectNote}
      onStartAddRegion={id => { addRegion(id); edit(null); setTool('rect'); }}
      onCancelAddRegion={() => addRegion(null)}
      onAddShape={shape => {
        const next = addShapeToNotes(notes, shape, [], adding);
        change(next.notes);
        selectNote(next.activeId, true);
      }}
      onUpdateNote={(id, mutate) => onChange(notes.map(note => note.id === id ? mutate(note) : note))}
      onDeleteNote={id => { change(deleteAndRenumberNotes(notes, id)); selectNote(null); }}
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
}

export function ReviewNotes({ source, sheets, current, onEdit }: {
  source: Source;
  sheets: Sheet[];
  current: Sheet;
  onEdit: (id: string | null) => void;
}) {
  const [saving, setSaving] = useState(false);
  const [result, setResult] = useState('');
  const report = reviewDocument(source, sheets);

  async function save() {
    if (!source.reviewToken || saving) return;
    setSaving(true);
    setResult('');
    try {
      const response = await fetch('/reviews', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Tether-Review': source.reviewToken },
        body: JSON.stringify(report),
      });
      if (response.status !== 201) throw new Error();
      const { file } = await response.json();
      setResult('Saved ' + file);
    } catch {
      setResult('Could not save to the workspace. Download your notes to keep them.');
    } finally {
      setSaving(false);
    }
  }

  return (
    <MacSection title="Visual Review">
      <div className="flex flex-col gap-2 p-2.5">
        {report.notes.length === 0 && (
          <p className="text-secondary">Mark a region or add a comment for your coding agent.</p>
        )}
        {sheets.map(sheet => sheet.notes.map(note => (
          <button key={note.id} type="button" className="text-left rounded-md enabled:hover:bg-hover p-1"
            disabled={current !== sheet} onClick={() => onEdit(note.id)}>
            <span className="flex items-center gap-1.5 text-secondary text-[11px]">
              <span className="size-2 rounded-full" style={{ background: note.shapes[0]?.color }} />
              {NOTE_KIND_LABEL[note.kind]} {note.number} · {sheet.viewport.width} × {sheet.viewport.height}
            </span>
            <span className="block break-words mt-0.5">{note.text || 'Marked region'}</span>
          </button>
        )))}
        <button className="push-button" type="button" onClick={() => onEdit(null)}>
          <PencilLine size={14} /> Mark Up
        </button>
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
              {result || 'Notes include the build, viewport and marked regions. No screenshot is captured.'}
            </p>
          </>
        )}
      </div>
    </MacSection>
  );
}
