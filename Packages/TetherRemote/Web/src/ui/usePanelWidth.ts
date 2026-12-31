import { useCallback, useState, type PointerEvent as ReactPointerEvent } from 'react';

const bounds = {
  sidebar: { min: 200, max: 380, initial: 248 },
  inspector: { min: 272, max: 480, initial: 304 },
};

function readClampedWidth(key: string, fallback: number, min: number, max: number) {
  try {
    const raw = Number(localStorage.getItem(key));
    return Number.isFinite(raw) && raw >= min && raw <= max ? raw : fallback;
  } catch {
    return fallback;
  }
}

export function usePanelWidth(side: keyof typeof bounds, storageKey: string) {
  const { min, max, initial } = bounds[side];
  const [width, setWidth] = useState(() => readClampedWidth(storageKey, initial, min, max));

  const startResize = useCallback((event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || !event.isPrimary) return;
    event.preventDefault();
    // Keep the drag on the handle even when the pointer crosses an iframe.
    event.currentTarget.setPointerCapture(event.pointerId);
    const startX = event.clientX;
    const pointerId = event.pointerId;

    let next = width;
    let frame = 0;
    const onMove = (moveEvent: globalThis.PointerEvent) => {
      if (moveEvent.pointerId !== pointerId) return;
      const delta = side === 'sidebar' ? moveEvent.clientX - startX : startX - moveEvent.clientX;
      next = Math.min(max, Math.max(min, Math.round(width + delta)));
      if (!frame) frame = requestAnimationFrame(() => {
        frame = 0;
        setWidth(next);
      });
    };
    const onUp = (event: globalThis.PointerEvent) => {
      if (event.pointerId !== pointerId) return;
      cancelAnimationFrame(frame);
      setWidth(next);
      try { localStorage.setItem(storageKey, String(next)); } catch { /* ignore */ }
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      window.removeEventListener('lostpointercapture', onUp);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
    window.addEventListener('lostpointercapture', onUp);
  }, [side, storageKey, width, min, max]);

  return [width, startResize] as const;
}
