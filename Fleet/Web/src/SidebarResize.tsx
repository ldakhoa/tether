import { useLayoutEffect, useRef, useState } from 'react';

const key = 'tether.fleet.sidebarWidth';
const minimum = 188;
const maximum = 360;

function readWidth() {
  try {
    const value = Number(localStorage.getItem(key));
    if (Number.isInteger(value) && value >= minimum && value <= maximum) return value;
  } catch {}
  return null;
}

export function SidebarResize() {
  const [preferred, setPreferred] = useState(readWidth);
  const [viewport, setViewport] = useState(window.innerWidth);
  const drag = useRef<{ x: number; width: number } | null>(null);
  const [preview, setPreview] = useState<number | null>(null);
  const limit = Math.max(minimum, Math.min(maximum, Math.floor(viewport / 3)));
  const clamp = (value: number) => Math.max(minimum, Math.min(limit, Math.round(value)));
  const width = clamp(preview ?? preferred ?? Math.max(200, Math.min(244, viewport / 5)));

  useLayoutEffect(() => {
    const resize = () => setViewport(window.innerWidth);
    window.addEventListener('resize', resize);
    return () => window.removeEventListener('resize', resize);
  }, []);
  useLayoutEffect(() => {
    document.body.style.setProperty('--fleet-sidebar-width', width + 'px');
    return () => { document.body.style.removeProperty('--fleet-sidebar-width'); };
  }, [width]);

  function save(value: number | null) {
    setPreferred(value);
    try {
      if (value === null) localStorage.removeItem(key);
      else localStorage.setItem(key, String(value));
    } catch {}
  }

  return <div role="separator" aria-orientation="vertical" aria-label="Resize sidebar" tabIndex={0}
    aria-valuemin={minimum} aria-valuemax={limit} aria-valuenow={width} aria-valuetext={width + ' pixels'}
    className="fleet-resize" title="Drag to resize sidebar. Double-click to reset."
    onPointerDown={event => {
      if (!event.isPrimary || event.button !== 0 || drag.current) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      drag.current = { x: event.clientX, width };
    }}
    onPointerMove={event => {
      if (!drag.current || !event.currentTarget.hasPointerCapture(event.pointerId)) return;
      setPreview(clamp(drag.current.width + event.clientX - drag.current.x));
    }}
    onPointerUp={event => {
      if (!drag.current || !event.currentTarget.hasPointerCapture(event.pointerId)) return;
      save(clamp(drag.current.width + event.clientX - drag.current.x));
    }}
    onLostPointerCapture={() => { drag.current = null; setPreview(null); }}
    onDoubleClick={() => save(null)}
    onKeyDown={event => {
      if (event.altKey || event.ctrlKey || event.metaKey) return;
      switch (event.key) {
        case 'ArrowLeft': save(clamp(width - 10)); break;
        case 'ArrowRight': save(clamp(width + 10)); break;
        case 'Home': save(minimum); break;
        case 'End': save(limit); break;
        case 'Enter': save(null); break;
        default: return;
      }
      event.preventDefault();
    }} />;
}
