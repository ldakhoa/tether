// The Accessibility tab's screen-reader navigator, as on the Mac: it steps through the screen in
// the order VoiceOver (TalkBack) would read it, outlines the element on the mirrored screen, taps
// it, and reads it aloud with the browser's voice.

import { browserPreview } from '../lib/browserPreview.ts';
import {
  ArrowLeftToLine, ArrowRightToLine, ChevronLeft, ChevronRight, ChevronsDown, ChevronsUp, Info,
  Pointer, RotateCw, Type, Volume2, VolumeX,
} from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, ReactNode } from 'react';
import { keptIndex, movedIndex, parseReadingOrder, readingKey } from '../lib/readingOrder.ts';
import type { ReadingMove, ReadingOrder as Order } from '../lib/readingOrder.ts';
import { errorMessage } from '../types.ts';
import type { CallTool, ElementHighlight, Point, Size } from '../types.ts';
import { MacTooltip } from '../ui/MacTooltip.tsx';

/** How long to wait after Activate before reading the screen again. */
const SETTLE_MS = 900;

interface ReadingOrderProps {
  /** Whether the tab shows the navigator; it keeps its place while it does not. */
  active: boolean;
  reader: string;
  callTool: CallTool;
  /** Taps a point of the element tree's screen; false when the screen takes no touch now. */
  onTap: (point: Point, treeScreen: Size) => boolean;
  onHighlightChange: (highlight: ElementHighlight | null) => void;
}

const CONTROLS: ReadonlyArray<{ move: ReadingMove; title: string; key: string; Icon: typeof ChevronLeft }> = [
  { move: 'first', title: 'First Element', key: 'Home', Icon: ArrowLeftToLine },
  { move: 'previousHeading', title: 'Previous Heading', key: '↑', Icon: ChevronsUp },
  { move: 'previous', title: 'Previous Element', key: '←', Icon: ChevronLeft },
  { move: 'next', title: 'Next Element', key: '→', Icon: ChevronRight },
  { move: 'nextHeading', title: 'Next Heading', key: '↓', Icon: ChevronsDown },
  { move: 'last', title: 'Last Element', key: 'End', Icon: ArrowRightToLine },
];

const canSpeak = () => typeof window !== 'undefined' && 'speechSynthesis' in window;

export function ReadingOrder({ active, reader, callTool, onTap, onHighlightChange }: ReadingOrderProps) {
  const [order, setOrder] = useState<Order | null>(null);
  const [index, setIndex] = useState<number | null>(null);
  const [reading, setReading] = useState(false);
  const [speaks, setSpeaks] = useState(false);
  const [error, setError] = useState('');
  const container = useRef<HTMLDivElement>(null);
  const currentRow = useRef<HTMLButtonElement>(null);
  const at = useRef<{ order: Order | null; index: number | null }>({ order: null, index: null });
  at.current = { order, index };
  const speaksRef = useRef(speaks);
  speaksRef.current = speaks && active;
  const alive = useRef(true);
  const current = order && index !== null ? order.stops[index] ?? null : null;

  const say = useCallback((text: string) => {
    if (!speaksRef.current || !canSpeak()) return;
    window.speechSynthesis.cancel();
    window.speechSynthesis.speak(new SpeechSynthesisUtterance(text));
  }, []);

  const move = useCallback((to: number | null, order: Order | null = at.current.order) => {
    setIndex(to);
    const stop = order && to !== null ? order.stops[to] : null;
    if (stop) say(stop.announcement);
  }, [say]);

  const refresh = useCallback(async () => {
    setReading(true);
    try {
      const previous = at.current.order && at.current.index !== null ? at.current.order.stops[at.current.index] ?? null : null;
      const next = parseReadingOrder(await callTool('describe_ui', { reading_order: true, format: 'json' }));
      if (!alive.current) return;
      const kept = keptIndex(next.stops, previous);
      setOrder(next);
      setError('');
      if (kept.same) setIndex(kept.index);
      else move(kept.index, next);
    } catch (failure) {
      if (!alive.current || (failure instanceof Error && failure.name === 'StaleReply')) return;
      setError(errorMessage(failure));
    } finally {
      if (alive.current) setReading(false);
    }
  }, [callTool, move]);

  const activate = useCallback(async () => {
    const { order, index } = at.current;
    const stop = order && index !== null ? order.stops[index] : null;
    if (!order || !stop) return;
    if (!onTap(stop.activationPoint, order.screen)) {
      setError('The screen takes no touch right now.');
      return;
    }
    setError('');
    await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
    if (alive.current) await refresh();
  }, [onTap, refresh]);

  // Read the screen the first time the navigator is shown, and take the keys.
  const read = useRef(false);
  useEffect(() => {
    if (!active) return;
    container.current?.focus({ preventScroll: true });
    if (read.current) return;
    read.current = true;
    void refresh();
  }, [active, refresh]);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      if (canSpeak()) window.speechSynthesis.cancel();
    };
  }, []);

  useEffect(() => {
    if (!active && canSpeak()) window.speechSynthesis.cancel();
  }, [active]);

  useEffect(() => {
    if (!active) return undefined;
    onHighlightChange(current && order ? { frame: current.frame, treeScreen: order.screen, isHover: false } : null);
    return () => onHighlightChange(null);
  }, [active, current, onHighlightChange, order]);

  useEffect(() => {
    currentRow.current?.scrollIntoView({ block: 'nearest' });
  }, [index]);

  function toggleSpeech() {
    const next = !speaks;
    setSpeaks(next);
    speaksRef.current = next;
    if (!next) window.speechSynthesis.cancel();
    else if (current) say(current.announcement);
  }

  function onKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    const action = readingKey(event);
    if (!action) return;
    // Return and Space on a button of the navigator's own press that button.
    const button = (event.target as HTMLElement).closest('button');
    if (action === 'activate' && button && !button.hasAttribute('data-stop')) return;
    event.preventDefault();
    event.stopPropagation();
    if (action === 'activate') {
      if (!event.repeat) void activate();
    } else if (action === 'refresh') {
      if (!event.repeat) void refresh();
    } else {
      move(movedIndex(order?.stops ?? [], index, action));
    }
  }

  const empty = !order || order.stops.length === 0;

  return (
    <div
      ref={container}
      id="reading-order"
      className="flex flex-col gap-3 outline-none"
      tabIndex={0}
      aria-label={`${reader} navigator`}
      hidden={!active}
      onKeyDown={onKeyDown}
    >
      <p className="flex items-start gap-1.5 px-1 text-[11px] leading-relaxed text-secondary">
        <Info className="w-3.5 h-3.5 flex-none mt-px" strokeWidth={1.8} aria-hidden />
        {browserPreview
          ? 'Follows the visible elements in browser order. A native screen reader may use a different order.'
          : <>Reproduces {reader} from the accessibility tree. An app that sets its own reading order may be read differently.</>}
      </p>

      {error && (
        <p className="px-2.5 py-1.5 rounded-[8px] bg-error/12 border border-error/25 text-[11.5px] text-error break-words" role="alert">
          {error}
        </p>
      )}

      <section className="flex flex-col gap-1.5" aria-label="Now reading">
        <h3 className="px-1 text-[11px] font-semibold text-secondary">
          {index === null || !order ? 'Now Reading' : `Now Reading · ${index + 1} of ${order.stops.length}`}
        </h3>
        <div className="mac-card px-2.5 divide-y divide-separator">
          {current ? (
            <>
              <p id="reading-announcement" className="py-2.5 text-[12.5px] font-medium text-primary break-words select-text">
                {current.announcement}
              </p>
              {current.label && <Detail title="Label">{current.label}</Detail>}
              {current.value && <Detail title="Value">{current.value}</Detail>}
              {current.traits.length > 0 && <Detail title="Traits">{current.traits.join(', ')}</Detail>}
              {current.hint && <Detail title="Hint">{current.hint}</Detail>}
            </>
          ) : (
            <p className="min-h-[44px] flex items-center text-[12px] text-secondary">
              {reading ? 'Reading the screen…' : `Nothing on screen for ${reader} to read.`}
            </p>
          )}
        </div>
      </section>

      <section className="mac-card px-2.5 divide-y divide-separator" aria-label="Navigation">
        <div className="flex items-center min-h-[40px]">
          {CONTROLS.map(({ move: step, title, key, Icon }) => (
            <MacTooltip key={step} label={`${title} (${key})`}>
              <button
                type="button"
                className="grid flex-1 place-items-center h-8 rounded-[6px] text-primary hover:bg-hover disabled:opacity-35 transition-colors"
                aria-label={title}
                disabled={empty}
                onClick={() => move(movedIndex(order?.stops ?? [], index, step))}
              >
                <Icon className="w-4 h-4" strokeWidth={1.9} aria-hidden />
              </button>
            </MacTooltip>
          ))}
        </div>
        <div className="flex items-center gap-1 min-h-[44px]">
          <MacTooltip label={`Tap the element’s centre, as ${reader}’s double tap does (Return)`}>
            <button type="button" className="push-button" disabled={!current} onClick={() => void activate()}>
              <Pointer className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />
              Activate
            </button>
          </MacTooltip>
          <span className="flex-1" />
          {canSpeak() && (
            <MacTooltip label="Read each announcement aloud with this browser’s voice">
              <button
                type="button"
                className={`grid place-items-center w-7 h-7 rounded-[6px] transition-colors ${speaks ? 'bg-selection text-accent-text' : 'text-primary hover:bg-hover'}`}
                aria-label="Speak"
                aria-pressed={speaks}
                onClick={toggleSpeech}
              >
                {speaks
                  ? <Volume2 className="w-4 h-4" strokeWidth={1.8} aria-hidden />
                  : <VolumeX className="w-4 h-4" strokeWidth={1.8} aria-hidden />}
              </button>
            </MacTooltip>
          )}
          <MacTooltip label="Read the screen again (R)">
            <button
              type="button"
              className="grid place-items-center w-7 h-7 rounded-[6px] text-primary hover:bg-hover disabled:opacity-35 transition-colors"
              aria-label="Refresh"
              disabled={reading}
              onClick={() => void refresh()}
            >
              <RotateCw className={`w-4 h-4 ${reading ? 'animate-spin' : ''}`} strokeWidth={1.8} aria-hidden />
            </button>
          </MacTooltip>
        </div>
      </section>

      {order && order.stops.length > 0 && (
        <section className="flex flex-col gap-1.5" aria-label="Reading Order">
          <h3 className="px-1 text-[11px] font-semibold text-secondary">Reading Order</h3>
          <ol className="mac-card m-0 p-1 list-none">
            {order.stops.map((stop, row) => (
              <li key={row}>
                <button
                  ref={row === index ? currentRow : undefined}
                  type="button"
                  data-stop
                  aria-current={row === index ? 'true' : undefined}
                  className={`flex items-baseline gap-2 w-full px-1.5 py-1.5 rounded-[8px] border-0 text-left transition-colors ${row === index ? 'bg-selection' : 'bg-transparent hover:bg-hover'}`}
                  onClick={() => move(row)}
                >
                  <span className="w-[22px] flex-none text-right text-[10.5px] tabular-nums text-secondary">{row + 1}</span>
                  <span className="grid w-3 flex-none place-items-center self-center text-secondary" aria-hidden>
                    {stop.heading
                      ? <Type className="w-3 h-3" strokeWidth={2} />
                      : <span className="w-1 h-1 rounded-full bg-current" />}
                  </span>
                  <span className="min-w-0 truncate text-[12px] text-primary">
                    {stop.announcement}
                    {stop.heading && <span className="visually-hidden"> (heading)</span>}
                  </span>
                </button>
              </li>
            ))}
          </ol>
          {order.omitted > 0 && <p className="px-1 text-[11px] text-secondary">{order.omitted} more elements are not shown.</p>}
        </section>
      )}
    </div>
  );
}

function Detail({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="flex items-baseline gap-2 py-1.5 text-[11.5px]">
      <span className="w-11 flex-none text-secondary">{title}</span>
      <span className="min-w-0 break-words text-primary select-text">{children}</span>
    </div>
  );
}
