// Frozen-screen SVG annotation overlay, Apple Markup floating toolbar, agent waiting banner,
// and inline note editor card for Visual Review mode in Tether's paired browser UI.

import {
  ArrowUpRight,
  Crosshair,
  Link2,
  MousePointer2,
  PenTool,
  PlusSquare,
  Sparkle,
  Square,
  Trash2,
  Type,
  Undo2,
  X,
} from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { PointerEvent } from 'react';
import { MacTooltip, MacTooltipGroup } from '../ui/MacTooltip.tsx';
import {
  REVIEW_COLORS,
  elementAtPoint,
  elementChipTitle,
  elementKey,
  pendingRequesterName,
  shapeAnchor,
  shapeBounds,
} from '../lib/review.ts';
import type {
  DraftReviewNote,
  PendingReviewRequest,
  ReviewElementAnchor,
  ReviewNoteKind,
  ReviewShape,
  ReviewTool,
} from '../lib/review.ts';
import type { Point, Rect, Size } from '../types.ts';

interface ReviewOverlayProps {
  screenRect: Rect;
  screenRadius: string;
  uprightPoints: Size;
  frozenDataUrl: string | null;
  elements: readonly ReviewElementAnchor[];
  notes: readonly DraftReviewNote[];
  tool: ReviewTool;
  color: string;
  snapToElements: boolean;
  canUndo: boolean;
  selectedNoteId: string | null;
  editingNoteId: string | null;
  editingReviewId?: string | null;
  addingToNoteId: string | null;
  pendingRequest: PendingReviewRequest | null;
  submitting: boolean;
  onToolChange: (tool: ReviewTool) => void;
  onColorChange: (hex: string) => void;
  onToggleSnap: () => void;
  onUndo: () => void;
  onSelectNote: (id: string | null, openEditor?: boolean) => void;
  onAddShape: (shape: ReviewShape, explicitElements?: ReviewElementAnchor[]) => void;
  onUpdateNote: (id: string, mutate: (note: DraftReviewNote) => DraftReviewNote) => void;
  onDeleteNote: (id: string) => void;
  onStartAddRegion: (id: string) => void;
  onCancelAddRegion: () => void;
  onCloseEditor: () => void;
  onDone: () => void;
  onApprove: () => void;
  onSend: () => void;
  onDecline: () => void;
}

type DragState =
  | null
  | { kind: 'rect'; start: Point; current: Point }
  | { kind: 'arrow'; start: Point; current: Point }
  | { kind: 'freehand'; points: Point[] };

const TOOLS: Array<{ id: ReviewTool; label: string; key: string; icon: typeof Square }> = [
  { id: 'select', label: 'Select', key: 'V', icon: MousePointer2 },
  { id: 'rect', label: 'Rectangle', key: 'R', icon: Square },
  { id: 'arrow', label: 'Arrow', key: 'A', icon: ArrowUpRight },
  { id: 'freehand', label: 'Freehand', key: 'D', icon: PenTool },
  { id: 'text', label: 'Text Callout', key: 'T', icon: Type },
];

const KINDS: Array<{ value: ReviewNoteKind; label: string }> = [
  { value: 'bug', label: 'Bug' },
  { value: 'change', label: 'Change' },
  { value: 'question', label: 'Question' },
];

function arrowHeadPoints(from: Point, to: Point, head = 12): string {
  const angle = Math.atan2(to.y - from.y, to.x - from.x);
  const spread = 0.5;
  const p1x = to.x - head * Math.cos(angle - spread);
  const p1y = to.y - head * Math.sin(angle - spread);
  const p2x = to.x - head * Math.cos(angle + spread);
  const p2y = to.y - head * Math.sin(angle + spread);
  return `${p1x},${p1y} ${to.x},${to.y} ${p2x},${p2y}`;
}

function polylinePoints(points: readonly Point[]): string {
  return points.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ');
}

function hitTestNotes(notes: readonly DraftReviewNote[], pt: Point): DraftReviewNote | null {
  for (let i = notes.length - 1; i >= 0; i -= 1) {
    const note = notes[i];
    for (const shape of note.shapes) {
      const anchor = shapeAnchor(shape);
      if (anchor && Math.hypot(pt.x - anchor.x, pt.y - anchor.y) <= 14) return note;
      const b = shapeBounds(shape);
      if (b && pt.x >= b.x - 6 && pt.x <= b.x + b.width + 6 && pt.y >= b.y - 6 && pt.y <= b.y + b.height + 6) {
        return note;
      }
    }
  }
  return null;
}

export function ReviewOverlay({
  screenRect,
  screenRadius,
  uprightPoints,
  frozenDataUrl,
  elements,
  notes,
  tool,
  color,
  snapToElements,
  canUndo,
  selectedNoteId,
  editingNoteId,
  editingReviewId = null,
  addingToNoteId,
  pendingRequest,
  submitting,
  onToolChange,
  onColorChange,
  onToggleSnap,
  onUndo,
  onSelectNote,
  onAddShape,
  onUpdateNote,
  onDeleteNote,
  onStartAddRegion,
  onCancelAddRegion,
  onCloseEditor,
  onDone,
  onApprove,
  onSend,
  onDecline,
}: ReviewOverlayProps) {
  const [drag, setDrag] = useState<DragState>(null);
  const [hovered, setHovered] = useState<ReviewElementAnchor | null>(null);
  const [showColors, setShowColors] = useState(false);
  const [showLinkMenu, setShowLinkMenu] = useState(false);
  const colorButton = useRef<HTMLButtonElement>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const textAreaRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    if (!submitting) return;
    setDrag(null);
    setHovered(null);
    setShowColors(false);
    setShowLinkMenu(false);
  }, [submitting]);

  const editingNote = editingNoteId ? notes.find((n) => n.id === editingNoteId) ?? null : null;

  useEffect(() => {
    if (editingNoteId) {
      setShowLinkMenu(false);
      requestAnimationFrame(() => textAreaRef.current?.focus());
    }
  }, [editingNoteId]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest?.('[aria-modal="true"]')) return;
      const typing = target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        if (showColors) {
          setShowColors(false);
          colorButton.current?.focus();
        } else if (editingNoteId) onCloseEditor();
        else if (addingToNoteId) onCancelAddRegion();
        else onDone();
        return;
      }
      if (submitting) return;
      if (!typing && (event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'z') {
        event.preventDefault();
        event.stopPropagation();
        onUndo();
        return;
      }
      if (!typing && (event.key === 'Delete' || event.key === 'Backspace') && selectedNoteId) {
        event.preventDefault();
        event.stopPropagation();
        onDeleteNote(selectedNoteId);
        return;
      }
      if (!typing && event.key === 'Enter' && selectedNoteId && !editingNoteId) {
        event.preventDefault();
        event.stopPropagation();
        onSelectNote(selectedNoteId, true);
        return;
      }
      if (!typing && !event.metaKey && !event.ctrlKey && !event.altKey) {
        const k = event.key.toLowerCase();
        const toolMap: Record<string, ReviewTool> = {
          v: 'select', '1': 'select',
          r: 'rect', '2': 'rect',
          a: 'arrow', '3': 'arrow',
          d: 'freehand', p: 'freehand', '4': 'freehand',
          t: 'text', '5': 'text',
        };
        if (toolMap[k]) {
          event.preventDefault();
          event.stopPropagation();
          onToolChange(toolMap[k]);
          if (addingToNoteId) onCancelAddRegion();
        } else if (k === 's') {
          event.preventDefault();
          event.stopPropagation();
          onToggleSnap();
        }
      }
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () => window.removeEventListener('keydown', onKeyDown, { capture: true });
  }, [
    submitting,
    showColors,
    editingNoteId,
    addingToNoteId,
    selectedNoteId,
    onCloseEditor,
    onCancelAddRegion,
    onDone,
    onUndo,
    onDeleteNote,
    onSelectNote,
    onToolChange,
    onToggleSnap,
  ]);

  function toDevicePoint(event: PointerEvent<SVGSVGElement>): Point {
    const bounds = event.currentTarget.getBoundingClientRect();
    const rx = bounds.width > 0 ? (event.clientX - bounds.left) / bounds.width : 0;
    const ry = bounds.height > 0 ? (event.clientY - bounds.top) / bounds.height : 0;
    return {
      x: Math.max(0, Math.min(uprightPoints.width, rx * uprightPoints.width)),
      y: Math.max(0, Math.min(uprightPoints.height, ry * uprightPoints.height)),
    };
  }

  function handlePointerDown(event: PointerEvent<SVGSVGElement>) {
    if (submitting) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    setShowColors(false);
    const pt = toDevicePoint(event);
    if (tool === 'select') {
      const hit = hitTestNotes(notes, pt);
      if (hit) onSelectNote(hit.id, event.detail >= 2);
      else onSelectNote(null, false);
      return;
    }
    if (tool === 'text') {
      if (!addingToNoteId) {
        const hit = hitTestNotes(notes, pt);
        if (hit) {
          onSelectNote(hit.id, event.detail >= 2);
          return;
        }
      }
      const snapped = snapToElements ? elementAtPoint(elements, uprightPoints, pt) : null;
      onAddShape({ kind: 'text', at: pt, text: '', color }, snapped ? [snapped] : []);
      return;
    }
    event.currentTarget.setPointerCapture(event.pointerId);
    if (tool === 'rect') setDrag({ kind: 'rect', start: pt, current: pt });
    else if (tool === 'arrow') setDrag({ kind: 'arrow', start: pt, current: pt });
    else if (tool === 'freehand') setDrag({ kind: 'freehand', points: [pt] });
  }

  function handlePointerMove(event: PointerEvent<SVGSVGElement>) {
    if (submitting) return;
    event.stopPropagation();
    const pt = toDevicePoint(event);
    if (!drag) {
      if (snapToElements && tool !== 'select') {
        setHovered(elementAtPoint(elements, uprightPoints, pt));
      } else if (hovered) {
        setHovered(null);
      }
      return;
    }
    if (drag.kind === 'rect') setDrag({ kind: 'rect', start: drag.start, current: pt });
    else if (drag.kind === 'arrow') setDrag({ kind: 'arrow', start: drag.start, current: pt });
    else if (drag.kind === 'freehand') {
      const last = drag.points[drag.points.length - 1];
      if (!last || Math.hypot(pt.x - last.x, pt.y - last.y) >= 2) {
        setDrag({ kind: 'freehand', points: [...drag.points, pt] });
      }
    }
  }

  function handlePointerUp(event: PointerEvent<SVGSVGElement>) {
    if (submitting) return;
    event.stopPropagation();
    if (!drag) return;
    const pt = toDevicePoint(event);
    const finished = drag;
    setDrag(null);
    if (finished.kind === 'rect') {
      const dx = Math.abs(pt.x - finished.start.x);
      const dy = Math.abs(pt.y - finished.start.y);
      if (dx < 5 && dy < 5) {
        if (!addingToNoteId) {
          const hit = hitTestNotes(notes, pt);
          if (hit) {
            onSelectNote(hit.id, event.detail >= 2);
            return;
          }
        }
        if (snapToElements) {
          const el = elementAtPoint(elements, uprightPoints, pt);
          if (el) {
            onAddShape(
              {
                kind: 'rect',
                frame: {
                  x: el.frame.x - 3,
                  y: el.frame.y - 3,
                  width: el.frame.width + 6,
                  height: el.frame.height + 6,
                },
                color,
              },
              [el],
            );
          }
        }
      } else {
        onAddShape({
          kind: 'rect',
          frame: {
            x: Math.min(finished.start.x, pt.x),
            y: Math.min(finished.start.y, pt.y),
            width: dx,
            height: dy,
          },
          color,
        });
      }
    } else if (finished.kind === 'arrow') {
      if (Math.hypot(pt.x - finished.start.x, pt.y - finished.start.y) >= 8) {
        onAddShape({ kind: 'arrow', from: finished.start, to: pt, color });
      }
    } else if (finished.kind === 'freehand') {
      const pts = [...finished.points, pt];
      if (pts.length >= 2) {
        onAddShape({ kind: 'freehand', points: pts, color });
      }
    }
  }

  const cursorClass = tool === 'select' ? 'cursor-default' : tool === 'text' ? 'cursor-text' : 'cursor-precision';

  return (
    <div
      id="review-overlay"
      className="absolute inset-0 z-20 select-none"
      onClick={(e) => e.stopPropagation()}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
      }}
    >
      {/* Frozen frame image clipped precisely to the mirrored screen */}
      <div
        className="absolute overflow-hidden"
        style={{
          left: `${screenRect.x}px`,
          top: `${screenRect.y}px`,
          width: `${screenRect.width}px`,
          height: `${screenRect.height}px`,
          borderRadius: screenRadius,
        }}
      >
        {frozenDataUrl ? (
          <img
            src={frozenDataUrl}
            alt="Frozen device screen"
            draggable={false}
            className="absolute inset-0 w-full h-full object-fill pointer-events-none"
          />
        ) : (
          <div className="absolute inset-0 grid place-items-center bg-black text-white text-sm">
            Screen not shared
          </div>
        )}

        {/* Interactive SVG drawing surface in upright device points */}
        <svg
          ref={svgRef}
          viewBox={`0 0 ${uprightPoints.width} ${uprightPoints.height}`}
          preserveAspectRatio="none"
          className={`absolute inset-0 w-full h-full touch-none ${cursorClass}`}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerLeave={() => setHovered(null)}
        >
          {/* Hover snapped element box */}
          {!drag && snapToElements && hovered && (
            <g pointerEvents="none">
              <rect
                x={hovered.frame.x}
                y={hovered.frame.y}
                width={hovered.frame.width}
                height={hovered.frame.height}
                rx={5}
                fill="rgba(10, 132, 255, 0.14)"
                stroke="#0a84ff"
                strokeWidth={1.6}
                strokeDasharray="4 3"
              />
            </g>
          )}

          {/* Existing annotations */}
          {notes.map((note) => {
            const selected = note.id === selectedNoteId || note.id === editingNoteId;
            const primaryColor = note.shapes[0]?.color ?? '#ff3b30';
            const centers = note.shapes
              .map(shapeBounds)
              .filter((b): b is Rect => b !== null)
              .map((b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 }));

            return (
              <g key={note.id}>
                {centers.length > 1 && centers.slice(1).map((to, idx) => {
                  const from = centers[idx];
                  const cx = (from.x + to.x) / 2;
                  const cy = Math.max(from.y, to.y) + 18;
                  return (
                    <path
                      key={`link-${idx}`}
                      d={`M ${from.x} ${from.y} Q ${cx} ${cy} ${to.x} ${to.y}`}
                      fill="none"
                      stroke={primaryColor}
                      strokeWidth={1.6}
                      strokeDasharray="4 4"
                    />
                  );
                })}
                {note.shapes.map((shape, idx) => {
                  const anchor = shapeAnchor(shape);
                  const strokeWidth = selected ? 3 : 2.3;
                  return (
                    <g key={idx}>
                      {shape.kind === 'rect' && (
                        <rect
                          x={shape.frame.x}
                          y={shape.frame.y}
                          width={shape.frame.width}
                          height={shape.frame.height}
                          rx={6}
                          fill="none"
                          stroke={shape.color}
                          strokeWidth={strokeWidth}
                        />
                      )}
                      {shape.kind === 'arrow' && (
                        <>
                          <line
                            x1={shape.from.x}
                            y1={shape.from.y}
                            x2={shape.to.x}
                            y2={shape.to.y}
                            stroke={shape.color}
                            strokeWidth={strokeWidth}
                            strokeLinecap="round"
                          />
                          <polyline
                            points={arrowHeadPoints(shape.from, shape.to)}
                            fill="none"
                            stroke={shape.color}
                            strokeWidth={strokeWidth}
                            strokeLinecap="round"
                            strokeLinejoin="round"
                          />
                        </>
                      )}
                      {shape.kind === 'freehand' && (
                        <polyline
                          points={polylinePoints(shape.points)}
                          fill="none"
                          stroke={shape.color}
                          strokeWidth={strokeWidth}
                          strokeLinecap="round"
                          strokeLinejoin="round"
                        />
                      )}
                      {shape.kind === 'text' && (
                        <g />
                      )}
                      {anchor && shape.kind !== 'text' && (
                        <g>
                          <circle
                            cx={anchor.x}
                            cy={anchor.y}
                            r={10.5}
                            fill={shape.color}
                            stroke="#ffffff"
                            strokeWidth={1.8}
                          />
                          <text
                            x={anchor.x}
                            y={anchor.y + 3.6}
                            textAnchor="middle"
                            fill="#ffffff"
                            fontSize={11}
                            fontWeight={700}
                            fontFamily="-apple-system, BlinkMacSystemFont, sans-serif"
                          >
                            {note.number}
                          </text>
                        </g>
                      )}
                    </g>
                  );
                })}
              </g>
            );
          })}

          {/* Live drag preview */}
          {drag?.kind === 'rect' && (
            <rect
              x={Math.min(drag.start.x, drag.current.x)}
              y={Math.min(drag.start.y, drag.current.y)}
              width={Math.abs(drag.current.x - drag.start.x)}
              height={Math.abs(drag.current.y - drag.start.y)}
              rx={6}
              fill="none"
              stroke={color}
              strokeWidth={2.4}
            />
          )}
          {drag?.kind === 'arrow' && (
            <g>
              <line
                x1={drag.start.x}
                y1={drag.start.y}
                x2={drag.current.x}
                y2={drag.current.y}
                stroke={color}
                strokeWidth={2.4}
                strokeLinecap="round"
              />
              <polyline
                points={arrowHeadPoints(drag.start, drag.current)}
                fill="none"
                stroke={color}
                strokeWidth={2.4}
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </g>
          )}
          {drag?.kind === 'freehand' && (
            <polyline
              points={polylinePoints(drag.points)}
              fill="none"
              stroke={color}
              strokeWidth={2.4}
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          )}
        </svg>

        {/* Live Text Callout pills for Aa annotations */}
        {notes.flatMap((note) =>
          note.shapes
            .map((shape, idx) => ({ shape, idx }))
            .filter((item): item is { shape: Extract<ReviewShape, { kind: 'text' }>; idx: number } => item.shape.kind === 'text')
            .map(({ shape, idx }) => {
              const selected = note.id === selectedNoteId || note.id === editingNoteId;
              const display = (shape.text || note.text).trim();
              const leftPx = Math.max(8, Math.min(screenRect.width - 150, (shape.at.x / uprightPoints.width) * screenRect.width));
              const topPx = Math.max(8, Math.min(screenRect.height - 34, (shape.at.y / uprightPoints.height) * screenRect.height));
              return (
                <button
                  key={`${note.id}-txt-${idx}`}
                  disabled={submitting}
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onSelectNote(note.id, e.detail >= 2 || selectedNoteId === note.id);
                  }}
                  style={{
                    left: `${leftPx}px`,
                    top: `${topPx}px`,
                    borderColor: shape.color,
                    borderWidth: selected ? '2px' : '1.5px',
                  }}
                  className="absolute max-w-[190px] px-2.5 py-1 pl-3.5 rounded-lg bg-[#14161ce0] text-left shadow-md backdrop-blur-md cursor-pointer"
                >
                  <span
                    className="absolute -left-2.5 -top-2.5 grid place-items-center w-[19px] h-[19px] rounded-full text-[10px] font-bold text-white border-[1.5px] border-white shadow"
                    style={{ backgroundColor: shape.color }}
                  >
                    {note.number}
                  </span>
                  <span className={`block text-[11.5px] leading-snug break-words ${display ? 'font-semibold text-white' : 'text-white/55 italic'}`}>
                    {display || 'Text note…'}
                  </span>
                </button>
              );
            }),
        )}

        {/* Hover element chip */}
        {!drag && snapToElements && hovered && (
          <div
            className="absolute px-1.5 py-0.5 rounded bg-[#0a84ff] text-white font-mono text-[10px] leading-tight pointer-events-none shadow"
            style={{
              left: `${Math.max(4, Math.min(screenRect.width - 140, (hovered.frame.x / uprightPoints.width) * screenRect.width))}px`,
              top: `${Math.max(4, (hovered.frame.y / uprightPoints.height) * screenRect.height - 20)}px`,
            }}
          >
            {elementChipTitle(hovered)}
          </div>
        )}
      </div>

      {/* Top overlay: pending agent request banner + Markup floating toolbar */}
      <div className="absolute top-3 inset-x-2 sm:inset-x-4 flex flex-col items-center gap-2 pointer-events-none">
        {!editingReviewId && pendingRequest && (
          <div className="pointer-events-auto flex items-center gap-2.5 max-w-[540px] w-full px-3 py-2 rounded-2xl border border-accent/40 bg-card/90 backdrop-blur-xl shadow-lg">
            <span className="grid place-items-center w-6 h-6 rounded-full bg-gradient-to-br from-pink-500 to-purple-500 text-white flex-none">
              <Sparkle className="w-3.5 h-3.5" />
            </span>
            <div className="flex-1 min-w-0">
              <div className="text-[12px] font-semibold text-primary truncate">
                {pendingRequesterName(pendingRequest)} is waiting for your review
              </div>
              <div className="text-[11px] text-secondary line-clamp-2">
                “{pendingRequest.message}”
              </div>
            </div>
            <div className="flex items-center gap-1.5 flex-none">
              <button
                type="button"
                className="push-button text-[11px] px-2.5 py-1"
                disabled={submitting}
                onClick={onApprove}
              >
                Approve
              </button>
              {notes.length > 0 && (
                <button
                  type="button"
                  className="push-button primary text-[11px] px-2.5 py-1"
                  disabled={submitting}
                  onClick={onSend}
                >
                  {notes.length === 1 ? 'Send 1 Note' : `Send ${notes.length} Notes`}
                </button>
              )}
              <button
                type="button"
                className="grid place-items-center w-6 h-6 rounded-full text-secondary hover:text-primary hover:bg-hover"
                aria-label="Decline Review"
                disabled={submitting}
                onClick={onDecline}
              >
                <X className="w-3.5 h-3.5" />
              </button>
            </div>
          </div>
        )}

        <MacTooltipGroup disabled={submitting || showColors}>
          <div className="pointer-events-auto flex max-w-full flex-wrap items-center justify-center gap-1 sm:gap-2">
            <fieldset disabled={submitting} className="capsule flex items-center gap-0.5 p-1">
              {TOOLS.map(({ id, label, key, icon: ToolIcon }) => (
                <MacTooltip key={id} label={label} shortcut={key} side="top">
                  <button
                    type="button"
                    aria-label={label}
                    aria-pressed={tool === id}
                    className={`grid place-items-center w-[30px] h-[30px] rounded-full border-0 transition-colors ${
                      tool === id ? 'bg-accent text-white' : 'bg-transparent text-primary hover:bg-hover'
                    }`}
                    onClick={() => {
                      onToolChange(id);
                      if (addingToNoteId) onCancelAddRegion();
                    }}
                  >
                    <ToolIcon className="w-3.5 h-3.5" strokeWidth={1.9} />
                  </button>
                </MacTooltip>
              ))}
            </fieldset>

            <div className="flex flex-wrap items-center justify-center gap-1 sm:gap-2">
              <fieldset disabled={submitting} className="capsule relative flex items-center gap-0.5 p-1">
                <MacTooltip label="Annotation Color" side="top">
                  <button
                    type="button"
                    ref={colorButton}
                    aria-label="Annotation Color"
                    aria-expanded={showColors}
                    className="grid place-items-center w-[30px] h-[30px] rounded-full border-0 bg-transparent hover:bg-hover"
                    onClick={() => setShowColors((prev) => !prev)}
                  >
                    <span
                      className="w-3.5 h-3.5 rounded-full border border-white/70"
                      style={{ backgroundColor: color }}
                    />
                  </button>
                </MacTooltip>
                {showColors && (
                  <div className="absolute z-10 top-10 left-1/2 -translate-x-1/2 flex items-center gap-1.5 px-2.5 py-2 rounded-xl border border-card-border bg-card/95 backdrop-blur-xl shadow-lg">
                    {REVIEW_COLORS.map((preset) => (
                      <button
                        key={preset.hex}
                        type="button"
                        aria-label={preset.label}
                        aria-pressed={color === preset.hex}
                        className={`w-5 h-5 rounded-full border-2 ${
                          color === preset.hex ? 'border-white scale-110' : 'border-transparent'
                        }`}
                        style={{ backgroundColor: preset.hex }}
                        onClick={() => {
                          onColorChange(preset.hex);
                          setShowColors(false);
                          colorButton.current?.focus();
                        }}
                      />
                    ))}
                  </div>
                )}

                <MacTooltip label="Snap to Elements" shortcut="S" side="top">
                  <button
                    type="button"
                    aria-label="Snap to Elements"
                    aria-pressed={snapToElements}
                    className={`grid place-items-center w-[30px] h-[30px] rounded-full border-0 transition-colors ${
                      snapToElements ? 'bg-accent text-white' : 'bg-transparent text-primary hover:bg-hover'
                    }`}
                    onClick={onToggleSnap}
                  >
                    <Crosshair className="w-3.5 h-3.5" strokeWidth={1.9} />
                  </button>
                </MacTooltip>

                <MacTooltip label="Undo" shortcut="⌘Z" side="top">
                  <button
                    type="button"
                    aria-label="Undo"
                    disabled={!canUndo}
                    className="grid place-items-center w-[30px] h-[30px] rounded-full border-0 bg-transparent text-primary hover:bg-hover disabled:opacity-35"
                    onClick={onUndo}
                  >
                    <Undo2 className="w-3.5 h-3.5" strokeWidth={1.9} />
                  </button>
                </MacTooltip>

                <MacTooltip label="Delete Selected Note" shortcut="⌫" side="top">
                  <button
                    type="button"
                    aria-label="Delete Selected Note"
                    disabled={!selectedNoteId}
                    className="grid place-items-center w-[30px] h-[30px] rounded-full border-0 bg-transparent text-primary hover:text-error hover:bg-hover disabled:opacity-35"
                    onClick={() => {
                      if (selectedNoteId) onDeleteNote(selectedNoteId);
                    }}
                  >
                    <Trash2 className="w-3.5 h-3.5" strokeWidth={1.9} />
                  </button>
                </MacTooltip>
              </fieldset>

              {editingReviewId ? (
                <>
                  <MacTooltip label="Discard Edits" shortcut="Esc" side="top">
                    <button
                      type="button"
                      className="capsule px-3.5 h-[38px] text-[12px] font-medium text-primary hover:bg-hover"
                      onClick={onDone}
                    >
                      Cancel
                    </button>
                  </MacTooltip>
                  <MacTooltip label={`Save Changes to ${editingReviewId}`} side="top">
                    <button
                      type="button"
                      aria-label={`Save Changes to ${editingReviewId}`}
                      className="px-4 h-[38px] rounded-full bg-accent text-white text-[12px] font-semibold hover:brightness-110 disabled:opacity-45 transition"
                      disabled={notes.length === 0 || submitting}
                      onClick={onSend}
                    >
                      {submitting ? 'Saving…' : 'Save'}
                    </button>
                  </MacTooltip>
                </>
              ) : (
                <MacTooltip label="Exit Review Mode" shortcut="Esc" side="top">
                  <button
                    type="button"
                    className="capsule px-3.5 h-[38px] text-[12px] font-medium text-primary hover:bg-hover"
                    onClick={onDone}
                  >
                    Done
                  </button>
                </MacTooltip>
              )}
            </div>
          </div>
        </MacTooltipGroup>

        <div className="pointer-events-none px-2.5 py-0.5 rounded-full bg-black/55 text-white/90 text-[11px] backdrop-blur-md">
          <span className="inline-block w-1.5 h-1.5 rounded-full bg-amber-400 mr-1.5 align-middle" />
          Paused for review{addingToNoteId ? ' · draw another region for selected note' : ''}
        </div>
      </div>

      {/* Inline note editor card */}
      {editingNote && (
        <fieldset disabled={submitting} className="absolute right-4 bottom-4 min-w-0 w-[276px] p-2.5 rounded-2xl border border-card-border bg-card/95 backdrop-blur-xl shadow-xl flex flex-col gap-2">
          <div className="flex items-center gap-2">
            <span
              className="grid place-items-center w-5 h-5 rounded-full text-[10px] font-bold text-white flex-none"
              style={{ backgroundColor: editingNote.shapes[0]?.color ?? '#ff3b30' }}
            >
              {editingNote.number}
            </span>
            <div className="flex flex-1 rounded-lg bg-hover p-0.5">
              {KINDS.map((k) => (
                <button
                  key={k.value}
                  type="button"
                  className={`flex-1 py-0.5 rounded-md text-[11px] font-medium transition-colors ${
                    editingNote.kind === k.value ? 'bg-card text-primary shadow-xs' : 'text-secondary hover:text-primary'
                  }`}
                  onClick={() => onUpdateNote(editingNote.id, (n) => ({ ...n, kind: k.value }))}
                >
                  {k.label}
                </button>
              ))}
            </div>
          </div>

          <textarea
            ref={textAreaRef}
            readOnly={submitting}
            rows={3}
            value={editingNote.text}
            placeholder="Describe the change, bug, or question…"
            className="w-full rounded-lg border border-card-border bg-background/60 px-2 py-1.5 text-[12px] text-primary placeholder:text-tertiary resize-none focus:outline-none focus:border-accent"
            onChange={(e) => {
              const value = e.target.value;
              onUpdateNote(editingNote.id, (n) => ({ ...n, text: value }));
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                onCloseEditor();
              }
            }}
          />

          {editingNote.elements.length > 0 && (
            <div className="flex flex-wrap gap-1">
              {editingNote.elements.map((el, idx) => {
                const key = elementKey(el, idx);
                return (
                  <span
                    key={key}
                    className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-hover font-mono text-[10px] text-secondary max-w-full"
                  >
                    <span className="truncate">{elementChipTitle(el)}</span>
                    <button
                      type="button"
                      className="text-tertiary hover:text-primary"
                      onClick={() =>
                        onUpdateNote(editingNote.id, (n) => ({
                          ...n,
                          elements: n.elements.filter((item, i) => elementKey(item, i) !== key),
                        }))
                      }
                    >
                      <X className="w-2.5 h-2.5" />
                    </button>
                  </span>
                );
              })}
            </div>
          )}

          <div className="flex items-center gap-1.5 pt-0.5 relative">
            <button
              type="button"
              className="inline-flex items-center gap-1 px-1.5 py-1 rounded text-[11px] text-secondary hover:text-primary hover:bg-hover"
              onClick={() => onStartAddRegion(editingNote.id)}
            >
              <PlusSquare className="w-3 h-3" />
              Region
            </button>

            {notes.length > 1 && (
              <div className="relative">
                <button
                  type="button"
                  className="inline-flex items-center gap-1 px-1.5 py-1 rounded text-[11px] text-secondary hover:text-primary hover:bg-hover"
                  onClick={() => setShowLinkMenu((prev) => !prev)}
                >
                  <Link2 className="w-3 h-3" />
                  Link
                </button>
                {showLinkMenu && (
                  <div className="absolute bottom-7 left-0 w-44 p-1 rounded-xl border border-card-border bg-card shadow-lg z-30">
                    {notes
                      .filter((other) => other.id !== editingNote.id)
                      .map((other) => {
                        const linked = editingNote.linkedNotes.includes(other.number);
                        return (
                          <button
                            key={other.id}
                            type="button"
                            className="w-full text-left px-2 py-1 rounded text-[11px] text-primary hover:bg-hover truncate"
                            onClick={() => {
                              onUpdateNote(editingNote.id, (n) => ({
                                ...n,
                                linkedNotes: linked
                                  ? n.linkedNotes.filter((num) => num !== other.number)
                                  : [...n.linkedNotes, other.number].sort((a, b) => a - b),
                              }));
                              setShowLinkMenu(false);
                            }}
                          >
                            {linked ? '✓ ' : ''}#{other.number} {other.text || other.kind}
                          </button>
                        );
                      })}
                  </div>
                )}
              </div>
            )}

            <div className="flex-1" />

            <button
              type="button"
              title="Delete Note"
              className="grid place-items-center w-6 h-6 rounded text-secondary hover:text-error hover:bg-hover"
              onClick={() => onDeleteNote(editingNote.id)}
            >
              <Trash2 className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              className="push-button primary text-[11px] px-2.5 py-1"
              onClick={onCloseEditor}
            >
              Save
            </button>
          </div>
        </fieldset>
      )}
    </div>
  );
}
