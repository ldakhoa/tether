import { X } from 'lucide-react';
import { useState } from 'react';
import { labelAt, labelKey, picturePoint, timeOrDate } from '../lib/flowLabels.ts';
import type { TapResult } from '../lib/flowLabels.ts';
import type { StepPicture } from '../lib/flowPictures.ts';
import { MacSegmentedControl } from '../ui/MacControls.tsx';
import { StepImage } from './FlowPictures.tsx';

interface Props {
  before?: StepPicture;
  result: TapResult;
  initial?: string;
  allowNew: boolean;
  remaining: number;
  onSave: (labels: string[]) => boolean;
  onCancel: () => void;
}

export function ExpectedLabels({ labels, onSelect, onRemove }: {
  labels: string[]; onSelect: (label: string) => void; onRemove: (label: string) => void;
}) {
  return <div className="flex max-h-28 min-w-0 flex-wrap items-center gap-1.5 overflow-auto py-1" role="group" aria-label="Expected labels">
    <span className="mr-1 font-medium text-primary">Expected</span>
    {labels.map(label => <span key={label} className="inline-flex min-w-0 max-w-full items-center rounded-md bg-accent/12 text-primary">
      <button type="button" title={label} className="min-w-0 truncate py-0.5 pl-2 hover:underline" onClick={() => onSelect(label)}>{label}</button>
      <button type="button" aria-label={`Remove ${label}`} className="shrink-0 rounded-md p-1.5 hover:bg-hover" onClick={() => onRemove(label)}>
        <X className="size-3" aria-hidden />
      </button>
    </span>)}
  </div>;
}

export function AfterTap({ before, result, initial, allowNew, remaining, onSave, onCancel }: Props) {
  const { picture, labels, checks } = result;
  const [screen, setScreen] = useState<'before' | 'after'>('after');
  const [index, setIndex] = useState(() => labels.findIndex(item => item.label === initial));
  const [expected, setExpected] = useState(() => checks.map(check => check.visible.label));
  const [notice, setNotice] = useState('');
  const selected = labels[index];
  const added = selected && expected.some(label => labelKey(label) === labelKey(selected.label));
  const room = remaining + checks.length - expected.length;
  const duplicate = selected && labels.some(item => item !== selected && labelKey(item.label) === labelKey(selected.label));
  const active = allowNew && picture && screen === 'after';

  function select(position: number) {
    setIndex(position);
    setScreen('after');
    setNotice(position < 0 ? 'No selectable label here. Choose an outlined control or use the list.' : '');
  }

  function save() {
    if (!onSave(expected)) setNotice('The draft changed. Go back and review the tap again.');
  }

  return <>
    {allowNew && picture ? <>
      <p>Select a label on the recorded screen or in the list. Each label you add becomes a separate visibility check immediately after the tap. Don’t add private information.</p>
      {before && <MacSegmentedControl ariaLabel="Recorded screen" value={screen} onChange={setScreen}
        options={[{ value: 'before', label: 'Before Tap' }, { value: 'after', label: 'After Tap' }]} />}
      {screen === 'before' && before ? <StepImage frame={before} /> : <>
        <button type="button" tabIndex={-1} className="block w-full cursor-crosshair rounded-lg bg-control" aria-label="Pick a label on the recorded screen"
          onClick={event => {
            const canvas = event.currentTarget.querySelector('canvas');
            if (!canvas) return;
            const point = picturePoint(picture, canvas.getBoundingClientRect(), event.clientX, event.clientY);
            select(labelAt(labels, ...point));
          }}>
          <StepImage frame={{ picture }} highlights={{ available: labels.map(item => item.frame),
            expected: labels.filter(item => expected.includes(item.label)).map(item => item.frame), selected: selected?.frame }} />
        </button>
        {labels.length ? <div className="flex items-center gap-2">
          <select className="mac-input min-w-0 flex-1" aria-label="Visible label" value={index} onChange={event => select(Number(event.target.value))}>
            <option value={-1} disabled>Choose a label…</option>
            {labels.map((item, position) => <option key={position} value={position}>{item.label}</option>)}
          </select>
          <button type="button" className="push-button" disabled={!selected || added || room <= 0}
            onClick={() => { setExpected([...expected, selected.label]); setNotice(''); }}>{added ? 'Added' : 'Add Check'}</button>
        </div> : <p>No selectable labels on this screen. You can still add a check by ID in Review.</p>}
        {selected && <div className="min-w-0" role="status">
          <p className="break-words text-primary">Whole label: “{selected.label}”</p>
          {selected.previous && <p>This label was visible before the tap. Its presence won’t prove the tap worked.</p>}
          {selected.previous === undefined && <p>No earlier picture to tell whether this label was already visible.</p>}
          {timeOrDate(selected.label) && <p>This looks like a time or date. The check may fail on another run.</p>}
          {duplicate && <p>Several controls share this label. Any one of them can satisfy the check.</p>}
        </div>}
        {room <= 0 && <p role="status">The flow is full. Remove a step or a check before adding another.</p>}
      </>}
    </> : <p>{picture ? 'Picking new labels is off after private or refused input, or if screen access is lost.'
      : 'The picture has expired.'} You can still remove checks.</p>}
    {expected.length > 0 && <ExpectedLabels labels={expected}
      onSelect={label => select(labels.findIndex(item => item.label === label))}
      onRemove={label => { setExpected(expected.filter(item => item !== label)); setNotice(''); }} />}
    {notice && <p role="status">{notice}</p>}
    <div className="flex flex-wrap items-center justify-end gap-2">
      {active && selected && !added && <span className="mr-auto">Only added checks will be saved.</span>}
      <button type="button" className="push-button" onClick={onCancel}>Cancel</button>
      <button type="button" className="push-button primary" onClick={save}>Done</button>
    </div>
  </>;
}
