import { OpenEmulator } from './EmulatorScreen.tsx';
import { CopyCommand } from './EmptyDevices.tsx';
import { NewBooking } from './NewBooking.tsx';
import { attachCommand, awaitingTerminal, connectBy, preparation } from './newBooking.ts';
import { Handover, useHandover } from './BookingHandover.tsx';
import { DeviceAvailability } from './DeviceAvailability.tsx';
import { useCallback, useEffect, useState, type ReactNode } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Choice, FilterTabs, SearchField } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { message, segment } from './hubRequest.ts';
import {
  canRenew, changeBooking, closeBookingRun, closeRunRecovery, describeHold, releaseGroups, releaseReviewed, runBookings,
  type Hold, type MyBooking, type MyBookings, type Orders, type Release,
} from './bookingActions.ts';

function time(seconds: number) {
  return new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' });
}

function Row({ title, detail, state, extra, actions }: {
  title: string; detail: ReactNode; state: string; extra?: ReactNode; actions?: ReactNode;
}) {
  return <div role="listitem" className="fleet-session-row wrap-anywhere hover:bg-muted/60">
    <div className="min-w-0">
      <div className="font-medium">{title}</div>
      <div className="text-xs text-secondary">{detail}</div>
    </div>
    <div className="session-state min-w-0">
      <div className="tabular-nums">{state}</div>
      <div className="text-xs text-secondary">{extra}</div>
    </div>
    {actions && <div className="session-actions flex min-w-0 flex-wrap justify-end gap-2">{actions}</div>}
  </div>;
}

function Rows({ count, empty, children }: { count: number; empty: string; children: ReactNode }) {
  return count ? <div role="list" className="fleet-session-list divide-y divide-separator border-b border-border">
    {children}
  </div> : <p className="fleet-empty" role="status">{empty}</p>;
}

function ReleaseDialog({ holds, row, close, released }: {
  holds: Hold[]; row: Hold; close: () => void; released: (receipt: Release) => void;
}) {
  const [scope, select] = useState('one');
  const [reason, explain] = useState('');
  const groups = releaseGroups(holds, row);
  const selected = groups.find(group => group.value === scope)!.rows;
  return <ConfirmChange title={selected.length === 1 ? 'Release this hold?' : `Release ${selected.length} holds?`}
    action="Release" close={close} disabled={selected.length > 500}
    confirm={async () => released(await releaseReviewed(selected, reason))}>
    {groups.length > 1 && <Choice ariaLabel="Holds to release" options={groups} value={scope} onValueChange={select} />}
    <ul className="max-h-44 overflow-y-auto text-xs" tabIndex={0} aria-label="Affected holds">
      {selected.map(item => <li key={item.id} className="py-1">{describeHold(item)} · {item.booking ?? item.kind}</li>)}
    </ul>
    <p>Active work stops and waiting requests are cancelled. The Mac cleans each device before anyone else can use it.</p>
    {selected.length > 500 && <p role="alert">Release at most 500 holds at once. Choose a smaller group.</p>}
    <label className="grid gap-1 text-xs">Reason for booking holders (optional)
      <Input maxLength={200} value={reason} onChange={event => explain(event.target.value)} />
    </label>
  </ConfirmChange>;
}

function ReleaseSummary({ receipt }: { receipt: Release }) {
  return <div className="my-3 grid gap-1 wrap-anywhere text-xs" role="status">
    {!receipt.items.length && 'No holds matched.'}
    {receipt.items.map(item => <p key={item.id}>{describeHold(item)} · {item.message ?? ({
      released: 'Released', cleaning: receipt.settled ? 'Cleanup not confirmed' : 'Cleaning…',
      unreachable: 'Mac offline. Cleanup not confirmed.', refused: 'The session could not be ended.',
    })[item.result]}</p>)}
  </div>;
}

function ReleaseProgress({ receipt, settled }: { receipt: Release; settled: (result: Release) => void }) {
  const progress = useHubRead<Release>('/api/v1/admin/releases/' + segment(receipt.id), 0, 1500);
  const result = progress.result?.value;
  useEffect(() => { if (result?.settled) settled(result); }, [result, settled]);
  return <HubPanel read={progress} label="release status">{value => <ReleaseSummary receipt={value} />}</HubPanel>;
}

export function Holds({ refresh }: { refresh: number }) {
  const [filter, setFilter] = useState('');
  const [words, search] = useState('');
  const [choice, choose] = useState<{ row: Hold; holds: Hold[] }>();
  const [receipt, released] = useState<Release>();
  const read = useHubRead<{ holds: Hold[] }>('/api/v1/admin/holds', refresh, 10000);
  const waiting = !!receipt && !receipt.settled;
  useEffect(() => { if (read.result?.error) choose(undefined); }, [read.result?.error]);
  const { reload } = read;
  const settle = useCallback((result: Release) => { released(result); reload(); }, [reload]);
  return <>
    {receipt && <div className="flex flex-wrap items-center justify-between gap-2">
      {receipt.settled ? <ReleaseSummary receipt={receipt} />
        : <ReleaseProgress key={receipt.id} receipt={receipt} settled={settle} />}
      <Button variant="ghost" onClick={() => { released(undefined); reload(); }}>Dismiss</Button>
    </div>}
    <div className="fleet-filters">
      <FilterTabs ariaLabel="Filter holds" value={filter} onValueChange={setFilter} options={[
        { value: '', label: 'All holds' }, { value: 'held', label: 'Held' },
        { value: 'waiting', label: 'Waiting' }, { value: 'ending', label: 'Cleaning' },
      ]} />
      <SearchField compact className="ml-auto" value={words} onChange={search} ariaLabel="Find a hold" placeholder="Find holds…" />
    </div>
    <HubPanel read={read} label="holds">{({ holds }) => {
      const rows = holds.filter(row => (!filter || row.state === filter) &&
        [describeHold(row), row.kind, row.label, row.agent_label, row.booking, row.run, row.token, row.host, row.device]
          .join(' ').toLowerCase().includes(words.trim().toLowerCase()));
      return <>
        <p className="px-2 py-2 text-xs text-secondary">{rows.length} of {holds.length} · Direct pairings on a Mac are not listed.</p>
        <Rows count={rows.length} empty={holds.length ? 'No matching holds.' : 'No holds or waiting requests.'}>
          {rows.map(row => <Row key={row.id} title={row.label || row.device_name || row.device || 'Any device'}
            detail={<>{describeHold(row)}<br />{[row.kind, row.booking, row.agent_label, row.run].filter(Boolean).join(' · ')}</>}
            state={`${({ held: 'Held', waiting: 'Waiting', ending: 'Cleaning' })[row.state]} since ${time(row.since)}`}
            extra={row.until ? 'Until ' + time(row.until) : undefined}
            actions={row.state !== 'ending' && <Button variant="outline" hub aria-haspopup="dialog" disabled={waiting}
              aria-label={'Release ' + describeHold(row)} onClick={() => choose({ row, holds })}>Release…</Button>} />)}
        </Rows>
      </>;
    }}</HubPanel>
    {choice && !read.result?.error && <ReleaseDialog {...choice} close={() => { choose(undefined); reload(); }} released={released} />}
  </>;
}

export function AllBookings({ refresh }: { refresh: number }) {
  const read = useHubRead<Orders>('/api/operations/bookings', refresh, 10000);
  const [view, show] = useState('waiting');
  const handover = useHandover(read.reload, read.result?.value, read.result?.error);
  return <>{handover.feedback}<HubPanel read={read} label="bookings">{({ held, waiting }) => {
    const { items, total } = view === 'waiting' ? waiting : held;
    return <>
      <div className="fleet-filters">
        <FilterTabs ariaLabel="Booking state" value={view} onValueChange={show} options={[
          { value: 'waiting', label: `Queue (${waiting.total})` }, { value: 'held', label: `Held (${held.total})` },
        ]} />
        <a className="fleet-inline-link ml-auto text-xs text-accent-text hover:underline" href="/api/operations/bookings?format=csv" download>Download CSV</a>
      </div>
      {total > items.length && <p className="p-2 text-xs text-secondary">Showing the oldest {items.length} of {total}.</p>}
      <Rows count={items.length} empty={view === 'waiting' ? 'No bookings in the queue.' : 'No bookings hold a device.'}>
        {items.map(row => <Row key={JSON.stringify([row.token, row.booking, row.created])} title={row.label || row.booking}
          detail={<>{[row.memberName, row.tokenName ?? row.token, row.agentLabel].filter(Boolean).join(' · ')}
            <br />{[row.model ?? row.device ?? 'Any device', row.platform, row.macName ?? row.mac ?? 'Any Mac'].filter(Boolean).join(' · ')}
            <details><summary className="cursor-pointer">Booking details</summary>
              <p>{row.booking}{row.run && ' · Run ' + row.run} · Priority {row.priority}</p>
              {Object.entries(row.meta ?? {}).map(([key, value]) => <p key={key}>{key} = {String(value)}</p>)}
            </details></>}
          actions={<Handover row={row} choose={handover.choose} />}
          state={[row.position != null ? 'Queue position ' + row.position : '', row.status, row.code].filter(Boolean).join(' · ')}
          extra={['Booked ' + time(row.created), row.waitingSeconds != null && `Waiting ${row.waitingSeconds}s`,
            row.heldSeconds != null && `Held ${row.heldSeconds}s`, row.leftSeconds != null && `${row.leftSeconds}s left`].filter(Boolean).join(' · ')} />)}
      </Rows>
    </>;
  }}</HubPanel></>;
}

function BookingDialog({ row, change, close, done }: {
  row: MyBooking; change: 'renew' | 'cancel'; close: () => void; done: (notice: ReactNode) => void;
}) {
  const renew = change === 'renew';
  const minimum = (row.leaseSeconds ?? 0) + 1;
  const [seconds, setSeconds] = useState(String(Math.min(minimum + 299, row.maxLeaseSeconds)));
  const total = Number(seconds);
  return <ConfirmChange title={`${renew ? 'Renew' : 'Cancel'} ${row.label || row.requestId}?`}
    action={renew ? 'Renew' : 'Cancel booking'} destructive={!renew} close={close}
    disabled={renew && (!Number.isInteger(total) || total < minimum || total > row.maxLeaseSeconds)}
    confirm={async () => {
      try {
        const result = await changeBooking(row, change, total);
        done([row.requestId, result.status, result.reason, result.expiresAt && 'Until ' + time(result.expiresAt)].filter(Boolean).join(' · '));
      } catch (error) {
        done(<p role="alert">{row.requestId} · {message(error)}</p>);
      }
    }}>
    <p className="text-xs text-secondary">{[row.token.name, row.requestId, row.device?.name, row.device?.host].filter(Boolean).join(' · ')}</p>
    {renew ? <label className="grid gap-1">New total time in seconds ({minimum}–{row.maxLeaseSeconds})
      <Input type="number" min={minimum} max={row.maxLeaseSeconds} value={seconds} onChange={event => setSeconds(event.target.value)} />
      <span className="text-xs text-secondary">Includes time already used.</span>
    </label> : <p>This removes the request from the queue or stops its agent and releases the device. A disposable device will be deleted.</p>}
  </ConfirmChange>;
}

type Retry = NonNullable<ReturnType<typeof closeRunRecovery>> & { key: string; token: string; run: string };

function CloseRun({ row, items, close, done, remember }: {
  row: MyBooking; items: MyBooking[]; close: () => void; done: (notice: ReactNode) => void;
  remember: (key: string, retry?: Retry) => void;
}) {
  const group = runBookings(items, row);
  const key = JSON.stringify([row.token.id, row.runId]);
  const current = group.some(item => item.requestId === row.requestId);
  return <ConfirmChange title="Close this run’s bookings?" action="Close run" close={close} disabled={!current}
    confirm={async () => {
      try {
        await closeBookingRun(row);
        remember(key);
        done('Bookings closed for ' + row.token.name + ' · ' + row.runId);
      } catch (error) {
        const recovery = closeRunRecovery(row, error);
        if (recovery && row.runId) {
          done(null);
          remember(key, { ...recovery, key, token: row.token.name, run: row.runId });
        } else done(<p role="alert">{row.runId} · {message(error)}</p>);
      }
    }}>
    <p>{row.token.name} · {row.runId}</p>
    <p>This ends all bookings for this run and token, including any that arrive during review.
      Agents lose their devices and disposable devices are deleted. The hub refuses future bookings for this run and token.</p>
    {!current && <p role="alert">The selected booking ended. Review the current list.</p>}
    <ul className="max-h-48 overflow-auto" tabIndex={0} aria-label="Affected bookings">{group.map(item =>
      <li key={item.requestId}>{[item.label, item.requestId, item.device?.name, item.status].filter(Boolean).join(' · ')}</li>
    )}</ul>
  </ConfirmChange>;
}

export function PersonalBookings({ refresh, owner }: { refresh: number; owner: string }) {
  const read = useHubRead<MyBookings>('/api/account/bookings', refresh, 10000);
  const overview = useHubRead<{ waiting: { mine: unknown[]; total: number }; sessions: { mine: number; live: number } }>(
    '/api/account/overview', refresh, 10000);
  const [changes, changed] = useState(0);
  const [choice, choose] = useState<{ row: MyBooking; change: 'cancel' | 'renew' } | { row: MyBooking; change: 'close' }>();
  const [notice, done] = useState<ReactNode>();
  const [retries, keep] = useState<Retry[]>([]);
  function remember(key: string, retry?: Retry) {
    keep(previous => previous.filter(item => item.key !== key).concat(retry ?? []));
  }
  const handover = useHandover(read.reload, read.result?.value, read.result?.error);
  useEffect(() => { if (read.result?.error) choose(undefined); }, [read.result?.error]);
  function close() {
    choose(undefined);
    changed(n => n + 1);
    read.reload();
    overview.reload();
  }
  return <>
    <DeviceAvailability refresh={refresh} />
    <NewBooking owner={owner} refresh={refresh + changes} reload={read.reload} />
    <HubPanel read={overview} label="session counts">{({ sessions, waiting }) =>
      <p className="px-2 py-3 text-xs text-secondary">Your sessions · {sessions.mine} of {sessions.live} live · {waiting.mine.length === 200 && waiting.total > 200 && 'at least '}{waiting.mine.length} of {waiting.total} waiting</p>}
    </HubPanel>
    {notice && <div role={typeof notice === 'string' ? 'status' : undefined} className="px-2 py-2 wrap-anywhere">{notice}</div>}
    {retries.map(item => <div key={item.key} role="alert" className="grid gap-2 p-2 wrap-anywhere">
      <p>{item.message} Run {item.run} may still accept bookings. Retry with the same device token ({item.token}).</p>
      {item.command && <CopyCommand command={item.command} />}
      <Button className="justify-self-start" variant="outline" aria-label={'Dismiss retry for ' + item.run}
        onClick={() => remember(item.key)}>Dismiss</Button>
    </div>)}
    {handover.feedback}
    <HubPanel read={read} label="your bookings">{({ items, direct }) =>
      <Rows count={items.length + direct.length} empty="You have no active bookings or direct connections.">
        {[...items, ...direct].map(row => {
          const booked = row.kind === 'booking';
          const name = booked ? row.label || row.requestId : row.device?.name || row.sessionId || 'Direct connection';
          return <Row key={JSON.stringify([row.token.id, row.kind, booked ? row.requestId : row.sessionId])}
            title={name} detail={[row.token.name, row.agentLabel, booked && row.requestId, booked && row.runId].filter(Boolean).join(' · ')}
            state={[booked ? row.status : 'Direct connection', row.device?.name, row.device?.host, booked && row.queuePosition != null && 'Queue position ' + row.queuePosition].filter(Boolean).join(' · ')}
            extra={<>{[row.expiresAt && 'Until ' + time(row.expiresAt), booked && connectBy(row),
              booked && (row.reason || row.code),
              booked && preparation(row)].filter(Boolean).join(' · ')}
              {booked && !row.handover && awaitingTerminal(row.status) && attachCommand(row.requestId) &&
                <CopyCommand command={attachCommand(row.requestId)!} />}
            </>}
            actions={booked && <>
              <OpenEmulator row={row} id={row.requestId} token={row.token.id} />
              <Handover row={row} choose={handover.choose} />
              {canRenew(row) && <Button hub variant="outline" aria-haspopup="dialog" aria-label={'Renew ' + name} onClick={() => choose({ row, change: 'renew' })}>Renew…</Button>}
              <Button hub variant="outline" aria-haspopup="dialog" aria-label={'Cancel ' + name} onClick={() => choose({ row, change: 'cancel' })}>Cancel…</Button>
              {row.runId && <Button hub variant="outline" aria-haspopup="dialog" aria-label={'Close run for ' + name}
                onClick={() => choose({ row, change: 'close' })}>Close run…</Button>}
            </>} />;
        })}
      </Rows>}
    </HubPanel>
    {choice && read.result?.value && (choice.change === 'close'
      ? <CloseRun row={choice.row} items={read.result.value.items} done={done} remember={remember} close={close} />
      : <BookingDialog {...choice} done={done} close={close} />)}
  </>;
}
