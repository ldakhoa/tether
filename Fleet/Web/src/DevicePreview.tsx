import { Eye } from 'lucide-react';
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { HubRefusal, message } from './hubRequest.ts';
import { readPreview } from './devicePreview.ts';

function Still({ host, device, label, close }: { host: string; device: string; label: string; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const frame = useRef<HTMLCanvasElement>(null);
  const heading = useId();
  const [attempt, refresh] = useState(0);
  const [failure, fail] = useState<{ text: string; status?: number }>();
  const [ready, show] = useState(false);
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => sheet.close();
  }, []);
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
    void paint();
    return () => {
      clear();
      document.removeEventListener('visibilitychange', hide);
      window.removeEventListener('pagehide', hide);
    };
  }, [host, device, attempt, close]);
  const refused = failure?.status === 401 || failure?.status === 403;
  return <dialog ref={dialog} aria-labelledby={heading} onCancel={close}
    className="max-h-[90dvh] w-[min(370px,92vw)] overflow-y-auto border border-border p-4 text-foreground wrap-anywhere">
    <h2 id={heading} className="font-medium">{label}</h2>
    <p className="my-2 text-xs text-secondary">This still can be up to a minute old.</p>
    {!ready && !failure && <p role="status">Loading preview…</p>}
    {failure && <p role={failure.status === 409 ? 'status' : 'alert'}>{failure.text}</p>}
    <canvas className="mx-auto max-h-[55dvh] max-w-full object-contain" hidden={!ready} ref={frame} role="img" aria-label={label} />
    <div className="mt-4 flex flex-wrap justify-end gap-2">
      {!refused && <Button hub variant="outline" disabled={!failure && !ready} onClick={() => refresh(n => n + 1)}>{failure ? 'Retry' : 'Refresh'}</Button>}
      <Button onClick={close}>Close</Button>
    </div>
  </dialog>;
}

export function DevicePreview({ source, label }: { source: { host: string; device: string }; label: string }) {
  const [open, toggle] = useState(false);
  const close = useCallback(() => toggle(false), []);
  return <>
    <Button hub variant="ghost" size="icon-sm" aria-haspopup="dialog" aria-label={'Preview ' + label} onClick={() => toggle(true)}>
      <Eye size={15} aria-hidden />
    </Button>
    {open && <Still {...source} label={label} close={close} />}
  </>;
}
