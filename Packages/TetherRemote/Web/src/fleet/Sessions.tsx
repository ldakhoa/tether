import { ArrowLeft, Clock3, Radio, RefreshCw } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { Choice, SearchField } from './Filters.tsx';
import type { ActiveSession, FleetView } from './dashboard.ts';

const filters = [
  { value: '', label: 'All sessions' }, { value: 'mine', label: 'My sessions' },
  { value: 'waiting', label: 'Disconnected' }, { value: 'held', label: 'Connected' },
];

function Session({ row, detail, now }: { row: ActiveSession; detail: boolean; now: number }) {
  const [pending, setPending] = useState(false);
  const Symbol = row.waiting ? Clock3 : Radio;
  const visit = row.expires !== null && now >= row.expires ? null : row.resume ?? row.review;
  return <div role="listitem" className="flex flex-wrap items-center gap-3 px-3 py-3 hover:bg-muted/60 sm:px-4">
    <div className="min-w-0 flex-1 basis-52 wrap-anywhere">
      <div className="font-medium">{row.href && !detail ? <a className="hover:underline" href={row.href}>{row.name}</a> : row.name}</div>
      <div className="text-xs text-secondary">{row.detail}</div>
    </div>
    <div className="min-w-0 flex-1 basis-44 text-xs wrap-anywhere">
      <div className="flex items-center gap-1.5 tabular-nums">
        <Symbol size={14} className={row.waiting ? 'text-warning' : 'text-accent-text'} aria-hidden />{row.state(now)}
      </div>
      <div className="mt-0.5 text-secondary">{row.holder}{row.started && ` · Started ${row.started}`}</div>
    </div>
    {(row.end || visit) && <div className="flex gap-2">
      {row.end && <Button variant="outline" size="sm" disabled={pending} aria-label={`End your session on ${row.name}`}
        onClick={async event => {
          if (!window.confirm(`End your session on ${row.name}? This disconnects all your browsers from this device.`)) return;
          setPending(true);
          try { await row.end?.(event.currentTarget); } finally { setPending(false); }
        }}>End…</Button>}
      {visit && <Button size="sm" variant={row.resume ? 'default' : 'outline'} disabled={pending}
        aria-label={row.resume ? `Resume ${row.name}` : `Review takeover of ${row.name}`} onClick={async () => {
        setPending(true);
        try { await visit(); } finally { setPending(false); }
      }}>{row.resume ? 'Resume' : 'Review takeover…'}</Button>}
    </div>}
  </div>;
}

export function Sessions({ fleet }: { fleet: FleetView }) {
  const { rows, selected, grace } = fleet.sessions;
  const [words, setWords] = useState('');
  const [filter, setFilter] = useState('');
  const [time, setTime] = useState(Date.now);
  const ticking = rows.some(row => row.expires !== null && row.expires > time);
  useEffect(() => {
    if (!ticking) return;
    const clock = window.setInterval(() => setTime(Date.now()), 1000);
    return () => window.clearInterval(clock);
  }, [ticking]);
  const now = Math.max(time, Date.now());
  const terms = words.trim().toLowerCase().split(/\s+/);
  const visible = rows.filter(row => {
    if (selected) return selected === row.href;
    if (filter === 'mine' && !row.mine || filter === 'waiting' && !row.waiting || filter === 'held' && row.waiting) return false;
    const text = `${row.name} ${row.detail} ${row.holder}`.toLowerCase();
    return terms.every(term => text.includes(term));
  });
  return <div className="flex flex-col gap-4">
    {selected && <a href="#sessions" className="flex w-fit items-center gap-1 text-xs text-accent-text hover:underline"><ArrowLeft size={14} aria-hidden />All sessions</a>}
    <div className="flex items-center justify-between gap-2">
      <div>
        <h1 className="text-lg font-semibold tracking-tight">Sessions</h1>
        <p className="text-xs text-secondary" role="status">
          {visible.length} {visible.length === 1 ? 'session' : 'sessions'}{grace && ` · Disconnect grace period: ${grace}`}
        </p>
      </div>
      <Tooltip label="Refresh Sessions"><Button variant="outline" size="icon" aria-label="Refresh Sessions" onClick={fleet.refresh}>
        <RefreshCw size={15} aria-hidden />
      </Button></Tooltip>
    </div>
    {!selected && <div role="search" aria-label="Sessions" className="flex flex-wrap gap-2">
      <SearchField value={words} ariaLabel="Find a session" placeholder="Device, system, Mac or holder" onChange={setWords} />
      <Choice value={filter} options={filters} ariaLabel="Filter sessions" onValueChange={setFilter} />
    </div>}
    {visible.length ? <div role="list" className="fleet-card divide-y divide-separator">
      {visible.map(row => <Session key={row.key} row={row} detail={!!selected} now={now} />)}
    </div> : <div className="fleet-card px-4 py-6 text-center text-secondary">
      {selected ? 'Session no longer available.' : !rows.length ? 'No active sessions.' : 'No matching sessions.'}
      {!selected && (filter || words) && <Button size="sm" variant="ghost" onClick={() => { setFilter(''); setWords(''); }}>Clear filters</Button>}
    </div>}
  </div>;
}
