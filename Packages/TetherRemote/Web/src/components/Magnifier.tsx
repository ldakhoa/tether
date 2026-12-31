// The Magnifier design tool: the loupe over the mirrored screen, and its card in Design Tools.
// While it is on it has the pointer, so clicks pick a colour instead of reaching the device.

import { Trash2 } from 'lucide-react';
import { DestructiveButton } from '../ui/MacControls.tsx';
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { PointerEvent, RefObject } from 'react';
import { screenCanvas } from '../lib/screenCanvases.ts';
import {
  LOUPE_INFO_GAP,
  LOUPE_OVERHANG,
  LOUPE_SIDE,
  MAGNIFIER_DETAILS,
  MAGNIFIER_DETAIL_KEY,
  RECENT_COLORS_KEY,
  addingRecentColor,
  clampZoom,
  detailText,
  hexColor,
  loupeFrame,
  loupeLayout,
  nudgePixel,
  pagePointOfPixel,
  parseDetail,
  pixelAt,
  positionText,
  readPreference,
  recentColors,
  savePreference,
} from '../lib/magnifier.ts';
import type { MagnifierDetail, RGB } from '../lib/magnifier.ts';
import type { Point, Rect, Size } from '../types.ts';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';

/** A stored preference that re-renders whoever reads it when the page changes it. */
function usePreference(key: string): string | null {
  return useSyncExternalStore(
    (changed) => {
      const listener = (event: Event) => {
        if (!(event instanceof CustomEvent) || event.detail === key) changed();
      };
      globalThis.addEventListener('tether-preference', listener);
      globalThis.addEventListener('storage', listener);
      return () => {
        globalThis.removeEventListener('tether-preference', listener);
        globalThis.removeEventListener('storage', listener);
      };
    },
    () => readPreference(key),
  );
}

/** Copies text to the browser's clipboard; false when the browser refuses. */
async function copyText(text: string): Promise<boolean> {
  try {
    if (!globalThis.isSecureContext || !navigator.clipboard?.writeText) return false;
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

interface MagnifierLayerProps {
  canvasRef: RefObject<HTMLCanvasElement | null>;
  screenRect: Rect;
  /** Where the canvas's pixels are now, which is not quite `screenRect`. */
  pictureRect: () => Rect | null;
  uprightPoints: Size;
  onStop: () => void;
}

/**
 * Over the whole stage while the Magnifier is on. The loupe follows the pointer; click or Return
 * copies the colour, the arrow keys move by one pixel (ten with Shift), + and − zoom, Esc ends.
 */
export function MagnifierLayer({ canvasRef, screenRect, pictureRect, uprightPoints, onStop }: MagnifierLayerProps) {
  const detail = parseDetail(usePreference(MAGNIFIER_DETAIL_KEY));
  const [pixel, setPixel] = useState<Point | null>(null);
  const [zoom, setZoom] = useState(1);
  const [copied, setCopied] = useState<string | null>(null);
  const [, setFrame] = useState(0);
  const loupeRef = useRef<HTMLCanvasElement>(null);
  const colorRef = useRef<RGB | null>(null);
  const pixelRef = useRef(pixel);
  pixelRef.current = pixel;

  const frameSize = (): Size | null => {
    const canvas = screenCanvas(canvasRef.current);
    return canvas && canvas.width > 0 && canvas.height > 0 ? { width: canvas.width, height: canvas.height } : null;
  };

  async function copyColor() {
    const color = colorRef.current;
    if (!color) return;
    const hex = hexColor(color);
    savePreference(RECENT_COLORS_KEY, addingRecentColor(hex, readPreference(RECENT_COLORS_KEY)));
    if (await copyText(hex)) setCopied(hex);
    else setCopied(null);
  }

  useEffect(() => {
    if (!copied) return undefined;
    const timer = setTimeout(() => setCopied(null), 1200);
    return () => clearTimeout(timer);
  }, [copied]);

  // Keys go to the magnifier while it is on.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target;
      // Keys in a field, a dialog or a popover (Esc closing Design Tools) are theirs.
      if (target instanceof HTMLElement
        && target.closest('input, textarea, select, [contenteditable="true"], dialog[open], .mac-popover')) return;
      const step = event.shiftKey ? 10 : 1;
      const size = frameSize();
      const move = (dx: number, dy: number) => { if (size) setPixel((current) => nudgePixel(current, dx, dy, size)); };
      switch (event.key) {
        case 'Escape': onStop(); break;
        case 'Enter': void copyColor(); break;
        case 'ArrowLeft': move(-step, 0); break;
        case 'ArrowRight': move(step, 0); break;
        case 'ArrowUp': move(0, -step); break;
        case 'ArrowDown': move(0, step); break;
        case '+': case '=': setZoom((level) => clampZoom(level + 1)); break;
        case '-': case '_': case '−': setZoom((level) => clampZoom(level - 1)); break;
        default: return;
      }
      event.preventDefault();
      event.stopPropagation();
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () => window.removeEventListener('keydown', onKeyDown, { capture: true });
  });

  // Redraw with each frame, so the loupe shows what the device draws now.
  useEffect(() => {
    let request = 0;
    const tick = () => {
      setFrame((count) => (count + 1) % 1_000_000);
      request = requestAnimationFrame(tick);
    };
    if (pixel) request = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(request);
  }, [pixel !== null]);

  const layout = loupeLayout(zoom);
  const size = frameSize();
  const visible = pixel && size && pixel.x < size.width && pixel.y < size.height ? pixel : null;

  // Draw the patch of pixels around the centre, hard-edged.
  useEffect(() => {
    const loupe = loupeRef.current;
    const source = screenCanvas(canvasRef.current);
    if (!loupe || !source || !visible) {
      colorRef.current = null;
      return;
    }
    const scale = Math.max(1, globalThis.devicePixelRatio || 1);
    const side = Math.round(LOUPE_SIDE * scale);
    if (loupe.width !== side) { loupe.width = side; loupe.height = side; }
    const context = loupe.getContext('2d');
    if (!context) return;
    const half = Math.floor(layout.cellCount / 2);
    context.setTransform(1, 0, 0, 1, 0, 0);
    context.fillStyle = '#2e2e2e';
    context.fillRect(0, 0, side, side);
    context.imageSmoothingEnabled = false;
    const cell = side / layout.cellCount;
    context.drawImage(source, visible.x - half, visible.y - half, layout.cellCount, layout.cellCount, 0, 0, side, side);
    if (layout.showsGridLines) {
      context.strokeStyle = 'rgba(128,128,128,0.35)';
      context.lineWidth = 1;
      context.beginPath();
      for (let i = 1; i < layout.cellCount; i++) {
        const offset = Math.round(i * cell) + 0.5;
        context.moveTo(offset, 0); context.lineTo(offset, side);
        context.moveTo(0, offset); context.lineTo(side, offset);
      }
      context.stroke();
    }
    context.strokeStyle = '#fff';
    context.shadowColor = 'rgba(0,0,0,0.8)';
    context.shadowBlur = 1;
    context.lineWidth = 1.5 * scale;
    context.strokeRect(half * cell, half * cell, cell, cell);
    context.shadowBlur = 0;
    try {
      // In sRGB whatever the canvas holds: the hex code and the other readouts are sRGB's.
      const data = source.getContext('2d')?.getImageData(visible.x, visible.y, 1, 1, { colorSpace: 'srgb' }).data;
      colorRef.current = data ? { red: data[0], green: data[1], blue: data[2] } : null;
    } catch {
      colorRef.current = null;
    }
  });

  function follow(event: PointerEvent<HTMLDivElement>) {
    const size = frameSize();
    const bounds = event.currentTarget.getBoundingClientRect();
    const point = {
      x: event.clientX - bounds.left + event.currentTarget.scrollLeft,
      y: event.clientY - bounds.top + event.currentTarget.scrollTop,
    };
    setPixel(size ? pixelAt(point, pictureRect() ?? screenRect, size) : null);
  }

  const color = colorRef.current;
  const hex = color ? hexColor(color) : '—';
  const lines: string[] = [];
  const extra = color ? detailText(detail, color) : null;
  if (extra) lines.push(extra);
  if (visible && size) {
    lines.push(positionText(visible, {
      width: uprightPoints.width / size.width,
      height: uprightPoints.height / size.height,
    }));
  }
  const infoHeight = 12 + 17 + lines.length * 14;
  let frame: Rect | null = null;
  if (visible && size) {
    const pointer = pagePointOfPixel(visible, pictureRect() ?? screenRect, size);
    frame = loupeFrame(
      { width: LOUPE_SIDE, height: LOUPE_SIDE + LOUPE_INFO_GAP + infoHeight },
      pointer,
      {
        x: screenRect.x - LOUPE_OVERHANG,
        y: screenRect.y - LOUPE_OVERHANG,
        width: screenRect.width + 2 * LOUPE_OVERHANG,
        height: screenRect.height + 2 * LOUPE_OVERHANG,
      },
    );
  }

  return (
    <div
      id="magnifier-layer"
      className="absolute inset-0 cursor-precision z-10"
      onPointerMove={follow}
      onPointerDown={(event) => {
        event.preventDefault();
        event.stopPropagation();
        if (event.pointerType === 'mouse' && event.button !== 0) return;
        follow(event);
        // The colour is read when the loupe draws, just after the pixel changes.
        requestAnimationFrame(() => void copyColor());
      }}
      onPointerLeave={() => setPixel(null)}
      onPointerUp={(event) => event.stopPropagation()}
      onClick={(event) => { event.preventDefault(); event.stopPropagation(); }}
      onContextMenu={(event) => { event.preventDefault(); event.stopPropagation(); }}
    >
      <div
        id="magnifier-loupe"
        className="absolute pointer-events-none drop-shadow-[0_2px_6px_rgba(0,0,0,0.35)]"
        hidden={!frame}
        style={frame ? { left: `${frame.x}px`, top: `${frame.y}px`, width: `${LOUPE_SIDE}px` } : undefined}
        role="status"
        aria-live="off"
      >
        <canvas
          ref={loupeRef}
          className="block rounded-[10px] border-[1.5px] border-white/90"
          style={{ width: `${LOUPE_SIDE}px`, height: `${LOUPE_SIDE}px` }}
        />
        <div
          className="rounded-[6px] bg-[rgba(26,26,26,0.9)] p-1.5 text-white tabular-nums"
          style={{ marginTop: `${LOUPE_INFO_GAP}px` }}
        >
          <div className="flex items-center gap-1.5 text-[12px] font-semibold leading-[17px]">
            {color && (
              <span
                className="inline-block w-3 h-3 flex-none rounded-[3px] border border-white/60"
                style={{ backgroundColor: hexColor(color) }}
              />
            )}
            <span id="magnifier-hex">{copied ? `Copied ${copied}` : hex}</span>
          </div>
          {lines.map((line) => (
            <div key={line} className="text-[10px] leading-[14px] text-white/85">{line}</div>
          ))}
        </div>
      </div>
    </div>
  );
}

/** The Magnifier card in Design Tools: on or off, what it shows, and the colours picked last. */
export function MagnifierCard({ magnifying, onMagnifyingChange }: {
  magnifying: boolean;
  onMagnifyingChange: (on: boolean) => void;
}) {
  const detail = parseDetail(usePreference(MAGNIFIER_DETAIL_KEY));
  const colors = recentColors(usePreference(RECENT_COLORS_KEY));
  return (
    <div className="px-2.5 divide-y divide-separator">
      <div className="py-1.5 flex flex-col gap-1">
        <div className="flex items-center justify-between gap-2 min-h-[28px]">
          <span className="text-[12px] text-primary">Magnifier</span>
          <MacSwitch ariaLabel="Magnifier" checked={magnifying} onCheckedChange={onMagnifyingChange} />
        </div>
        <p className="text-[10.5px] leading-snug text-tertiary">
          Click to copy the colour as an sRGB hex code. Arrow keys move by one pixel, + and − zoom, Esc ends.
        </p>
      </div>
      <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
        <span className="text-[12px] text-primary">Also Show</span>
        <MacSelect
          variant="inline"
          ariaLabel="Also Show"
          value={detail}
          options={MAGNIFIER_DETAILS}
          onValueChange={(value) => savePreference(MAGNIFIER_DETAIL_KEY, value as MagnifierDetail)}
        />
      </div>
      {colors.length > 0 && (
        <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
          <span className="text-[12px] text-primary">Recent</span>
          <div className="flex items-center gap-1" id="magnifier-recent">
            {colors.map((hex) => (
              <button
                key={hex}
                type="button"
                className="w-4 h-4 rounded-[3px] border border-[color:var(--color-secondary,#888)]/50"
                style={{ backgroundColor: hex }}
                title={`Copy ${hex}`}
                aria-label={`Copy ${hex}`}
                onClick={() => void copyText(hex)}
              />
            ))}
            <DestructiveButton icon={Trash2} className="small ml-1" onClick={() => savePreference(RECENT_COLORS_KEY, '')}>
              Clear
            </DestructiveButton>
          </div>
        </div>
      )}
    </div>
  );
}
