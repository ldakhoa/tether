import { Boxes, Box, ListChecks, ListFilter, MonitorSmartphone, Radio, Search, SlidersHorizontal, X } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Switch } from './components/ui/switch.tsx';
import { Choice, FilterPopover, FilterTabs } from './Filters.tsx';
import type { FleetView } from './dashboard.ts';
import { catalogResults, liveResults, orderResults, scopes, type Result, type Scope } from './workspaceSearch.ts';

const icons = { Device: MonitorSmartphone, Session: Radio, App: Box, Build: Boxes, Run: ListChecks };

function Magnifier() {
  return <svg width="100" height="88" viewBox="0 0 100 88" fill="none" stroke="currentColor" strokeWidth="1.2"
    strokeLinecap="round" strokeLinejoin="round" aria-hidden className="mb-3 text-secondary">
    <g opacity=".35">
      <path d="m17 49 32 18 32-18M17 55l32 18 32-18M17 61l32 18 32-18" />
      <path d="m17 49 32-18 32 18" strokeDasharray="2 4" />
    </g>
    <path d="M37 45 14 59q-5 4 2 7l25-15M12 62v4q2 5 7 3l24-15" />
    <ellipse cx="57" cy="33" rx="32" ry="21" />
    <ellipse cx="57" cy="33" rx="26" ry="16" />
    <path d="M25 33v5c0 5 3 9 8 13m10 6c20 7 46-4 46-19v-5M32 36c5-17 44-19 50 0" />
  </svg>;
}

function Matched({ text, words }: { text: string; words: string }) {
  const start = text.toLowerCase().indexOf(words.toLowerCase());
  if (start < 0) return text;
  return <>{text.slice(0, start)}<mark>{text.slice(start, start + words.length)}</mark>{text.slice(start + words.length)}</>;
}

function useCatalog(fleet: FleetView, scope: Scope, words: string) {
  const api = fleet.accounts ? fleet.searchCatalog : undefined;
  const [retry, setRetry] = useState(0);
  const [result, setResult] = useState<{ key: string; rows: Result[]; failed: string[] }>();
  const key = api && words && !['Devices', 'Sessions'].includes(scope) ? JSON.stringify([scope, words, retry]) : '';
  useEffect(() => {
    setResult(undefined);
    if (!api || !key) return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      void catalogResults(api, words, scope, controller.signal).then(data => {
        if (!controller.signal.aborted) setResult({ key, ...data });
      }, () => {
        if (!controller.signal.aborted) setResult({ key, rows: [], failed: ['catalog'] });
      });
    }, 240);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [api, key, words, scope]);
  const current = result?.key === key ? result : null;
  return { pending: !!key && !current, rows: current?.rows ?? [], failed: current?.failed ?? [],
    retry: () => setRetry(n => n + 1) };
}

export function WorkspaceSearch({ fleet }: { fleet: FleetView }) {
  const field = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState('');
  const [scope, setScope] = useState<Scope>('All');
  const [namesOnly, setNamesOnly] = useState(false);
  const [alphabetical, setAlphabetical] = useState(false);
  const [details, setDetails] = useState(true);
  const [selection, setSelection] = useState<string | null>(null);
  const words = query.trim();
  const remote = useCatalog(fleet, scope, words);
  const rows = orderResults([...liveResults(fleet, words, scope), ...remote.rows], words, namesOnly, alphabetical);
  const first = rows[0]?.key;
  const selected = rows.findIndex(row => row.key === (selection ?? first));
  // Keep Enter bound to the visible choice across late replies and live fleet updates.
  useLayoutEffect(() => {
    if (selection === null && first) setSelection(first);
  }, [first, selection]);
  const options = scopes(fleet.accounts).map(value => ({ value, label: value }));
  const placeholder = scope === 'All' ? 'Search Fleet…' : 'Search ' + scope.toLowerCase() + '…';
  useLayoutEffect(() => { field.current?.focus(); }, []);
  useLayoutEffect(() => {
    if (selected >= 0) document.getElementById('result-' + selected)?.scrollIntoView({ block: 'nearest' });
  }, [selected]);
  function change(text: string) {
    setQuery(text);
    setSelection(null);
  }
  function clear() {
    change('');
    field.current?.focus();
  }
  return <div className="workspace-search">
    <h1 className="sr-only">Search Fleet</h1>
    <div className="search-controls">
      <div className="fleet-page-header" role="search" aria-label="Workspace">
        <Search size={15} className="shrink-0 text-secondary" aria-hidden />
        <Input ref={field} placeholder={placeholder} id="workspace-query" autoComplete="off" spellCheck={false}
          aria-label="Search Fleet" role="combobox" aria-expanded={rows.length > 0} aria-autocomplete="list"
          aria-controls="workspace-results" aria-activedescendant={selected >= 0 ? 'result-' + selected : undefined}
          value={query} maxLength={100} onChange={event => change(event.target.value)}
          onKeyDown={event => {
            if (event.nativeEvent.isComposing || event.altKey || event.metaKey || event.ctrlKey) return;
            if (event.key === 'Escape') {
              event.preventDefault();
              if (query) clear();
              else location.assign('#macs');
            } else if (event.key === 'Enter') {
              event.preventDefault();
              if (!event.repeat && selected >= 0) rows[selected].open();
            } else if (rows.length && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
              event.preventDefault();
              const next = event.key === 'ArrowDown' ? selected + 1 : Math.max(selected, 0) - 1;
              setSelection(rows[(next + rows.length) % rows.length].key);
            }
          }} />
        {query && <Button variant="ghost" size="icon" aria-label="Clear search" onClick={clear}><X size={15} aria-hidden /></Button>}
      </div>
      <div className="fleet-filters">
        <FilterTabs ariaLabel="Search category" value={scope} options={options} onValueChange={next => {
          setScope(next as Scope);
          setSelection(null);
          field.current?.focus();
        }} />
      </div>
      <div className="search-tools flex gap-1.5">
        <FilterPopover name="Add filter" icon={<ListFilter size={15} aria-hidden />} active={namesOnly}>
          <div className="flex items-center justify-between">Match names only
            <Switch aria-label="Match names only" checked={namesOnly} onCheckedChange={next => { setNamesOnly(next); setSelection(null); }} />
          </div>
        </FilterPopover>
        <FilterPopover name="Display options" icon={<SlidersHorizontal size={15} aria-hidden />}>
          <label className="flex items-center justify-between">Ordering
            <Choice ariaLabel="Ordering" options={[{ value: 'rank', label: 'Most relevant' }, { value: 'name', label: 'Name A–Z' }]}
              value={alphabetical ? 'name' : 'rank'} onValueChange={next => { setAlphabetical(next === 'name'); setSelection(null); }} />
          </label>
          <div className="flex items-center justify-between">Show details
            <Switch checked={details} onCheckedChange={setDetails} aria-label="Show details" />
          </div>
        </FilterPopover>
      </div>
    </div>
    {namesOnly && <Button size="sm" variant="outline" className="ml-3 self-start" onClick={() => { setNamesOnly(false); setSelection(null); }}>
      Names only <X size={12} aria-hidden />
    </Button>}
    {!!remote.failed.length && <div className="mx-4 flex items-center gap-2 text-xs text-secondary" role="status">
      Couldn’t search {remote.failed.join(', ')}. <Button size="sm" variant="outline" onClick={remote.retry}>Retry</Button>
    </div>}
    <div role="listbox" id="workspace-results" aria-label="Search results" aria-busy={remote.pending} hidden={!rows.length}>
      {rows.map((row, i) => {
        const Icon = icons[row.type];
        return <div key={row.key} id={'result-' + i} className="search-result" role="option" aria-selected={selected === i}
          onMouseDown={event => event.preventDefault()}
          onPointerMove={event => { if (event.pointerType === 'mouse' && (event.movementX || event.movementY)) setSelection(row.key); }}
          onClick={row.open}>
          <Icon size={15} aria-hidden className="shrink-0 text-secondary" />
          <span className="min-w-0 wrap-anywhere"><Matched text={row.name} words={words} /></span>
          {details && row.detail && <span className="text-xs wrap-anywhere text-secondary">{row.detail}</span>}
          <span className="ml-auto text-xs text-secondary">{row.type}</span>
        </div>;
      })}
    </div>
    {rows.length > 0 && selected < 0 && <p role="status" className="px-3 py-2 text-xs text-secondary">
      That result is no longer available. Choose another result.
    </p>}
    {!rows.length ? <div role="status" className="fleet-empty">
      <Magnifier />
      <p className="font-medium text-foreground">{!words ? 'Search' : remote.pending ? 'Searching…' : remote.failed.length ? 'Some results are unavailable' : 'No results found'}</p>
      {!words && <p>{scope === 'All' ? (fleet.accounts ? 'Find devices, sessions, builds, and runs' : 'Find devices and sessions') : 'Find ' + scope.toLowerCase()}</p>}
      {words && !remote.pending && <Button className="mt-3" onClick={clear}>Clear search</Button>}
    </div> : <span role="status" className="sr-only">{rows.length} results{remote.pending && ', searching…'}</span>}
  </div>;
}
