import { SessionHistory } from './SessionHistory.tsx';
import { AllBookings, Holds, PersonalBookings } from './Bookings.tsx';
import { sessionViews } from './bookingActions.ts';
import { LiveGrid } from './LiveGrid.tsx';
import { ArrowLeft, ChevronDown, ChevronUp, Clock3, Radio, RefreshCw } from 'lucide-react';
import { CopyLink } from './CopyLink.tsx';
import { useContext, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { Choice, FilterTabs, FilterShortcuts, SearchField } from './Filters.tsx';
import { listMove, recoverListFocus } from './listKeys.ts';
import { filterSessions, sessionFilters, sessionNeighbors, sessionSearch, sessionSearchLink, shareSessionURL, waitingForYou, type ActiveSession, type FleetView } from './dashboard.ts';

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
      <Button hub variant={transfer ? undefined : 'destructive'} onClick={confirm}>{transfer ? 'Take over' : 'End session'}</Button>
    </div>
  </dialog>;
}

type SessionContext = 'waiting' | 'list' | 'detail';

function Session({ row, context, now }: { row: ActiveSession; context: SessionContext; now: number }) {
  const [pending, setPending] = useState(false);
  const [confirming, setConfirming] = useState<'end' | 'transfer' | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const item = useRef<HTMLDivElement>(null);
  function ask(action: 'end' | 'transfer', control: HTMLButtonElement) {
    trigger.current = control;
    setConfirming(action);
  }
  useLayoutEffect(() => {
    const control = trigger.current;
    if (!control || confirming) return;
    // The dialog may return to the button just before it becomes disabled,
    // or lose focus entirely. Keep focus on the row while the request runs.
    if (pending) {
      const active = document.activeElement;
      if ((active === control || active === document.body) && !document.querySelector('dialog[open], [role="menu"]')) {
        item.current?.focus({ preventScroll: true });
      }
    } else {
      trigger.current = null;
      if (document.activeElement === item.current) control.focus({ preventScroll: true });
    }
  }, [confirming, pending]);
  useLayoutEffect(() => {
    const element = item.current!;
    return () => {
      if (!element.contains(document.activeElement)) return;
      const view = location.href;
      queueMicrotask(() => {
        if (location.href !== view || document.querySelector('dialog[open], [role="menu"]')) return;
        recoverListFocus(element);
        if (document.activeElement === document.body) {
          const back = document.querySelector<HTMLElement>('a[data-session-back]');
          (back ?? document.querySelector<HTMLElement>('.fleet-link[aria-current="page"]'))?.focus();
        }
      });
    };
  }, []);
  const Symbol = row.waiting ? Clock3 : Radio;
  const share = shareSessionURL(row.href, location.href);
  const expired = row.expires !== null && now >= row.expires;
  const visit = expired ? null : row.resume ?? row.review;
  return <div role="listitem" ref={item} tabIndex={-1} data-list-key={`session-row:${row.key}`}
    className="fleet-session-row hover:bg-muted/60 focus-visible:ring-2 focus-visible:ring-ring">
    <div className="min-w-0 wrap-anywhere">
      <div className="font-medium">{row.href && context !== 'detail' ? <a data-list-item={context === 'list' ? 'main' : undefined}
        data-list-key={`session:${row.key}`} className="fleet-inline-link hover:underline" href={row.href}>{row.name}</a> : row.name}</div>
      <div className="text-xs text-secondary">{row.detail}</div>
      {row.build && <div className="mt-1 text-xs text-secondary">Installed:{' '}
        <a className="fleet-inline-link text-accent-text hover:underline" href={row.build.href}>{row.build.label}</a>
        {context === 'detail' && row.build.bundle && <div className="mt-0.5 font-mono">{row.build.bundle}</div>}
      </div>}
    </div>
    <div className="session-state min-w-0 wrap-anywhere">
      <div className="flex items-center gap-1.5 tabular-nums">
        <Symbol size={14} className={row.waiting ? 'shrink-0 text-warning' : 'shrink-0 text-accent-text'} aria-hidden />{row.state(now)}
      </div>
      <div className="text-xs text-secondary">{row.holder}{row.started && ` · Started ${row.started}`}</div>
    </div>
    {!expired && (share || row.end || row.transfer || visit) && <div className="session-actions flex min-w-0 flex-wrap items-center gap-2">
      {share && <CopyLink kind="session" url={share} name={row.name} />}
      {row.end && <Button hub variant="outline" size="sm" disabled={pending} aria-haspopup="dialog"
        aria-label={`End ${row.mine ? 'your' : `${row.holder}’s`} session on ${row.name}`} onClick={event => ask('end', event.currentTarget)}>End…</Button>}
      {row.transfer && <Button hub variant="outline" size="sm" disabled={pending} aria-haspopup="dialog"
        aria-label={`Take over ${row.holder}’s session on ${row.name}`} onClick={event => ask('transfer', event.currentTarget)}>Take over…</Button>}
      {confirming && row[confirming] && <ConfirmSession row={row} transfer={confirming === 'transfer'} close={() => setConfirming(null)} confirm={async () => {
          setConfirming(null);
          setPending(true);
          try {
            if (confirming === 'transfer') await row.transfer?.();
            else if (trigger.current) await row.end?.(trigger.current);
          } finally { setPending(false); }
        }} />}
      {visit && <Button hub size="sm" variant={row.resume ? 'default' : 'outline'} disabled={pending}
        aria-label={row.resume ? `Resume ${row.name}` : `Review takeover of ${row.name}`} onClick={async () => {
        setPending(true);
        try { await visit(); } finally { setPending(false); }
      }}>{row.resume ? 'Resume' : 'Review takeover…'}</Button>}
    </div>}
  </div>;
}

function useSessionTime(rows: ActiveSession[]) {
  const [time, setTime] = useState(Date.now);
  const ticking = rows.some(row => row.expires !== null && row.expires > time);
  useEffect(() => {
    if (!ticking) return;
    const clock = window.setInterval(() => setTime(Date.now()), 1000);
    return () => window.clearInterval(clock);
  }, [ticking]);
  return Math.max(time, Date.now());
}

export function SessionReminder({ sessions }: { sessions: FleetView['sessions'] }) {
  const now = useSessionTime(sessions.rows);
  const waiting = waitingForYou(sessions.rows, now);
  if (!waiting.length) return null;
  return <ReminderLink waiting={waiting} now={now} current={sessions.selected === '#sessions/waiting'} />;
}

function ReminderLink({ waiting, now, current }: { waiting: ActiveSession[]; now: number; current: boolean }) {
  const link = useRef<HTMLAnchorElement>(null);
  useLayoutEffect(() => {
    const element = link.current;
    return () => {
      if (element && document.activeElement === element) document.querySelector<HTMLElement>('.fleet-link[href="#sessions"]')?.focus();
    };
  }, []);
  const first = waiting[0];
  const seconds = first.expires === null ? null : Math.ceil((first.expires - now) / 1000);
  const countdown = seconds === null ? null : `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
  const label = waiting.length === 1 ? `${first.name} is waiting for you` : `${waiting.length} sessions waiting for you`;
  return <a ref={link} href="#sessions/waiting" title={label}
    aria-current={current ? 'page' : undefined}
    className="fleet-reminder flex min-w-0 items-center gap-2 rounded-md px-2 py-2 text-xs hover:bg-muted aria-current:bg-muted">
    <Clock3 size={15} aria-hidden className="shrink-0 text-warning" />
    <span className="min-w-0 flex-1">
      <span className="block font-medium">Waiting for you</span>
      <span className="block truncate text-secondary">{waiting.length === 1 ? first.name : `${waiting.length} sessions`}</span>
    </span>
    {countdown && <span className="tabular-nums text-warning" title={`${first.name} · ${countdown} left`}>{countdown}</span>}
  </a>;
}

export function SessionList({ rows, context }: { rows: ActiveSession[]; context: SessionContext }) {
  const now = useSessionTime(rows);
  return <div role="list" className={`fleet-session-list divide-y divide-separator ${context === 'list' ? 'border-b border-border' : 'fleet-card'}`}>
    {rows.map(row => <Session key={`${row.key}:${row.waiting}:${row.expires !== null && now >= row.expires}`} row={row} context={context} now={now} />)}
  </div>;
}

export function Sessions({ fleet }: { fleet: FleetView }) {
  const { rows, selected, grace } = fleet.sessions;
  const views = sessionViews(fleet.role === 'admin', fleet.role === 'viewer');
  const [view, choose] = useState('list');
  const [refresh, reload] = useState(0);
  const current = !selected && fleet.accounts && views.some(item => item.value === view) ? view : 'list';
  const viewControl = { ariaLabel: 'Session view', value: current, options: views, onValueChange: choose };
  useLayoutEffect(() => { if (view !== current) choose(current); }, [view, current]);
  const recovery = selected === '#sessions/waiting';
  const shortcuts = useContext(FilterShortcuts);
  const [fromWaiting, setFromWaiting] = useState(recovery);
  const heading = useRef<HTMLHeadingElement>(null);
  // A detail opened directly from workspace search also needs a keyboard target for Escape.
  const previous = useRef<string | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const from = previous.current;
    previous.current = selected;
    if (!selected || recovery) setFromWaiting(recovery);
    if (!selected && !from && document.activeElement === document.body && !document.querySelector('dialog[open], [role="menu"]')) {
      heading.current?.focus({ preventScroll: true });
    } else if (recovery && document.activeElement?.matches('.fleet-reminder')) {
      heading.current?.focus({ preventScroll: true });
      window.scrollTo(0, 0);
    } else if (from !== selected && !document.querySelector('dialog[open], [role="menu"]')) {
      const root = panel.current!;
      if (selected && !recovery) {
        root.querySelector<HTMLElement>('a[data-session-back]')?.focus();
      } else if (from) {
        const row = Array.from(root.querySelectorAll<HTMLAnchorElement>('a[data-list-item]'))
          .find(link => link.hash === from);
        (row ?? (recovery ? heading.current : root.querySelector<HTMLInputElement>('input[type="search"]')))?.focus();
      }
    }
  }, [recovery, selected]);
  const now = useSessionTime(selected ? rows : []);
  const [search, setSearch] = useState(() => sessionSearch(location.hash));
  useLayoutEffect(() => {
    function restore() {
      if (location.hash === '#sessions' || location.hash.startsWith('#sessions?')) setSearch(sessionSearch(location.hash));
    }
    window.addEventListener('hashchange', restore);
    return () => window.removeEventListener('hashchange', restore);
  }, []);
  function change(next: typeof search) {
    setSearch(next);
    history.replaceState(history.state, '', sessionSearchLink(next));
  }
  const { words, filter } = search;
  const waiting = !recovery && !!selected && fromWaiting;
  const back = waiting ? '#sessions/waiting' : sessionSearchLink(search);
  const results = recovery || waiting ? waitingForYou(rows, now) : filterSessions(rows, search);
  const detail = selected && !recovery;
  const visible = detail ? rows.filter(row => selected === row.href) : results;
  const neighbors = detail ? sessionNeighbors(results, selected, now) : null;
  const policy = grace && <p className="session-grace text-xs text-balance text-secondary">Disconnect grace period: {grace}</p>;
  return <div ref={panel} className={selected ? 'flex flex-col gap-3 pt-3' : ''} onKeyDown={event => {
    if (!selected || document.querySelector('dialog[open], [role="menu"], [role="dialog"], [role="listbox"]')) return;
    const move = listMove(event.nativeEvent, false, shortcuts);
    if (event.key === 'Escape' && move === 'search') {
      event.preventDefault();
      panel.current?.querySelector<HTMLAnchorElement>('a[data-session-back]')?.click();
    } else if (neighbors && (event.key === 'j' || event.key === 'k')) {
      const href = move === 'next' ? neighbors.next : move === 'previous' ? neighbors.previous : null;
      if (href && !event.repeat) {
        event.preventDefault();
        location.replace(href);
      }
    }
  }}>
    {selected && <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
      <a data-session-back href={back} className="fleet-inline-link flex items-center gap-1 text-accent-text hover:underline">
        <ArrowLeft size={14} aria-hidden />{waiting ? 'Waiting for you' : filter || words ? 'Back to results' : 'All sessions'}
      </a>
      {neighbors && <div role="group" aria-label="Browse sessions" className="flex items-center gap-1">
        <span className="mr-1 text-secondary tabular-nums" role="status">{neighbors.position} of {neighbors.total}</span>
        <Button variant="outline" size="icon-sm" aria-label="Previous session" aria-keyshortcuts={shortcuts ? 'K' : undefined}
          disabled={!neighbors.previous} onClick={() => neighbors.previous && location.replace(neighbors.previous)}><ChevronUp size={15} aria-hidden /></Button>
        <Button variant="outline" size="icon-sm" aria-label="Next session" aria-keyshortcuts={shortcuts ? 'J' : undefined}
          disabled={!neighbors.next} onClick={() => neighbors.next && location.replace(neighbors.next)}><ChevronDown size={15} aria-hidden /></Button>
      </div>}
    </div>}
    <div className="fleet-page-header">
      <div className="flex flex-1 flex-wrap items-baseline gap-x-3">
        <h1 ref={heading} tabIndex={-1} className="outline-none">{recovery ? 'Waiting for you' : 'Sessions'}</h1>
        {current === 'list' && <p className="text-xs text-secondary" role="status">
          {visible.length} {visible.length === 1 ? 'session' : 'sessions'}
        </p>}
      </div>
      {!selected && fleet.accounts && <div className="session-views">
        <FilterTabs {...viewControl} />
        <Choice {...viewControl} />
      </div>}
      <Tooltip label="Refresh Sessions"><Button variant="outline" size="icon" className="fleet-refresh" aria-label="Refresh Sessions" onClick={current === 'list' ? fleet.refresh : () => reload(n => n + 1)}>
        <RefreshCw size={15} aria-hidden />
      </Button></Tooltip>
    </div>
    {current === 'holds' ? <Holds key={fleet.memberId} refresh={refresh} />
      : current === 'bookings' ? <AllBookings key={fleet.memberId} refresh={refresh} />
      : current === 'history' ? <SessionHistory key={fleet.memberId} refresh={refresh} admin={fleet.role === 'admin'} />
      : current === 'mine' ? <PersonalBookings key={fleet.memberId} owner={fleet.memberId} refresh={refresh} />
      : current === 'grid' ? <div className="pt-3">
        <p className="px-2 pb-2 text-xs text-secondary">Watch shared agent sessions without taking control.</p>
        <LiveGrid key={fleet.memberId} refresh={refresh} />
      </div> : <>
    {selected ? policy : <div role="search" aria-label="Sessions" className="fleet-filters">
      <FilterTabs value={filter} options={sessionFilters} ariaLabel="Filter sessions" onValueChange={filter => change({ words, filter })} />
      {policy}
      <SearchField compact className="ml-auto" value={words} ariaLabel="Find a session" placeholder="Find sessions…" onChange={words => change({ filter, words: words.slice(0, 500) })} />
      {(filter || words) && <CopyLink key={back} kind="view" name="filtered sessions" url={new URL('/' + back, location.origin).href} />}
    </div>}
    {visible.length ? <SessionList rows={visible} context={selected && !recovery ? 'detail' : 'list'} /> : <div className="fleet-empty">
      {recovery ? 'No sessions waiting for you.' : selected ? 'Session no longer available.' : !rows.length ? 'No active sessions.' : 'No matching sessions.'}
      {!selected && (filter || words) && <Button size="sm" variant="ghost" onClick={() => change({ filter: '', words: '' })}>Clear filters</Button>}
    </div>}
    </>}
  </div>;
}
