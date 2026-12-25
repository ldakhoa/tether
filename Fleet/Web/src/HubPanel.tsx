import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Button } from './components/ui/button.tsx';
import { useHubRecovered } from './hubHooks.ts';
import { HubRefusal, hubRequest, message } from './hubRequest.ts';

type Read<T> = { value: T; error?: never } | { value?: never; error: Error } | null;

export function useHubRead<T>(path: string, refresh: number, interval: number | ((value: T) => number) = 0) {
  const [read, show] = useState<{ path: string; result: Read<T> }>();
  const [attempt, retry] = useState(0);
  const reload = useCallback(() => retry(n => n + 1), []);
  useHubRecovered(reload);
  useEffect(() => {
    let pending: AbortController | undefined;
    let timer: number;
    function pause() {
      clearTimeout(timer);
      pending?.abort();
    }
    async function load() {
      pause();
      if (document.hidden) return;
      const request = new AbortController();
      pending = request;
      try {
        const value = await hubRequest<T>(path, { signal: request.signal });
        if (request.signal.aborted) return;
        show({ path, result: { value } });
        const delay = typeof interval === 'function' ? interval(value) : interval;
        if (delay) timer = window.setTimeout(load, delay);
      } catch (error) {
        if (!request.signal.aborted) show({ path, result: { error: error instanceof Error ? error : Error(message(error)) } });
      }
    }
    void load();
    document.addEventListener('visibilitychange', load);
    window.addEventListener('pagehide', pause);
    window.addEventListener('pageshow', load);
    return () => {
      pause();
      document.removeEventListener('visibilitychange', load);
      window.removeEventListener('pagehide', pause);
      window.removeEventListener('pageshow', load);
    };
  }, [path, refresh, attempt, interval]);
  return { result: read?.path === path ? read.result : null, reload };
}

export function HubPanel<T>({ read, label, children }: {
  read: ReturnType<typeof useHubRead<T>>; label: string; children: (value: T) => ReactNode;
}) {
  const { result, reload } = read;
  if (!result) return <p className="p-3 text-secondary" role="status">Loading {label}…</p>;
  if (result.error) {
    const refused = result.error instanceof HubRefusal && [401, 403].includes(result.error.status);
    return <div className="flex flex-wrap items-center gap-2 p-3 wrap-anywhere" role="alert">
      <span className="text-error">{result.error.message}</span>
      {!refused && <Button variant="outline" onClick={reload}>Retry</Button>}
    </div>;
  }
  return children(result.value);
}

export function ConfirmChange({ title, action, children, close, confirm, disabled, destructive = true }: {
  title: string; action: string; children: ReactNode; close: () => void; confirm: () => Promise<void>;
  disabled?: boolean; destructive?: boolean;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const [pending, setPending] = useState(false);
  const [failure, fail] = useState('');
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    const trigger = document.activeElement;
    sheet.showModal();
    return () => {
      sheet.close();
      if (trigger instanceof HTMLElement && trigger.isConnected) trigger.focus({ preventScroll: true });
    };
  }, []);
  return <dialog ref={dialog} aria-labelledby={id} aria-describedby={id + '-impact'}
    onCancel={event => { event.preventDefault(); if (!pending) close(); }}
    className="max-h-[85dvh] w-[min(440px,92vw)] overflow-y-auto border border-border p-5 text-foreground wrap-anywhere">
    <h2 id={id} className="font-semibold">{title}</h2>
    <div inert={pending || !!failure} id={id + '-impact'} className="mt-3 grid min-w-0 gap-3">{children}</div>
    {failure && <p role="alert" className="mt-3 text-error">{failure}</p>}
    <div className="mt-5 flex flex-wrap justify-end gap-2">
      <Button variant="outline" disabled={pending} onClick={close}>{failure ? 'Close' : 'Go back'}</Button>
      {!failure && <Button hub disabled={pending || disabled}
        className={destructive ? 'bg-destructive text-white hover:bg-destructive/90' : undefined}
        onClick={async () => {
          if (pending) return;
          setPending(true);
          try { await confirm(); close(); }
          catch (error) { fail(message(error)); }
          finally { setPending(false); }
        }}>{pending ? 'Working…' : action}</Button>}
    </div>
  </dialog>;
}
