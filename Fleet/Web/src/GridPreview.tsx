import { useLayoutEffect, useRef, useState } from 'react';
import { LiveStore } from '../../../Packages/TetherWebShared/liveStore.ts';
import { paintGridFrame } from './gridFrame.ts';
import { WatchActivity, type Timeline } from './WatchActivity.tsx';
import { activity, timeline, type Step } from './grid.ts';

const empty: Timeline = { note: 'Waiting for activity.', received: 0, groups: [] };

function Inspector({ store }: { store: LiveStore<Timeline> }) {
  const [container, attach] = useState<HTMLDivElement | null>(null);
  return <div ref={attach} tabIndex={0} aria-label="Agent Activity" role="region"
    className="max-h-[55dvh] min-h-40 overflow-y-auto border-t border-separator px-3 text-sm [&_summary]:cursor-pointer [&_summary]:py-2">
    {container && <WatchActivity store={store} container={container} />}
  </div>;
}

function mark(ctx: CanvasRenderingContext2D, step: Step, screen: ReturnType<typeof paintGridFrame>) {
  if (!step.point) return;
  const { width, height } = screen;
  ctx.save();
  ctx.translate(screen.x, screen.y);
  const x = step.point[0] * width, y = step.point[1] * height;
  const unit = Math.max(2, Math.min(width, height) / 90);
  ctx.lineWidth = unit;
  ctx.lineCap = 'round';
  ctx.fillStyle = '#1976e5';
  ctx.strokeStyle = '#fff';
  if (step.end) {
    ctx.beginPath();
    ctx.moveTo(x, y);
    ctx.lineTo(step.end[0] * width, step.end[1] * height);
    ctx.stroke();
  }
  ctx.beginPath();
  ctx.arc(x, y, 2 * unit, 0, 2 * Math.PI);
  ctx.fill();
  ctx.stroke();
  ctx.restore();
}

// At most one decode in flight, one pending frame, and one displayed bitmap.
// A stopped connection cannot paint even if its decode completes much later.
function watch(id: string, device: string, platform: string, canvas: HTMLCanvasElement, store: LiveStore<Timeline>,
  status: (text: string) => void, action: (step: Step | null) => void) {
  const context = canvas.getContext('2d')!;
  const url = new URL('/api/grid/' + id, location.href);
  url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const socket = new WebSocket(url);
  let closed = false, live = false, decoding = false;
  let pictureVersion = 0;
  let current: ImageBitmap | undefined;
  let pending: Blob | undefined;
  let marker: Step | undefined;
  let timer: number | undefined;
  const steps = new Map<string, Step>();
  const deadline = window.setTimeout(() => stop('Connection timed out'), 8000);
  function stop(reason = '') {
    if (closed) return;
    closed = true;
    clearTimeout(timer);
    clearTimeout(deadline);
    socket.onmessage = socket.onerror = socket.onclose = null;
    socket.close();
    current?.close();
    current = pending = marker = undefined;
    canvas.width = canvas.height = 1;
    steps.clear();
    store.set(empty);
    action(null);
    status(reason);
  }
  function paint() {
    if (!current || closed) return;
    const screen = paintGridFrame(context, current, device, platform);
    if (marker) mark(context, marker, screen);
  }
  async function decode() {
    if (decoding) return;
    decoding = true;
    try {
      while (pending && !closed) {
        const next = pending;
        const version = pictureVersion;
        pending = undefined;
        const bitmap = await createImageBitmap(next).catch(() => null);
        if (closed || version !== pictureVersion) { bitmap?.close(); continue; }
        if (!bitmap) return stop('Frame unavailable');
        current?.close();
        current = bitmap;
        paint();
        status('Live');
      }
    } catch { stop('Frame unavailable'); }
    finally { decoding = false; }
  }
  socket.onclose = () => stop('Disconnected');
  socket.onerror = () => stop('Connection unavailable');
  socket.onmessage = ({ data }) => {
    if (closed) return;
    if (data instanceof Blob) {
      if (live) { pending = data; void decode(); }
      return;
    }
    let event;
    try { event = JSON.parse(data); } catch { return; }
    if (event?.state === 'ended') return stop('Share ended');
    if (event?.state === 'full') return stop('Viewer limit reached');
    if (event?.state === 'live') {
      clearTimeout(deadline);
      live = true;
      status('Waiting for a frame');
      return;
    }
    if (!live) return;
    if (event?.state === 'stalled') {
      // Only a subsequent live notice and fresh picture can clear the pause.
      live = false;
      pending = undefined;
      pictureVersion++;
      status('Waiting for updates');
      return;
    }
    if (event?.state === 'lagged') {
      steps.clear();
      store.set({ ...empty, note: 'Some steps were missed.' });
      marker = undefined;
      action(null);
      paint();
      return;
    }
    const step = activity(event);
    if (!step) return;
    store.set(timeline(steps, step, store.getSnapshot().received));
    action(step);
    if (step.point) {
      marker = step;
      paint();
      clearTimeout(timer);
      timer = window.setTimeout(() => { marker = undefined; paint(); }, 800);
    }
  };
  return stop;
}

export function GridPreview({ id, device, platform, inspect, latest, age }: {
  id: string; device: string; platform: string; inspect: boolean; latest: Step | null; age: number | null;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [store] = useState(() => new LiveStore<Timeline>(empty));
  const [state, setState] = useState('Connecting…');
  const [event, setEvent] = useState<{ step: Step; at: number } | null>(null);
  const [retry, setRetry] = useState(0);
  useLayoutEffect(() => {
    setState('Connecting…');
    const stop = watch(id, device, platform, canvas.current!, store, setState, step => setEvent(step ? { step, at: Date.now() } : null));
    const hide = () => { if (document.hidden) stop(); };
    document.addEventListener('visibilitychange', hide);
    window.addEventListener('pagehide', stopOnExit);
    function stopOnExit() { stop(); }
    return () => {
      document.removeEventListener('visibilitychange', hide);
      window.removeEventListener('pagehide', stopOnExit);
      stop();
    };
  }, [id, device, platform, retry, store]);
  const connected = state === 'Live' || state === 'Waiting for a frame' || state === 'Waiting for updates';
  const step = connected ? event?.step ?? latest : null;
  const seconds = event ? Math.max(0, Math.floor((Date.now() - event.at) / 1000)) : age;
  return <>
    <div className={'relative flex items-center justify-center bg-muted/60 ' + (inspect ? 'h-[min(60dvh,620px)]' : 'h-64')}>
      <canvas ref={canvas} width={1} height={1} className="h-full w-full object-contain" aria-label="Read-only device screen" />
      {state !== 'Live' && <span className="absolute rounded bg-popover px-2 py-1 text-xs text-secondary">{state}</span>}
    </div>
    <div className="flex min-h-10 flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs tabular-nums">
      {step ? <span className={step.status === 'failed' ? 'text-destructive' : ''}>{step.label} · {step.status}</span>
        : <span className="text-secondary">{connected ? 'No steps yet' : state}</span>}
      {step && seconds !== null && <span className="text-secondary">Step updated {seconds}s ago</span>}
      {!connected && state !== 'Share ended' && state !== 'Connecting…' &&
        <button className="fleet-inline-link text-accent-text" onClick={() => setRetry(n => n + 1)}>Retry</button>}
    </div>
    {inspect && connected && <Inspector store={store} />}
  </>;
}
