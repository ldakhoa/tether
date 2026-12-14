import { X } from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import { changeError, changeKey, toggleNumbers } from '../lib/flowEffects.ts';
import type { ReplayChecks } from '../lib/flowChecks.ts';
import type { Change } from '../lib/flowEffects.ts';

interface Props {
  allowNumberMatching: boolean;
  initial: Change[];
  unmetIndices?: number[];
  suggestions: Change[];
  onCancel: () => void;
  onSave: (rows: Change[]) => void;
}

export function description({ list, item }: Change) {
  return [list === 'appear' ? 'Appears' : 'Disappears', item.id ? `ID: ${item.id}` : `“${item.text}”`, item.role,
    item.ignore_numbers ? 'Ignoring numbers' : '',
    item.checked === undefined ? '' : item.checked ? 'Checked' : 'Unchecked',
    item.selected === undefined ? '' : item.selected ? 'Selected' : 'Not selected'].filter(Boolean).join(' · ');
}

export function ObservedChanges({ candidates, confirmed, checked, onRemove }: {
  candidates: NonNullable<ReturnType<ReplayChecks['candidates']>>;
  confirmed?: Change[];
  checked: boolean;
  onRemove: (row?: Change) => void;
}) {
  const { included, excluded, verifyOnly } = candidates;
  const available = confirmed ?? included;
  return <div className="space-y-1.5">
    {Boolean(available.length || excluded.length) && <div className="flex max-h-28 flex-wrap items-center gap-1.5 overflow-auto py-1" role="group" aria-label="Observed changes">
      <span className="mr-1 font-medium text-primary">{verifyOnly ? 'Verify only' : confirmed ? 'Match & Verify' : 'From Match'}</span>
      {available.map(row => <span key={changeKey(row)} title={description(row)}
        className={`inline-flex min-w-0 max-w-full items-center rounded-md border pl-2 text-primary ${row.list === 'gone' ? 'border-accent/60' : 'border-transparent bg-accent/15'}`}>
        <span className="min-w-0 truncate">{description(row)}</span>
        <button type="button" aria-label={`Exclude ${description(row)}`} className="shrink-0 rounded-md p-1.5 hover:bg-hover" onClick={() => onRemove(row)}>
          <X className="size-3" aria-hidden />
        </button>
      </span>)}
      {excluded.length > 0 && <button type="button" className="push-button" onClick={() => onRemove()}>Restore ({excluded.length})</button>}
    </div>}
    {available.length > 0 ? <p>{confirmed ? 'Optional in Preview YAML. Editing clears Verify.' : verifyOnly
      ? 'Match couldn’t read this press. Verify again to refresh these changes.'
      : 'Remove changes that may vary. Verify again to see which ones repeat.'}</p>
      : <p>{verifyOnly && 'Match couldn’t compare the screens. '}{checked ? 'No additional changes to include.' : 'No check follows this press.'}</p>}
  </div>;
}

export function ExpectedChanges({ allowNumberMatching, initial, unmetIndices, suggestions, onCancel, onSave }: Props) {
  const [rows, setRows] = useState(initial);
  const [unmet] = useState(() => new Set(initial.filter((_, index) => unmetIndices?.includes(index)).map(changeKey)));
  const listRef = useRef<HTMLUListElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const restore = useRef<{ index: number; toggle: boolean } | null>(null);
  useLayoutEffect(() => {
    const target = restore.current;
    if (!target) return;
    restore.current = null;
    const row = listRef.current?.children.item(Math.min(target.index, rows.length - 1));
    if (!(row instanceof HTMLElement)) nameRef.current?.focus();
    else if (target.toggle) row.querySelector('button')?.focus();
    else row.focus();
  }, [rows]);
  useLayoutEffect(() => {
    const container = listRef.current;
    const first = container?.querySelector('[data-unmet]');
    if (container && first) container.scrollTop = first.getBoundingClientRect().top - container.getBoundingClientRect().top;
  }, []);
  const [list, setList] = useState<Change['list']>('appear');
  const [byLabel, setByLabel] = useState(false);
  const [name, setName] = useState('');
  const [role, setRole] = useState('');
  const [checked, setChecked] = useState('');
  const [selected, setSelected] = useState('');
  const available = suggestions.filter(change => !changeError(rows, change));
  const change: Change = { list, item: {
    ...(byLabel ? { text: name } : { id: name.trim() }),
    ...(role.trim() && { role: role.trim() }),
    ...(checked && { checked: checked === 'true' }),
    ...(selected && { selected: selected === 'true' }),
  } };
  const error = changeError(rows, change);
  return <>
    <p>All checks must hold on the same screen after the press. If they already hold before it, the flow stops without pressing.</p>
    {unmet.size > 0 && <p role="status">{rows.some(row => unmet.has(changeKey(row))) ? 'Review the checks marked “Not met” before changing them.' : 'Verify again to test your edits.'}</p>}
    {rows.length > 0 && <ul ref={listRef} className="max-h-36 space-y-1 overflow-auto" aria-label="Expected changes">
      {rows.map((row, index) => {
        const alternative = allowNumberMatching && toggleNumbers(row);
        const others = () => rows.filter((_, position) => index !== position);
        const conflict = alternative && changeError(others(), alternative);
        const missed = unmet.size > 0 && unmet.has(changeKey(row));
        return <li key={JSON.stringify(row)} tabIndex={allowNumberMatching ? -1 : undefined} data-unmet={missed || undefined} className="flex items-center gap-2 text-primary">
          <span className="min-w-0 flex-1 break-all">
            {missed && <strong className="text-error">Not met · </strong>}{description(row)}
          </span>
          {alternative && <button type="button" className="push-button" disabled={Boolean(conflict)}
            title={conflict || (row.item.ignore_numbers ? 'Match the full label exactly' : 'Only the numbers in this label may vary')}
            onClick={() => {
              restore.current = { index, toggle: true };
              setRows(rows.map(current => current === row ? alternative : current));
            }}>
            {row.item.ignore_numbers ? 'Match Exactly' : 'Ignore Numbers'}
          </button>}
          <button type="button" className="push-button" aria-label={`Remove ${description(row)}`}
            onClick={() => {
              if (allowNumberMatching) restore.current = { index, toggle: false };
              setRows(others());
            }}>Remove</button>
        </li>;
      })}
    </ul>}
    {available.length > 0 && <div className="space-y-1 border-t border-separator pt-2">
      <p>Suggested from observed changes. Add only checks you expect to pass every time.</p>
      <ul className="max-h-32 space-y-1 overflow-auto" aria-label="Suggested changes">
        {available.map(row => <li key={JSON.stringify(row)} className="flex items-center gap-2">
          <span className="min-w-0 flex-1 break-all">{description(row)}</span>
          <button type="button" className="push-button" aria-label={`Add ${description(row)}`} onClick={() => setRows([...rows, row])}>Add</button>
        </li>)}
      </ul>
    </div>}
    <form className="space-y-2 border-t border-separator pt-3" onSubmit={event => {
      event.preventDefault();
      if (error) return;
      setRows([...rows, change]);
      setName(''); setRole(''); setChecked(''); setSelected('');
    }}>
      <div className="flex flex-wrap gap-2">
        <select className="mac-input" aria-label="Expected result" value={list} onChange={event => setList(event.target.value === 'gone' ? 'gone' : 'appear')}>
          <option value="appear">Appears</option><option value="gone">Disappears</option>
        </select>
        <select className="mac-input" aria-label="Match by" value={byLabel ? 'text' : 'id'} onChange={event => setByLabel(event.target.value === 'text')}>
          <option value="id">ID</option><option value="text">Exact label</option>
        </select>
        <input ref={nameRef} className="mac-input min-w-28 flex-1" aria-label="Expected identifier or label" autoComplete="off" maxLength={160}
          value={name} onChange={event => setName(event.target.value)} placeholder={byLabel ? 'Exact label' : 'Identifier'} />
      </div>
      <div className="flex flex-wrap gap-2">
        <input className="mac-input min-w-24 flex-1" aria-label="Role" autoComplete="off" maxLength={60}
          placeholder="Role (optional)" value={role} onChange={event => setRole(event.target.value)} />
        <select className="mac-input" aria-label="Checked state" value={checked} onChange={event => setChecked(event.target.value)}>
          <option value="">Any check state</option><option value="true">Checked</option><option value="false">Unchecked</option>
        </select>
        <select className="mac-input" aria-label="Selection state" value={selected} onChange={event => setSelected(event.target.value)}>
          <option value="">Any selection</option><option value="true">Selected</option><option value="false">Not selected</option>
        </select>
        <button className="push-button" disabled={Boolean(error)}>Add Check</button>
      </div>
      {name && error && <p role="status" className="text-error">{error}</p>}
    </form>
    <div className="flex items-center justify-end gap-2">
      {name && <span className="mr-auto">Add the check or clear the name.</span>}
      <button type="button" className="push-button" onClick={onCancel}>Cancel</button>
      <button type="button" className="push-button primary" disabled={Boolean(name)} onClick={() => onSave(rows)}>Done</button>
    </div>
  </>;
}
