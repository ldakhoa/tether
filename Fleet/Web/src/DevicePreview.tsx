import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { HubRefusal, message } from './hubRequest.ts';
import { readPreview, previewAvailable, type Preview } from './devicePreview.ts';
import type { FleetView } from './dashboard.ts';

export function DevicePreview({ selection, groups, close }: {
  selection: Preview; groups: FleetView['groups']; close: () => void;
}) {
  const { host, device, label, trigger } = selection;
  const available = previewAvailable(groups, selection);
  const dialog = useRef<HTMLDialogElement>(null);
  const frame = useRef<HTMLCanvasElement>(null);
  const heading = useId();
  const [attempt, refresh] = useState(0);
  const [failure, fail] = useState<{ text: string; status?: number }>();
  const [ready, show] = useState(false);
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => {
      sheet.close();
      if (!trigger.isConnected) document.querySelector<HTMLElement>('.fleet-devices h1')?.focus();
    };
  }, [trigger]);
  useEffect(() => {
    const request = new AbortController();
    const canvas = frame.current!;
    const clear = () => {
      request.abort();
      canvas.width = 0;
    };
    function hide() {
      if (document.hidden) { clear(); close(); }
    }
    document.addEventListener('visibilitychange', hide);
    window.addEventListener('pagehide', hide);
    async function paint() {
      show(false);
      fail(undefined);
      try {
        const image = await readPreview(host, device, request.signal);
        const bitmap = await createImageBitmap(image);
        try {
          if (request.signal.aborted) return;
          const context = canvas.getContext('2d');
          if (!context || Math.max(bitmap.width, bitmap.height) > 320) throw Error('This preview cannot be displayed.');
          canvas.width = bitmap.width;
          canvas.height = bitmap.height;
          context.drawImage(bitmap, 0, 0);
          show(true);
        } finally { bitmap.close(); }
      } catch (error) {
        if (!request.signal.aborted) fail({ text: message(error), status: error instanceof HubRefusal ? error.status : undefined });
      }
    }
    if (available) void paint();
    else show(false);
    return () => {
      clear();
      document.removeEventListener('visibilitychange', hide);
      window.removeEventListener('pagehide', hide);
    };
  }, [host, device, attempt, close, available]);
  const refused = failure?.status === 401 || failure?.status === 403;
  return <dialog ref={dialog} aria-labelledby={heading} onCancel={close}
    className="max-h-[90dvh] w-[min(370px,92vw)] overflow-y-auto border border-border p-4 text-foreground wrap-anywhere">
    <h2 id={heading} className="font-medium">{label}</h2>
    {available ? <p className="my-2 text-xs text-secondary">This still can be up to a minute old.</p>
      : <p className="mt-2" role="status">This device is no longer available for preview.</p>}
    {available && !ready && !failure && <p role="status">Loading preview…</p>}
    {available && failure && <p role={failure.status === 409 ? 'status' : 'alert'}>{failure.text}</p>}
    <canvas className="mx-auto max-h-[55dvh] max-w-full object-contain" hidden={!available || !ready} ref={frame} role="img" aria-label={label} />
    <div className="mt-4 flex flex-wrap justify-end gap-2">
      {available && !refused && <Button hub variant="outline" disabled={!failure && !ready} onClick={() => refresh(n => n + 1)}>{failure ? 'Retry' : 'Refresh'}</Button>}
      <Button onClick={close}>Close</Button>
    </div>
  </dialog>;
}
