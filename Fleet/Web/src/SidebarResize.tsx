import { useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';

const maximum = 360;
const railWidth = 64;

interface SidebarMode {
  compact: boolean;
  preview: (compact: boolean | null) => void;
  commit: (compact: boolean) => void;
}

function readWidth(key: string, minimum: number) {
  try {
    const value = Number(localStorage.getItem(key));
    if (Number.isInteger(value) && value >= minimum && value <= maximum) return value;
  } catch {}
  return null;
}

function subscribeToResize(notify: () => void) {
  window.addEventListener('resize', notify);
  return () => window.removeEventListener('resize', notify);
}

export function SidebarResize(mode: SidebarMode) {
  const viewport = useSyncExternalStore(subscribeToResize, () => window.innerWidth);
  return <ResizeHandle name="sidebar" controls="fleet-shell" target={document.body} minimum={188} mode={mode}
    available={viewport / 3} initial={Math.max(200, Math.min(244, viewport / 5))} />;
}

export function AppsResize() {
  const catalog = document.getElementById('catalog')!;
  const [space, setSpace] = useState(() => catalog.clientWidth);
  useLayoutEffect(() => {
    const observer = new ResizeObserver(() => setSpace(catalog.clientWidth));
    observer.observe(catalog);
    return () => observer.disconnect();
  }, [catalog]);
  // Leave room for the release list even when the outer sidebar is resized.
  return <ResizeHandle name="apps" controls="apps-panel" target={catalog} minimum={152}
    available={space - 460} initial={Math.max(168, Math.min(220, space * 0.22))} />;
}

function ResizeHandle({ name, controls, target, minimum, available, initial, mode }: {
  name: 'sidebar' | 'apps'; controls: string; target: HTMLElement;
  minimum: number; available: number; initial: number; mode?: SidebarMode;
}) {
  const key = `tether.fleet.${name}Width`;
  const property = `--fleet-${name}-width`;
  const label = name === 'apps' ? 'Apps column' : 'sidebar';
  const [preferred, setPreferred] = useState(() => readWidth(key, minimum));
  const drag = useRef<{ x: number; width: number; pointer: number } | null>(null);
  const [preview, setPreview] = useState<number | null>(null);
  const limit = Math.max(minimum, Math.min(maximum, Math.floor(available)));
  const clamp = (value: number) => Math.max(minimum, Math.min(limit, Math.round(value)));
  const width = clamp(preview ?? preferred ?? initial);
  const visible = mode?.compact ? railWidth : width;
  // The sidebar's CSS tracks the viewport even before its resize event.
  const override = mode ? preview ?? preferred : width;
  useLayoutEffect(() => {
    if (override !== null) target.style.setProperty(property, override + 'px');
    return () => { target.style.removeProperty(property); };
  }, [target, property, override]);

  function save(value: number | null) {
    setPreferred(value);
    try {
      if (value === null) localStorage.removeItem(key);
      else localStorage.setItem(key, String(value));
    } catch {}
  }

  function cancelDrag() {
    if (!drag.current) return;
    drag.current = null;
    setPreview(null);
    mode?.preview(null);
  }

  function resize(x: number, finish: boolean, handle: HTMLElement) {
    const start = drag.current;
    if (!start) return;
    const next = start.width + x - start.x;
    const opening = start.width === railWidth;
    // Pull past the expanded minimum to collapse. A short pull out from
    // the rail restores the saved width, a longer one sets a new width.
    const compact = !!mode && next < (opening ? railWidth + 32 : (railWidth + minimum) / 2);
    const restore = compact || (opening && next < minimum);
    if (mode && !restore && !mode.compact && x !== start.x) {
      // Once the pointer controls the expanded width, stop interpolating it.
      handle.parentElement?.removeAttribute('data-sliding');
    }
    if (!finish) {
      mode?.preview(compact);
      setPreview(restore ? null : clamp(next));
    } else {
      // Releasing the pointer also fires lostpointercapture. Only a cancelled
      // gesture should animate back to the pre-drag mode.
      drag.current = null;
      setPreview(null);
      mode?.commit(compact);
      if (!restore && x !== start.x) save(clamp(next));
    }
  }

  return <div role="separator" aria-orientation="vertical" aria-label={`Resize ${label}`} aria-controls={controls} tabIndex={0}
    aria-valuemin={mode?.compact ? railWidth : minimum} aria-valuemax={limit} aria-valuenow={visible}
    aria-valuetext={mode?.compact ? 'Collapsed' : visible + ' pixels'}
    className="fleet-resize" title={mode?.compact ? 'Drag right to expand the sidebar.' : mode
      ? 'Drag to resize or collapse the sidebar. Double-click to reset.' : 'Drag to resize Apps column. Double-click to reset.'}
    onPointerDown={event => {
      if (!event.isPrimary || event.button !== 0 || drag.current) return;
      event.currentTarget.parentElement?.removeAttribute('data-sliding');
      event.currentTarget.setPointerCapture(event.pointerId);
      drag.current = { x: event.clientX, width: visible, pointer: event.pointerId };
    }}
    onPointerMove={event => {
      if (drag.current?.pointer === event.pointerId) resize(event.clientX, false, event.currentTarget);
    }}
    onPointerUp={event => {
      if (drag.current?.pointer === event.pointerId) resize(event.clientX, true, event.currentTarget);
    }}
    onLostPointerCapture={cancelDrag}
    onPointerCancel={cancelDrag}
    onDoubleClick={() => mode?.compact ? mode.commit(false) : save(null)}
    onKeyDown={event => {
      if (event.altKey || event.ctrlKey || event.metaKey) return;
      switch (event.key) {
        case 'Escape':
          if (!drag.current) return;
          event.currentTarget.releasePointerCapture(drag.current.pointer);
          cancelDrag();
          break;
        case 'ArrowLeft':
          if (mode && (mode.compact || width === minimum)) mode.commit(true);
          else save(clamp(width - 10));
          break;
        case 'ArrowRight': if (mode?.compact) mode.commit(false); else save(clamp(width + 10)); break;
        case 'Home': if (!mode?.compact) save(minimum); break;
        case 'End': mode?.commit(false); save(limit); break;
        case 'Enter': if (mode?.compact) mode.commit(false); else save(null); break;
        default: return;
      }
      event.preventDefault();
    }} />;
}
