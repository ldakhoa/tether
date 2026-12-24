import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { FilterTabs } from './Filters.tsx';
import { GridPreview } from './GridPreview.tsx';
import { HubPanel, useHubRead } from './HubPanel.tsx';
import { HubRefusal } from './hubRequest.ts';
import { deviceWatchPath, historyPath, sessionEnd, watchState, type HistoryItem } from './sessionHistory.ts';

interface Page { items: HistoryItem[]; next_cursor: string | null }

function focusWatchControl(control: HTMLElement | null | undefined) {
  control?.focus({ preventScroll: true });
  control?.scrollIntoView({ block: 'nearest', behavior: 'instant' });
}

function WatchDevice({ row, close }: { row: HistoryItem; close: () => void }) {
  const title = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => { focusWatchControl(title.current); }, [row]);
  const [status, say] = useState('Connecting…');
  const [id, share] = useState('');
  const [attempt, retry] = useState(0);
  useEffect(() => {
    let socket: WebSocket | undefined;
    function stop() {
      const old = socket;
      socket = undefined;
      old?.close();
      share('');
    }
    function connect() {
      stop();
      if (document.hidden || !row.device_id) return;
      say('Connecting…');
      let next: WebSocket;
      try {
        const path = deviceWatchPath(row.host_id, row.device_id);
        next = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + path);
      } catch { say('This device could not be opened.'); return; }
      socket = next;
      next.onmessage = event => {
        if (socket !== next) return;
        try {
          const message = watchState(event.data);
          if (message.state === 'ended') {
            stop();
            say('This watch has ended.');
          } else {
            share(message.id);
            say(message.id ? 'Shared now · Read only' : 'Waiting for a holder to share this device with the team.');
          }
        } catch { stop(); say('The hub sent an unreadable watch message.'); }
      };
      next.onclose = event => {
        if (socket !== next) return;
        stop();
        say(event.code === 1008 ? 'This account cannot open that watch.' : 'The watch closed. Check your access and connection.');
      };
    }
    connect();
    document.addEventListener('visibilitychange', connect);
    window.addEventListener('pagehide', stop);
    return () => {
      stop();
      document.removeEventListener('visibilitychange', connect);
      window.removeEventListener('pagehide', stop);
    };
  }, [attempt, row.host_id, row.device_id]);
  return <section className="fleet-card my-3 overflow-hidden p-3"
    onKeyDown={event => {
      if (event.key === 'Escape' && !event.defaultPrevented) {
        event.stopPropagation();
        close();
      }
    }}>
    <div className="flex flex-wrap items-center gap-2">
      <h2 ref={title} tabIndex={-1} className="mr-auto font-medium wrap-anywhere focus-visible:ring-2 focus-visible:ring-ring">
        {row.device ?? row.device_id} · {row.host ?? row.host_id}
      </h2>
      {!id && <Button variant="outline" onClick={() => retry(n => n + 1)}>Reconnect</Button>}
      <Button variant="outline" onClick={close}>Close watch</Button>
    </div>
    <p className="my-2 text-xs text-secondary" role="status">{status}</p>
    {id && <GridPreview key={id} id={id} device={row.device ?? row.device_id!} platform={row.platform ?? ''}
      inspect latest={null} age={null} />}
  </section>;
}

export function SessionHistory({ refresh, admin }: { refresh: number; admin: boolean }) {
  const [state, show] = useState<'live' | 'ended'>('ended');
  const [pages, page] = useState<string[]>([]);
  const [watch, select] = useState<HistoryItem>();
  const filters = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    if (watch || !trigger.current) return;
    const previous = trigger.current;
    trigger.current = null;
    focusWatchControl(previous.isConnected ? previous
      : filters.current?.querySelector<HTMLButtonElement>('button[aria-pressed="true"]'));
  }, [watch]);
  const cursor = pages.at(-1) ?? '';
  const read = useHubRead<Page>(historyPath(state, cursor), refresh, state === 'live' && !cursor ? 15000 : 0);
  const failure = read.result?.error;
  return <>
    <div className="fleet-filters" ref={filters}>
      <FilterTabs ariaLabel="Session history" value={state} onValueChange={value => {
        show(value === 'live' ? value : 'ended');
        page([]);
      }} options={[{ value: 'ended', label: 'Past sessions' }, { value: 'live', label: 'Under way' }]} />
      <span className="text-xs text-secondary">{admin ? 'Everyone in the workspace' : 'Only your sessions'}</span>
    </div>
    {watch && <WatchDevice key={watch.id} row={watch} close={() => select(undefined)} />}
    {cursor && failure instanceof HubRefusal && failure.status === 400 ?
      <div role="alert" className="flex flex-wrap items-center gap-2">
        {failure.message}<Button variant="outline" onClick={() => page([])}>Start over</Button>
      </div> :
      <HubPanel read={read} label="session history">{data => <>
        {!data.items.length && <p className="fleet-empty">{state === 'ended' ? 'No past sessions.' : 'No sessions under way.'}</p>}
        <ul className="divide-y divide-separator">
          {data.items.map(row => <li key={row.id} className="flex flex-wrap items-center gap-2 py-3 wrap-anywhere">
            <div className="min-w-0 flex-1 basis-48">
              <strong>{row.label || row.device || row.model || row.device_id || 'Device'}</strong>
              <p className="text-xs text-secondary">{[row.label && row.device, row.host ?? row.host_id, row.platform, row.kind,
                row.owner === null ? 'Former member' : row.owner, row.agentLabel, row.run_id].filter(Boolean).join(' · ')}</p>
            </div>
            <div className="min-w-0 flex-1 basis-48 text-xs">
              <p>Started {new Date(row.started * 1000).toLocaleString()}</p>
              {row.ended != null && <p>Ended {new Date(row.ended * 1000).toLocaleString()}</p>}
              {row.reason && <p>{sessionEnd(row.reason)}</p>}
              {row.ends_in_seconds != null && <p>{row.ends_in_seconds}s remaining</p>}
            </div>
            {row.device_id && <Button variant="outline" aria-label={'Watch device ' + (row.device ?? row.device_id)}
              aria-expanded={watch?.id === row.id}
              onClick={event => {
                trigger.current = event.currentTarget;
                select({ ...row });
              }}>Watch device</Button>}
          </li>)}
        </ul>
        <div className="flex flex-wrap items-center gap-2 py-3">
          <span className="mr-auto text-xs text-secondary">Page {pages.length + 1} · History expires with usage records.</span>
          {!!cursor && <Button variant="outline" onClick={() => page(pages.slice(0, -1))}>Newer</Button>}
          {data.next_cursor && <Button variant="outline" onClick={() => page([...pages, data.next_cursor!])}>Older</Button>}
        </div>
      </>}</HubPanel>}
  </>;
}
