import { useEffect, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { HubPanel, useHubRead } from './HubPanel.tsx';
import { HubRefusal } from './hubRequest.ts';
import { appendEvent, eventPath, type EventPage, type EventQuery } from './operationsHistory.ts';

const defaults: EventQuery = { event: '', host: '', since: '', lines: '100' };

function EventRows({ page, query, live, next, interrupted }: {
  page: EventPage; query: EventQuery; live: boolean; next: (cursor: string) => void; interrupted: (cursor: string) => void;
}) {
  const [events, show] = useState(page.entries);
  const [state, say] = useState('');
  useEffect(() => show(page.entries), [page]);
  useEffect(() => {
    if (!live || page.more) { say(''); return; }
    let cursor = page.cursor;
    let ended = false;
    say('Connecting…');
    const source = new EventSource(eventPath({ ...query, after: cursor }, 'stream'));
    function stop() {
      if (ended) return;
      ended = true;
      source.close();
      interrupted(cursor);
    }
    source.onopen = () => { if (!ended) say('Following new events'); };
    source.onmessage = event => {
      if (ended) return;
      try {
        const row = JSON.parse(event.data);
        appendEvent([], row, 1);
        if (!event.lastEventId) throw Error();
        cursor = event.lastEventId;
        show(previous => appendEvent(previous, row, Number(query.lines)));
      } catch { stop(); }
    };
    source.onerror = () => {
      if (ended) return;
      if (source.readyState === EventSource.CLOSED) stop();
      else say('Connection lost. Reconnecting…');
    };
    return () => { ended = true; source.close(); };
  }, [page, query, live, interrupted]);
  return <>
    <div className="my-2 flex flex-wrap items-center gap-2 text-xs text-secondary">
      <span role="status">{[state, page.truncated && 'Earlier events omitted', 'Showing ' + events.length].filter(Boolean).join(' · ')}</span>
      {page.more && <Button hub variant="outline" onClick={() => next(page.cursor)}>Next events</Button>}
      <a href={eventPath(query, 'csv')} className="fleet-inline-link ml-auto text-accent-text hover:underline" download>Download CSV</a>
    </div>
    {!events.length ? <p className="fleet-empty">No events match.</p> :
      <ol className="max-h-96 divide-y divide-separator overflow-y-auto" tabIndex={0} aria-label="Events, latest first">
        {events.slice().reverse().map(row => {
          const { sequence, at, event, ...fields } = row;
          const details = Object.entries(fields).filter(([, value]) => value != null);
          return <li className="py-2 wrap-anywhere" key={sequence}>
            <div className="flex flex-wrap justify-between gap-x-3">
              <span className="font-medium">{event}</span>
              <time className="text-xs text-secondary">{new Date(at * 1000).toLocaleString()}</time>
            </div>
            <div className="text-xs text-secondary">{details.map(([key, value]) =>
              key + ' ' + (typeof value === 'object' ? JSON.stringify(value) : String(value))).join(' · ')}</div>
          </li>;
        })}
      </ol>}
  </>;
}

function History() {
  const [form, edit] = useState(defaults);
  const [query, setQuery] = useState(defaults);
  const [live, follow] = useState(false);
  const [stopped, interrupted] = useState('');
  const [refresh, reload] = useState(0);
  const read = useHubRead<EventPage>(eventPath(query), refresh);
  const failure = read.result?.error;
  const expired = failure instanceof HubRefusal && failure.status === 410;
  function request(next: EventQuery) {
    interrupted('');
    setQuery(next);
    reload(n => n + 1);
  }
  return <>
    <form className="flex flex-wrap items-end gap-2 py-3" onSubmit={event => {
      event.preventDefault(); request({ ...form });
    }}>
      {(['event', 'host', 'since', 'lines'] as const).map(key => <label key={key} className="grid min-w-0 flex-1 basis-28 gap-1 text-xs">
        {({ event: 'Event', host: 'Mac', since: 'Since', lines: 'Rows' })[key]}
        <Input value={form[key]} type={key === 'lines' ? 'number' : 'text'} min={1} max={512} required={key === 'lines'}
          placeholder={key === 'since' ? '10m, 2h, 3d' : key === 'event' ? 'booking.released' : ''}
          onChange={event => edit({ ...form, [key]: event.target.value })} />
      </label>)}
      <Button hub type="submit">Show events</Button>
      <Button variant="outline" aria-pressed={live} onClick={() => {
        if (!live) request(query);
        follow(!live);
      }}>{live ? 'Stop following' : 'Follow live'}</Button>
    </form>
    {stopped && <div role="alert" className="my-2 flex flex-wrap items-center gap-2 text-xs">
      The event stream closed.
      <Button hub variant="outline" onClick={() => request({ ...query, after: stopped })}>Reconnect</Button>
    </div>}
    {expired ? <p role="alert">{failure.message} <Button variant="outline"
      onClick={() => request({ ...query, after: undefined })}>Start over</Button></p>
      : <HubPanel read={read} label="events">{page => <EventRows page={page} query={query} live={live && !stopped}
        next={after => request({ ...query, after })} interrupted={interrupted} />}</HubPanel>}
  </>;
}

export function EventHistory() {
  const [open, toggle] = useState(false);
  return <section className="fleet-card mt-3 px-4 py-3">
    <Button variant="outline" aria-expanded={open} onClick={() => toggle(!open)}>Event history</Button>
    {open && <History />}
  </section>;
}
