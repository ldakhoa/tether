import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Choice, SearchField } from './Filters.tsx';
import { GridPreview } from './GridPreview.tsx';
import { directory, matching, visibleFeeds, type Feed } from './grid.ts';
import { Button } from './components/ui/button.tsx';

const states = [
  { value: '', label: 'All steps' }, { value: 'waiting', label: 'No steps yet' },
  { value: 'running', label: 'Running' }, { value: 'failed', label: 'Failed' }, { value: 'passed', label: 'Passed' },
];

function elapsed(seconds: number) {
  const pad = (n: number) => String(n).padStart(2, '0');
  return Math.floor(seconds / 60) + ':' + pad(seconds % 60);
}

function useDirectory(refresh: number) {
  const [data, setData] = useState<{ feeds: Feed[]; at: number; message: string }>({
    feeds: [], at: 0, message: 'Loading shared sessions…',
  });
  useEffect(() => {
    let request: AbortController | null = null;
    let timer: number;
    function reset() {
      clearTimeout(timer);
      request?.abort();
      request = null;
    }
    async function load() {
      reset();
      if (document.hidden) {
        setData({ feeds: [], at: 0, message: 'Paused' });
        return;
      }
      const pending = new AbortController();
      request = pending;
      try {
        const reply = await fetch('/api/account/live', {
          cache: 'no-store', redirect: 'error', signal: AbortSignal.any([pending.signal, AbortSignal.timeout(5000)]),
        });
        if (request !== pending) return;
        if (reply.status === 401 || reply.status === 403) {
          setData({ feeds: [], at: 0, message: 'Sign in with a team account to view shared sessions.' });
          return;
        }
        if (!reply.ok) throw Error();
        const feeds = directory(await reply.json());
        if (request !== pending) return;
        setData({ feeds, at: Date.now(), message: '' });
      } catch {
        if (request !== pending) return;
        setData({ feeds: [], at: 0, message: 'Live Grid unavailable. Retrying…' });
      }
      timer = window.setTimeout(load, 4000);
    }
    void load();
    document.addEventListener('visibilitychange', load);
    window.addEventListener('pageshow', load);
    window.addEventListener('pagehide', reset);
    return () => {
      reset();
      document.removeEventListener('visibilitychange', load);
      window.removeEventListener('pageshow', load);
      window.removeEventListener('pagehide', reset);
    };
  }, [refresh]);
  return data;
}

export function LiveGrid({ refresh }: { refresh: number }) {
  const { feeds, at, message } = useDirectory(refresh);
  const [words, search] = useState('');
  const [state, filter] = useState('');
  const [platform, choose] = useState('');
  const [selected, inspect] = useState<string | null>(null);
  const [visible, update] = useState<Set<string>>(new Set());
  const [now, tick] = useState(Date.now);
  const root = useRef<HTMLDivElement>(null);
  const tiles = useRef<HTMLDivElement>(null);
  const lostFocus = useRef(false);
  const trackDetail = useCallback((item: HTMLElement | null) => {
    if (!item) return;
    // Ref cleanup runs while the disappearing preview still contains the focused control.
    return () => { lostFocus.current = item.contains(document.activeElement); };
  }, []);
  const detail = feeds.find(feed => feed.id === selected);
  const platforms = [...new Set(feeds.map(feed => feed.platform).concat(platform).filter(Boolean))].sort();
  const shown = detail ? [detail] : feeds.filter(feed => matching(feed, words, platform, state));
  const ids = shown.map(feed => feed.id);
  const key = ids.join(',');
  const active = visibleFeeds(ids, visible, selected);
  const offset = Math.max(0, Math.floor((now - at) / 1000));
  useEffect(() => {
    if (!feeds.length) return;
    const timer = window.setInterval(() => tick(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [feeds.length]);
  useLayoutEffect(() => {
    if (selected && !detail) {
      inspect(null);
      if (lostFocus.current && document.activeElement === document.body && !document.querySelector('dialog[open], [role="menu"]')) {
        root.current?.focus({ preventScroll: true });
      }
    }
  }, [selected, detail]);
  useLayoutEffect(() => {
    let stopped = false;
    const observer = new IntersectionObserver(entries => {
      if (stopped) return;
      update(old => {
        const next = new Set(old);
        for (const entry of entries) {
          const id = (entry.target as HTMLElement).dataset.preview!;
          if (entry.isIntersecting) next.add(id);
          else next.delete(id);
        }
        return next;
      });
    });
    const current = new Set(key.split(','));
    update(old => new Set([...old].filter(id => current.has(id))));
    tiles.current?.querySelectorAll('[data-preview]').forEach(tile => observer.observe(tile));
    return () => { stopped = true; observer.disconnect(); };
  }, [key]);
  return <div className="flex min-w-0 flex-col gap-3" ref={root} tabIndex={-1} onKeyDown={event => {
    if (selected && event.key === 'Escape' && !event.defaultPrevented) {
      event.preventDefault();
      tiles.current?.querySelector('button')?.focus();
      inspect(null);
    }
  }}>
    {!detail && <div role="search" aria-label="Live Grid" className="flex flex-wrap gap-2">
      <SearchField className="basis-44" value={words} onChange={s => search(s.slice(0, 200))} ariaLabel="Find a shared device or Mac" placeholder="Device or Mac" />
      <Choice value={platform} onValueChange={choose} ariaLabel="Filter shared platforms"
        options={[{ value: '', label: 'All platforms' }, ...platforms.map(value => ({ value, label: value }))]} />
      <Choice value={state} onValueChange={filter} ariaLabel="Filter latest step" options={states} />
    </div>}
    <p className="text-xs text-secondary" role="status">{message || (!feeds.length
      ? 'No shared sessions. To appear here, start Fleet MCP with --allow-devices --share-live --live-grid.'
      : !shown.length ? 'No matching shared sessions.' : detail ? 'Read-only Watch · Press Escape to return to the grid.'
      : shown.length + ' shared · Up to four visible previews at once. Open a device to see its activity.')}</p>
    <div ref={tiles} role="list" className={'grid gap-4 ' + (detail ? 'grid-cols-1' : 'grid-cols-[repeat(auto-fit,minmax(min(100%,16rem),1fr))]')}>
      {shown.map(feed => <section key={feed.id} ref={detail ? trackDetail : undefined}
        role="listitem" className="fleet-card min-w-0 overflow-hidden" data-preview={feed.id}>
        <div className="flex items-center justify-between gap-2 p-3">
          <div className="min-w-0 wrap-anywhere">
            <h2 className="font-medium">{feed.device}</h2>
            <p className="text-xs text-secondary tabular-nums">{feed.host} · {feed.platform} · {elapsed(feed.elapsed + offset)}</p>
            {(feed.owner || feed.remaining != null) && <p className="text-xs tabular-nums">
              {[feed.owner, feed.remaining != null && elapsed(Math.max(0, feed.remaining - offset)) + ' remaining'].filter(Boolean).join(' · ')}
            </p>}
          </div>
          <Button hub size="sm" variant="outline" data-list-item="main" aria-label={detail ? 'Back to grid' : 'Watch ' + feed.device + ' on ' + feed.host}
            onClick={() => inspect(detail ? null : feed.id)}>{detail ? 'Back' : 'Watch'}</Button>
        </div>
        {active.includes(feed.id)
          ? <GridPreview id={feed.id} device={feed.device} platform={feed.platform}
              inspect={!!detail} latest={feed.latest} age={feed.age === null ? null : feed.age + offset} />
          : <div className="grid h-64 place-content-center bg-muted/60 text-xs text-secondary">{visible.has(feed.id) ? 'Open Watch to preview' : 'Preview paused'}</div>}
      </section>)}
    </div>
  </div>;
}
