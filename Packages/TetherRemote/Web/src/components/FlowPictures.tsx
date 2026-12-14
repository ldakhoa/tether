import { Slider } from '@base-ui/react/slider';
import { useLayoutEffect, useRef, useState } from 'react';
import type { Action, FlowCapture, ReplayStep } from '../lib/flowCapture.ts';
import type { Mismatch, StepPicture } from '../lib/flowPictures.ts';
import { tapReasons } from '../lib/flowTaps.ts';
import type { Rect } from '../types.ts';

export function actionName(step: ReplayStep) {
  if (typeof step === 'string') return step === 'ime_action' ? 'Keyboard action' : step;
  return Object.keys(step).find(key => key !== 'viewport' && key !== 'expect')?.replaceAll('_', ' ');
}

export function stepTitle(step: Action) {
  const target = (value: [number, number] | { id: string }) => Array.isArray(value)
    ? `${Math.round(value[0] * 100)}%, ${Math.round(value[1] * 100)}%` : value.id;
  if (step === 'back') return 'Go back';
  if (step === 'settle') return 'Wait for screen';
  if (step === 'ime_action') return 'Press keyboard action';
  if ('button' in step) return `Press ${step.button.replaceAll('_', ' ')}`;
  if ('rotate' in step) return `Rotate · ${step.rotate.replaceAll('_', ' ')}`;
  if ('fold' in step) return `Fold · ${step.fold.replaceAll('_', ' ')}`;
  if ('type' in step) return `${step.type.clear ? 'Replace text' : 'Type text'} · ${step.type.secret}`;
  if ('tap' in step) return `Tap · ${target(step.tap)}`;
  if ('long_press' in step) return `Hold · ${target(step.long_press.target)} · ${step.long_press.duration_ms} ms`;
  if ('swipe' in step) return `Swipe · ${target(step.swipe.from)} → ${target(step.swipe.to)}`;
  if ('scroll' in step) return `Scroll ${step.scroll.direction} to ${step.scroll.until.id}`;
  if ('pinch' in step) return `Pinch · ${target(step.pinch.target)} · ${step.pinch.scale}×`;
  const selector = 'visible' in step ? step.visible : step.absent;
  return `${'visible' in step ? 'Visible' : 'Absent'} · ${'id' in selector ? selector.id : `“${selector.label}”`}`;
}

interface Highlights {
  available: Rect[];
  expected: Rect[];
  selected?: Rect;
}

export function StepImage({ frame, mismatch, highlights, small = false }: {
  frame: StepPicture; mismatch?: Mismatch; highlights?: Highlights; small?: boolean;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const { picture, from, to } = frame;
  const { width, height, status, pixels } = picture;
  useLayoutEffect(() => {
    const context = canvas.current?.getContext('2d');
    if (!context) return;
    const image = context.createImageData(width, height);
    image.data.set(pixels);
    context.putImageData(image, 0, 0);
    const box = (area: Rect, ignored: boolean) => {
      if (ignored) {
        context.fillStyle = 'rgba(150,150,150,0.45)';
        context.fillRect(area.x, area.y, area.width, area.height);
      }
      context.setLineDash(ignored ? [3, 2] : []);
      context.lineWidth = ignored ? 1 : 2;
      const inset = context.lineWidth / 2;
      context.strokeStyle = ignored ? '#b8b8b8' : '#ffcc00';
      context.strokeRect(area.x + inset, area.y + inset, area.width - inset * 2, area.height - inset * 2);
    };
    box({ x: 0, y: 0, width, height: status }, true);
    if (highlights) {
      context.setLineDash([]);
      const outline = (area: Rect, color: string, weight: number) => {
        context.strokeStyle = color;
        context.lineWidth = weight;
        context.strokeRect(area.x, area.y, area.width, area.height);
      };
      for (const area of highlights.available) outline(area, 'rgba(0,122,255,0.42)', 0.6);
      for (const area of highlights.expected) outline(area, '#30b65d', 1.25);
      if (highlights.selected) {
        outline(highlights.selected, '#fff', 3);
        outline(highlights.selected, '#007aff', 1.6);
      }
    } else if (mismatch) {
      if (mismatch.mostly) box({ x: 0, y: 0, width, height }, false);
      else {
        for (const { area } of mismatch.ignored) box(area, true);
        for (const area of mismatch.areas) box(area, false);
      }
    } else if (from) {
      context.setLineDash([]);
      context.lineCap = 'round';
      context.beginPath();
      context.moveTo(from[0] * width, from[1] * height);
      const end = to ?? from;
      context.lineTo(end[0] * width, end[1] * height);
      context.strokeStyle = '#fff';
      context.lineWidth = to ? 5 : 12;
      context.stroke();
      context.strokeStyle = '#007aff';
      context.lineWidth -= 2;
      context.stroke();
    }
  }, [width, height, status, pixels, from, to, mismatch, highlights]);
  return <canvas ref={canvas} width={width} height={height} role="img"
    aria-label={to ? 'Recorded screen with swipe' : from && !mismatch ? 'Recorded screen with touch' : 'Step screen'}
    className={highlights ? 'block h-[min(38vh,320px)] w-full object-contain'
      : `mx-auto block max-w-full rounded-sm border border-separator object-contain ${small ? 'max-h-20' : 'max-h-[min(32vh,216px)]'}`} />;
}

export function PictureDifference({ mismatch, positions, offset }: { mismatch: Mismatch; positions: readonly number[]; offset: number }) {
  const { current, recorded, areas, mostly, ignored } = mismatch;
  const sources = [...new Set(ignored.map(item => positions.indexOf(item.index) + offset + 1))];
  return <>
    <p role="alert" className="font-medium text-primary">{!current ? 'The current screen can’t be compared.' : mostly ? 'Most of the screen is different.'
      : `The screen differs in ${areas.length} ${areas.length === 1 ? 'place' : 'places'}.`} This step hasn’t run.</p>
    <div className="grid grid-cols-2 gap-3 text-center">
      <figure><figcaption className="mb-1">Recorded</figcaption><StepImage frame={recorded} mismatch={mismatch} /></figure>
      <figure><figcaption className="mb-1">Current</figcaption>{current ? <StepImage frame={{ picture: current }} mismatch={mismatch} />
        : <p>Picture unavailable or an input field may be visible. Check the device before continuing.</p>}</figure>
    </div>
    {current && <p>Yellow outlines show differences. Dashed areas aren’t compared. {mostly
      ? 'Continuing marks this step as fragile and skips its picture next time.'
      : 'Continuing ignores the highlighted areas here and on later steps with the same recorded screen.'}</p>}
    {sources.length > 0 && <p>Ignoring {ignored.length} {ignored.length === 1 ? 'area' : 'areas'} from {sources.length === 1 ? 'step' : 'steps'} {sources.join(', ')}.</p>}
  </>;
}

export const STEP_PAGE = 200;

export function StepPages({ count, index, onChange }: { count: number; index: number; onChange: (next: number) => void }) {
  if (count <= STEP_PAGE) return null;
  const page = Math.floor(index / STEP_PAGE);
  const pages = Math.ceil(count / STEP_PAGE);
  return <div className="flex items-center gap-1">
    <button type="button" className="push-button" disabled={!page} onClick={() => onChange(page * STEP_PAGE - 1)}>Previous</button>
    <select className="mac-input min-w-0 flex-1" aria-label="Step group" value={page}
      onChange={event => onChange(Number(event.target.value) * STEP_PAGE)}>
      {Array.from({ length: pages }, (_, position) => <option key={position} value={position}>
        {position * STEP_PAGE + 1}–{Math.min(count, (position + 1) * STEP_PAGE)}
      </option>)}
    </select>
    <button type="button" className="push-button" disabled={page === pages - 1} onClick={() => onChange((page + 1) * STEP_PAGE)}>Next</button>
  </div>;
}

function RangeNumber({ label, value, min, max, onChange }: {
  label: string; value: number; min: number; max: number; onChange: (next: number) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    if (input.current && input.current !== document.activeElement) input.current.value = String(value);
  }, [value]);
  return <label className="flex items-center gap-1">{label}
    <input ref={input} className="mac-input w-20" type="number" min={min} max={max} defaultValue={value}
      onChange={event => {
        const next = event.currentTarget.valueAsNumber;
        if (Number.isInteger(next) && next >= min && next <= max) onChange(next);
      }} onBlur={event => { event.currentTarget.value = String(value); }} />
  </label>;
}

export function StepRange({ steps, capture, onCancel, onApply }: {
  steps: readonly Action[]; capture: FlowCapture; onCancel: () => void;
  onApply: (start: number, end: number, choices: ReadonlyMap<number, boolean>) => void;
}) {
  const [[start, end], setRange] = useState([0, steps.length]);
  const [index, setIndex] = useState(0);
  const [choices, setChoices] = useState(new Map<number, boolean>());
  const strip = useRef<HTMLDivElement>(null);
  const focusStep = useRef(false);
  const offset = index - index % STEP_PAGE;
  const selected = capture.picture(index);
  const rotation = capture.startRotation(start, end, choices);
  const tap = capture.tapDecision(index, start, end);
  const included = choices.get(index) ?? tap?.kept;
  useLayoutEffect(() => {
    const button = strip.current?.children[index - offset] as HTMLButtonElement | undefined;
    if (focusStep.current) button?.focus({ preventScroll: true });
    focusStep.current = false;
    button?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }, [index, offset]);
  function move(first: number, last: number) {
    if (first >= last) return;
    setIndex(first !== start ? first : last - 1);
    setRange([first, last]);
  }
  function toggle() {
    if (!tap) return;
    const updated = new Map(choices);
    if (updated.has(index)) updated.delete(index);
    else updated.set(index, !tap.kept);
    setChoices(updated);
  }
  return <>
    <p>Keep steps {start + 1}–{end} of {steps.length}. Applying removes the other steps and their pictures from this draft.</p>
    {steps.length > STEP_PAGE && <div className="flex flex-wrap justify-between gap-1">
      <RangeNumber label="From" value={start + 1} min={1} max={end} onChange={next => move(next - 1, end)} />
      <RangeNumber label="Through" value={end} min={start + 1} max={steps.length} onChange={next => move(start, next)} />
    </div>}
    {rotation && <p>Replay will start in {rotation.replace('_', ' ')}.</p>}
    <Slider.Root value={[start, end]} min={0} max={steps.length} step={1} minStepsBetweenValues={1} thumbCollisionBehavior="none"
      thumbAlignment="edge" className="flex items-center" onValueChange={next => move(next[0], next[1])}>
      <Slider.Control className="mac-slider-control">
        <Slider.Track className="mac-slider-track">
          <Slider.Indicator className="mac-slider-indicator" />
          <Slider.Thumb index={0} aria-label="First step" aria-valuetext={`Step ${start + 1}`} className="mac-slider-thumb" />
          <Slider.Thumb index={1} aria-label="Last step" aria-valuetext={`Step ${end}`} className="mac-slider-thumb" />
        </Slider.Track>
      </Slider.Control>
    </Slider.Root>
    <StepPages count={steps.length} index={index} onChange={setIndex} />
    <div className="flex gap-1 overflow-x-auto py-1" ref={strip} role="group" aria-label="Recorded steps" onKeyDown={event => {
      if (event.altKey || event.metaKey || event.ctrlKey) return;
      const next = event.key === 'ArrowLeft' ? Math.max(0, index - 1) : event.key === 'ArrowRight' ? Math.min(steps.length - 1, index + 1)
        : event.key === 'Home' ? 0 : event.key === 'End' ? steps.length - 1 : undefined;
      if (next === undefined) return;
      event.preventDefault();
      focusStep.current = next !== index;
      setIndex(next);
    }}>
      {steps.slice(offset, offset + STEP_PAGE).map((step, local) => {
        const position = offset + local;
        const frame = capture.picture(position);
        const inRange = position >= start && position < end;
        const decision = capture.tapDecision(position, start, end);
        const skipped = decision && !(choices.get(position) ?? decision.kept);
        const title = !inRange ? 'Outside range' : skipped ? tapReasons[decision.reason] : frame ? stepTitle(step) : 'No picture for this step';
        return <button key={position} type="button" onClick={() => setIndex(position)} aria-pressed={index === position}
          tabIndex={position === index ? 0 : -1} title={title}
          aria-label={`Step ${position + 1}: ${actionName(step)}, ${!inRange ? 'outside range' : skipped ? 'skipped' : 'included'}`}
          className={`flex w-16 shrink-0 flex-col items-center gap-1 rounded-md border p-1 ${index === position ? 'border-accent bg-accent/10' : 'border-separator'} ${inRange && !skipped ? 'text-primary' : 'opacity-45'}`}>
          <div className="flex h-20 w-full items-center justify-center text-[10px]">{frame ? <StepImage frame={frame} small /> : actionName(step)}</div>
          <span className={skipped ? 'line-through' : ''}>{position + 1}</span>
        </button>;
      })}
    </div>
    <div className="flex justify-between gap-2">
      <button type="button" className="push-button" disabled={end - start < 2} onClick={() => move(start + 1, end)}>Drop First</button>
      <button type="button" className="push-button" disabled={end - start < 2} onClick={() => move(start, end - 1)}>Drop Last</button>
    </div>
    <p role="status" className="text-center">Step {index + 1} · {actionName(steps[index])}{!selected && ' · No picture'}</p>
    {tap && <div className="flex items-center gap-2 rounded-lg bg-control p-2">
      <span className="flex-1">{tapReasons[tap.reason]} <strong>{included ? 'Included.' : 'Skipped.'}</strong></span>
      <button type="button" className="push-button" onClick={toggle}>{included ? 'Leave Out' : 'Put Back'}</button>
    </div>}
    {selected && <div className="[&>canvas]:max-h-[clamp(80px,calc(100dvh-450px),216px)]"><StepImage frame={selected} /></div>}
    <div className="flex justify-end gap-2">
      <button type="button" className="push-button" onClick={onCancel}>Cancel</button>
      <button type="button" className="push-button primary" disabled={start === 0 && end === steps.length && !choices.size} onClick={() => onApply(start, end, choices)}>Keep Range</button>
    </div>
  </>;
}
