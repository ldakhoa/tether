import { Button } from './components/ui/button.tsx';
import { Activity, ArrowDownToLine, ChevronDown, ChevronUp, CircleCheck, CircleDashed, CircleHelp, CircleX, Copy, Download } from 'lucide-react';
import { useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import { createRoot } from 'react-dom/client';
import { LiveStore } from '../../../Packages/TetherWebShared/liveStore.ts';

interface FailureTarget {
  id: string;
  step?: number;
}

export interface Timeline {
  note: string;
  received: number;
  targets?: FailureTarget[];
  failure?: FailureTarget;
  groups: Array<{
    id: string;
    title: string;
    collapsed?: boolean;
    result?: { status: 'running' | 'passed' | 'failed' | 'unknown'; label: string };
    file?: { copy: () => Promise<void>; download: () => void };
    notice?: string;
    rows: Array<{ step: number; label: string; status: 'running' | 'passed' | 'failed' | 'unknown'; outcome: string }>;
  }>;
}

declare function connectWatchDashboard(draw: (timeline: Timeline) => void): void;

export function WatchActivity({ store, container }: { store: LiveStore<Timeline>; container: HTMLElement }) {
  const { groups, note, received, failure, targets: history } = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const targets = history ?? (failure ? [failure] : []);
  const [pausedAt, setPausedAt] = useState<number | null>(null);
  const [selected, setSelected] = useState<FailureTarget | null>(null);
  const focused = useRef<HTMLElement | null>(null);
  const position = targets.findIndex(target => target.id === selected?.id && target.step === selected.step);
  const previous = targets[position < 0 ? targets.length - 1 : position - 1];
  const next = targets[position + 1];
  const latest = targets.at(-1);
  const reviewing = position >= 0;
  useLayoutEffect(() => {
    const track = () => {
      const following = container.scrollHeight - container.clientHeight - container.scrollTop < 8;
      if (!reviewing) setPausedAt(previous => following ? null : previous ?? store.getSnapshot().received);
    };
    container.addEventListener('scroll', track);
    const resize = new ResizeObserver(track);
    resize.observe(container);
    return () => {
      container.removeEventListener('scroll', track);
      resize.disconnect();
    };
  }, [container, store, reviewing]);
  useLayoutEffect(() => {
    if (focused.current && !focused.current.isConnected) {
      focused.current = null;
      if (document.activeElement === document.body && document.hasFocus()) {
        const summary = reviewing && selected
          ? container.querySelector<HTMLElement>(`details[data-flow="${selected.id}"] summary`) : null;
        (summary ?? container).focus({ preventScroll: true });
        if (summary) {
          focused.current = summary;
          summary.scrollIntoView({ block: 'center' });
        }
      }
    }
    if (reviewing) return;
    if (selected !== null) setSelected(null);
    if (pausedAt === null) container.scrollTop = container.scrollHeight;
    else if (container.scrollHeight <= container.clientHeight) setPausedAt(null);
  }, [container, groups, pausedAt, reviewing, selected]);
  const jumpToFailure = (failure?: FailureTarget) => {
    if (!failure) return;
    const group = container.querySelector<HTMLDetailsElement>(`details[data-flow="${failure.id}"]`);
    if (!group) return;
    group.open = true;
    const target = group.querySelector<HTMLElement>(`[data-step="${failure.step}"]`) ?? group.querySelector('summary')!;
    focused.current = target;
    target.focus({ preventScroll: true });
    const heading = container.querySelector('.watch-heading')!.getBoundingClientRect();
    container.scrollTop += target.getBoundingClientRect().top - heading.bottom - 8;
    setSelected(failure);
    setPausedAt(previous => previous ?? received);
  };
  const unseen = received - (pausedAt ?? received);
  return <>
    <div className="watch-heading">
      <div className="flex h-7 items-center gap-1">
        <h2 className="mr-auto flex items-center gap-2"><Activity size={15} className="text-accent-text" aria-hidden />Agent Activity</h2>
        {pausedAt !== null && <Button variant="outline" size="sm" aria-label="Jump to latest step" title="Jump to latest step"
          onClick={() => {
            container.focus({ preventScroll: true });
            focused.current = null;
            setSelected(null);
            setPausedAt(null);
          }}>
          <ArrowDownToLine size={13} aria-hidden />{unseen ? `${unseen > 99 ? '99+' : unseen} new` : 'Latest'}
        </Button>}
      </div>
      {latest && <div role="group" aria-label="Review failures" className="mt-1 flex items-center gap-1">
        <Button variant="ghost" size="sm" className="-ml-2 mr-auto" aria-label="Jump to last failure" title="Jump to last failure"
          onClick={() => jumpToFailure(latest)}>
          <CircleX size={14} aria-hidden className="watch-failure" />
          <span className="tabular-nums">{!history ? 'Last failure' : reviewing
            ? `Failure ${position + 1} of ${targets.length}`
            : `${targets.length} ${targets.length === 1 ? 'failure' : 'failures'}`}</span>
        </Button>
        {targets.length > 1 && <>
          <Button variant="ghost" size="icon-sm" disabled={!previous} aria-label="Previous failure" title="Previous failure"
            onClick={() => jumpToFailure(previous)}><ChevronUp size={15} aria-hidden /></Button>
          <Button variant="ghost" size="icon-sm" disabled={!next} aria-label="Next failure" title="Next failure"
            onClick={() => jumpToFailure(next)}><ChevronDown size={15} aria-hidden /></Button>
        </>}
      </div>}
      <p>{note}</p>
    </div>
    {!groups.length && <p className="watch-empty">No steps received yet.</p>}
    {groups.map(({ id, title, rows, collapsed, result, file, notice }) => <details key={id} data-flow={id}
      open={!collapsed || targets[position]?.id === id}
      onKeyDown={event => {
        if (!reviewing || targets[position].id !== id || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey ||
          event.defaultPrevented || event.nativeEvent.isComposing || !(event.target instanceof HTMLElement) ||
          !event.target.matches('summary, [data-step]')) return;
        const destination = event.key === 'ArrowUp' ? previous : event.key === 'ArrowDown' ? next : undefined;
        if (!destination) return;
        event.preventDefault();
        jumpToFailure(destination);
      }}>
      <summary>{title}{result && <span className="watch-result" data-status={result.status}>{result.label}</span>}</summary>
      {rows.map(row => {
        const Symbol = { failed: CircleX, passed: CircleCheck, unknown: CircleHelp, running: CircleDashed }[row.status];
        return <div key={row.step} className="watch-step" data-step={row.step} data-status={row.status} tabIndex={-1}>
          <span className="min-w-5 text-right text-xs text-secondary tabular-nums">{row.step}.</span>
          <span>{row.label}</span>
          <small className="flex items-center gap-1"><Symbol size={12} aria-hidden />{row.outcome}</small>
        </div>;
      })}
      {file && <div className="watch-export">
        <Button variant="outline" size="sm" onClick={file.copy}><Copy size={13} aria-hidden />Copy YAML</Button>
        <Button variant="outline" size="sm" onClick={file.download}><Download size={13} aria-hidden />Download</Button>
        <small role="status">{notice}</small>
      </div>}
    </details>)}
  </>;
}

export function mountActivity(container: HTMLElement) {
  container.tabIndex = 0;
  const store = new LiveStore<Timeline>({ groups: [], note: '', received: 0, targets: [] });
  connectWatchDashboard(snapshot => store.set(snapshot));
  createRoot(container).render(<WatchActivity store={store} container={container} />);
}
