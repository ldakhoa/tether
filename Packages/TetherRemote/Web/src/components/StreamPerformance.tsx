import { useEffect, useLayoutEffect, useState } from 'react';
import { X } from 'lucide-react';
import { streamLatency } from '../lib/streamLatency.ts';

function milliseconds(value?: number) {
  return value === undefined ? '–' : `${value.toFixed(1)} ms`;
}

interface PerformanceProps {
  streamId: number | null;
  decoder?: string;
  bottomInspector: boolean;
}

export function StreamPerformance({ streamId, decoder, bottomInspector }: PerformanceProps) {
  const [open, setOpen] = useState(() => new URLSearchParams(location.search).get('perf') === '1');
  const [stats, setStats] = useState(() => streamLatency?.summary('live'));
  const active = open ? streamId : null;

  useEffect(() => {
    function toggle(event: KeyboardEvent) {
      if (event.code !== 'KeyP' || !event.ctrlKey || !event.shiftKey || event.altKey || event.metaKey || event.isComposing) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (!event.repeat) setOpen((shown) => !shown);
    }
    window.addEventListener('keydown', toggle, true);
    return () => window.removeEventListener('keydown', toggle, true);
  }, []);

  useLayoutEffect(() => {
    if (!streamLatency) return;
    const recorder = streamLatency;
    recorder.select(active);
    setStats(recorder.summary('live'));
    if (active === null) return;
    const timer = setInterval(() => setStats(recorder.summary('live')), 1000);
    return () => {
      clearInterval(timer);
      recorder.select(null);
    };
  }, [active]);

  if (!open || !stats || !streamLatency) return null;
  return (
    <aside aria-label="Stream performance"
      className={`mac-popover fixed right-3 z-40 w-[min(296px,calc(100vw-24px))] p-3 text-[12px] text-primary ${bottomInspector ? 'bottom-3' : 'top-14'}`}>
      <div className="flex items-center gap-2">
        <h2 className="font-semibold grow">Stream Performance</h2>
        <span className="text-secondary">{decoder}</span>
        <button type="button" className="capsule-button" aria-label="Hide Stream Performance" onClick={() => setOpen(false)}>
          <X className="size-3.5" aria-hidden />
        </button>
      </div>
      {active === null ? <p className="mt-2 text-secondary">Open a single device to measure its stream.</p> : <>
        <table className="w-full my-2 tabular-nums text-right">
          <thead className="text-secondary"><tr><th className="text-left">Latency</th><th>p50</th><th>p95</th></tr></thead>
          <tbody>
            <tr><th scope="row" className="text-left font-normal">Capture to receive</th>
              <td>{milliseconds(stats.captureToReceiveMs?.median)}</td><td>{milliseconds(stats.captureToReceiveMs?.p95)}</td></tr>
            <tr><th scope="row" className="text-left font-normal">Receive to decode</th>
              <td>{milliseconds(stats.receiveToDecodeMs?.median)}</td><td>{milliseconds(stats.receiveToDecodeMs?.p95)}</td></tr>
            <tr><th scope="row" className="text-left font-normal">Decode to draw</th>
              <td>{milliseconds(stats.decodeToDrawMs?.median)}</td><td>{milliseconds(stats.decodeToDrawMs?.p95)}</td></tr>
            <tr className="border-t border-separator"><th scope="row" className="text-left font-normal">Receive to draw</th>
              <td>{milliseconds(stats.receiveToDrawMs?.median)}</td><td>{milliseconds(stats.receiveToDrawMs?.p95)}</td></tr>
            <tr><th scope="row" className="text-left font-normal">Capture to draw</th>
              <td>{milliseconds(stats.captureToDrawMs?.median)}</td><td>{milliseconds(stats.captureToDrawMs?.p95)}</td></tr>
          </tbody>
        </table>
        <p className="text-secondary">{stats.frames} frames · {stats.synchronizedFrames} with clock sync</p>
        <div className="mt-2 flex justify-end">
          <button type="button" className="push-button" disabled={!stats.frames}
            onClick={() => console.info('[latency]', { decoder, ...streamLatency?.summary('session') })}>
            Log Latency Summary
          </button>
        </div>
      </>}
    </aside>
  );
}
