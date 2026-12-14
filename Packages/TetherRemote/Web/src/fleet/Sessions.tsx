import { ArrowLeft, Check, Clock3, Link2, Radio, RefreshCw } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { shareSessionURL, type ActiveSession, type FleetView } from './dashboard.ts';

const filters = [
  { value: '', label: 'All sessions' }, { value: 'mine', label: 'My sessions' },
  { value: 'waiting', label: 'Disconnected' }, { value: 'held', label: 'Connected' },
];

function ConfirmSession({ row, transfer, close, confirm }: { row: ActiveSession; transfer: boolean; close: () => void; confirm: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => sheet.close();
  }, []);
  return <dialog ref={dialog} aria-labelledby="end-title" aria-describedby="end-impact" onCancel={close}
    className="w-[min(420px,92vw)] border border-border p-5 text-foreground wrap-anywhere">
    <h2 id="end-title" className="font-semibold">{transfer ? 'Take over' : 'End'} {row.mine ? 'your' : `${row.holder}’s`} session on {row.name}?</h2>
    <p className="mt-1 text-xs text-secondary">{row.detail}</p>
    <p id="end-impact" className="mt-3">{transfer
      ? `This disconnects ${row.holder} from the device in all browsers and notifies them that you took control. The device will keep running.`
      : 'This disconnects all browsers using this session. If the session started the device, it will shut down.'}</p>
    <div className="mt-5 flex justify-end gap-2">
      <Button variant="outline" onClick={close}>Cancel</Button>
      <Button className={transfer ? undefined : 'bg-destructive text-white hover:bg-destructive/90'} onClick={confirm}>{transfer ? 'Take over' : 'End session'}</Button>
    </div>
  </dialog>;
}

function CopySessionLink({ url, name }: { url: string; name: string }) {
  const [status, setStatus] = useState<'idle' | 'copying' | 'copied' | 'manual'>('idle');
  useEffect(() => {
    if (status !== 'copied') return;
    const timer = window.setTimeout(() => setStatus('idle'), 2000);
    return () => window.clearTimeout(timer);
  }, [status]);
  const copied = status === 'copied';
  return <>
    <Tooltip label={copied ? 'Link copied' : 'Copy session link'}>
      <Button variant="outline" size="icon" aria-label={`Copy session link for ${name}`} disabled={status === 'copying'} onClick={async () => {
        setStatus('copying');
        try {
          await navigator.clipboard.writeText(url);
          setStatus('copied');
        } catch {
          setStatus('manual');
        }
      }}>
        {copied ? <Check size={14} aria-hidden /> : <Link2 size={14} aria-hidden />}
      </Button>
    </Tooltip>
    <span role="status" className="sr-only">{copied ? 'Link copied' : status === 'manual' ? 'Select the session link to copy it' : ''}</span>
    {status === 'manual' && <label className="basis-full text-xs text-secondary">Copy link manually
      <input readOnly value={url} onFocus={event => event.currentTarget.select()} className="mt-1 w-full rounded border p-1 text-foreground" />
    </label>}
  </>;
}

function Session({ row, detail, now }: { row: ActiveSession; detail: boolean; now: number }) {
  const [pending, setPending] = useState(false);
  const [confirming, setConfirming] = useState<'end' | 'transfer' | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const Symbol = row.waiting ? Clock3 : Radio;
  const share = shareSessionURL(row.href, location.href);
  const visit = row.expires !== null && now >= row.expires ? null : row.resume ?? row.review;
  return <div role="listitem" className="flex flex-wrap items-center gap-3 px-3 py-3 hover:bg-muted/60 sm:px-4">
    <div className="min-w-0 flex-1 basis-52 wrap-anywhere">
      <div className="font-medium">{row.href && !detail ? <a data-list-item="main" data-list-key={`session:${row.key}`} className="hover:underline" href={row.href}>{row.name}</a> : row.name}</div>
      <div className="text-xs text-secondary">{row.detail}</div>
      {row.build && <div className="mt-1 text-xs text-secondary">Installed:{' '}
        <a className="text-accent-text hover:underline" href={row.build.href}>{row.build.label}</a>
        {detail && row.build.bundle && <div className="mt-0.5 font-mono">{row.build.bundle}</div>}
      </div>}
    </div>
    <div className="min-w-0 flex-1 basis-44 text-xs wrap-anywhere">
      <div className="flex items-center gap-1.5 tabular-nums">
        <Symbol size={14} className={row.waiting ? 'text-warning' : 'text-accent-text'} aria-hidden />{row.state(now)}
      </div>
      <div className="mt-0.5 text-secondary">{row.holder}{row.started && ` · Started ${row.started}`}</div>
    </div>
    {(share || row.end || row.transfer || visit) && <div className="flex min-w-0 flex-wrap items-center gap-2">
      {share && <CopySessionLink url={share} name={row.name} />}
      {row.end && <Button ref={trigger} variant="outline" size="sm" disabled={pending} aria-haspopup="dialog"
        aria-label={`End ${row.mine ? 'your' : `${row.holder}’s`} session on ${row.name}`} onClick={() => setConfirming('end')}>End…</Button>}
      {row.transfer && <Button variant="outline" size="sm" disabled={pending} aria-haspopup="dialog"
        aria-label={`Take over ${row.holder}’s session on ${row.name}`} onClick={() => setConfirming('transfer')}>Take over…</Button>}
      {confirming && row[confirming] && <ConfirmSession row={row} transfer={confirming === 'transfer'} close={() => setConfirming(null)} confirm={async () => {
          setConfirming(null);
          setPending(true);
          try {
            if (confirming === 'transfer') await row.transfer?.();
            else if (trigger.current) await row.end?.(trigger.current);
          } finally { setPending(false); }
        }} />}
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
    const text = [row.name, row.detail, row.holder, row.build?.label, row.build?.bundle].join(' ').toLowerCase();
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
      <SearchField value={words} ariaLabel="Find a session" placeholder="Device, Mac, holder, app or build" onChange={setWords} />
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
