import { useMemo, useState } from 'react';
import { processOptions, validProcess } from '../lib/logProcess.ts';
import type { LogEntry } from '../lib/tools.ts';
import { MacSelect } from '../ui/MacSelect.tsx';

interface LogProcessProps {
  build: string | null;
  selected: string | null;
  lines: LogEntry[];
  onSelect: (name: string | null) => void;
}

export function LogProcess({ build, selected, lines, onSelect }: LogProcessProps) {
  const [draft, setDraft] = useState<string | null>(null);
  const options = useMemo(() => processOptions(build, selected, lines), [build, selected, lines]);
  if (draft !== null) {
    return (
      <form className="flex flex-none items-center gap-1.5" onSubmit={(event) => {
        event.preventDefault();
        if (!validProcess(draft.trim())) return;
        onSelect(draft.trim());
        setDraft(null);
      }}>
        <input aria-label="Exact process name" autoFocus autoComplete="off" spellCheck={false}
          className="flex-1 min-w-0 rounded-[7px] h-[26px] px-2 text-[12px] bg-input-bg border border-input-border focus:border-accent"
          placeholder="Exact process name" maxLength={255} value={draft} onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => { if (event.key === 'Escape') setDraft(null); }} />
        <button className="push-button" type="button" onClick={() => setDraft(null)}>Cancel</button>
        <button className="push-button primary" type="submit" disabled={!validProcess(draft.trim())}>Apply</button>
      </form>
    );
  }
  return (
    <div className="flex flex-none items-center justify-between gap-2 pl-1 text-[11px] text-secondary">
      <span>Process</span>
      <MacSelect id="logs-process" variant="popup" ariaLabel="Log process" className="!shrink"
        value={selected ? `name:${selected}` : 'all'} options={options}
        onValueChange={(value) => {
          if (value === 'other') setDraft(selected ?? '');
          else onSelect(value === 'all' ? null : value.slice(5));
        }} />
    </div>
  );
}
