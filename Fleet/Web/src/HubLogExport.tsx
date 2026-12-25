import { useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { levels } from './hubCondition.ts';
import { matchingLines, maxLogBytes, parseLogExport, type LogExport } from './hubLogExport.ts';

export function HubLogExport() {
  const [data, show] = useState<LogExport | 'reading' | 'invalid' | 'unreadable' | 'large'>();
  const [search, find] = useState('');
  const [level, filter] = useState('');
  const request = useRef(0);
  const picker = useRef<HTMLInputElement>(null);
  const open = useRef<HTMLButtonElement>(null);

  async function load(file?: File) {
    const current = ++request.current;
    find('');
    filter('');
    if (!file) { show(undefined); open.current?.focus(); return; }
    if (file.size > maxLogBytes) { show('large'); return; }
    show('reading');
    try {
      const text = await file.text();
      if (current === request.current) show(parseLogExport(text) ?? 'invalid');
    } catch {
      if (current === request.current) show('unreadable');
    }
  }

  const rows = typeof data === 'object' ? matchingLines(data.lines, level, search) : [];
  return <section className="grid min-w-0 gap-2" aria-label="Exported hub log">
    <p className="detail">Read the file here without uploading it. Closing this section clears the log.</p>
    <div className="flex flex-wrap items-center gap-2">
      <Button ref={open} variant="outline" onClick={() => picker.current?.click()}>Open log file</Button>
      <input hidden ref={picker} type="file" accept=".json,application/json" aria-label="Log file" onChange={event => {
        const file = event.target.files?.[0];
        event.target.value = '';
        if (file) void load(file);
      }} />
      {data && <Button variant="outline" onClick={() => void load()}>Clear log</Button>}
    </div>
    {data === 'reading' && <p role="status">Reading log…</p>}
    {data === 'large' && <p role="alert">Choose a log export up to 2 MB.</p>}
    {data === 'invalid' && <p role="alert">Choose the JSON output of the hub log command above.</p>}
    {data === 'unreadable' && <p role="alert">Cannot read this file. Check access and open it again.</p>}
    {typeof data === 'object' && <>
      <p className="detail">{data.earlier} earlier lines omitted · {data.keptHere} private lines kept on the hub</p>
      {data.lines.length === 0 ? <p role="status">No lines in this export.</p> : <>
        <div className="flex flex-wrap gap-2">
          <label className="min-w-0 grow">Search log<Input type="search" value={search} onChange={event => find(event.target.value)} /></label>
          <label>Show level<NativeSelect value={level} onChange={event => filter(event.target.value)}>
            <option value="">All levels</option>
            {levels.map(value => <option key={value}>{value}</option>)}
          </NativeSelect></label>
        </div>
        <p role="status">{rows.length ? rows.length + ' of ' + data.lines.length + ' lines' : 'No matching lines.'}</p>
        {rows.length > 0 && <ol aria-label="Log lines" tabIndex={0} className="grid max-h-80 min-w-0 gap-2 overflow-y-auto">
          {rows.map((line, i) => <li key={i} className="border-t border-separator pt-2 wrap-anywhere">
            <div className="detail">{new Date(line.at * 1000).toLocaleString()} · {line.level}</div>
            <code className="whitespace-pre-wrap">{line.text}</code>
          </li>)}
        </ol>}
      </>}
    </>}
  </section>;
}
