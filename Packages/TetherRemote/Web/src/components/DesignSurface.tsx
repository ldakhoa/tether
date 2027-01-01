// Design overlays shared by the paired mirror and the sandboxed browser preview.
import { useEffect, useRef, useState, type PointerEvent } from 'react';
import type { DesignToolsState, Rect, Size } from '../types.ts';

export const DEFAULT_DESIGN_TOOLS: DesignToolsState = {
  showGrid: false,
  gridSpacing: 8,
  gridColor: '#0a84ff',
  gridOpacity: 0.35,
  showRulers: false,
  measuring: false,
  magnifying: false,
  comparisonUrl: null,
  comparisonName: '',
  comparisonOpacity: 0.5,
  comparisonBlend: 'normal',
  comparisonVisible: true,
};

function GridOverlay({
  screenRect,
  points,
  spacing,
  color,
  opacity,
}: {
  screenRect: Rect;
  points: Size;
  spacing: number;
  color: string;
  opacity: number;
}) {
  if (spacing <= 0 || points.width <= 0 || points.height <= 0) return null;
  const sx = screenRect.width / points.width;
  const sy = screenRect.height / points.height;
  const vLines: number[] = [];
  for (let pt = spacing; pt < points.width; pt += spacing) vLines.push(pt * sx);
  const hLines: number[] = [];
  for (let pt = spacing; pt < points.height; pt += spacing) hLines.push(pt * sy);

  return (
    <svg
      className="absolute inset-0 w-full h-full pointer-events-none"
      width={screenRect.width}
      height={screenRect.height}
      aria-hidden="true"
    >
      <g stroke={color} strokeOpacity={opacity} strokeWidth={1}>
        {vLines.map((x) => (
          <line key={`v-${x}`} x1={x} y1={0} x2={x} y2={screenRect.height} />
        ))}
        {hLines.map((y) => (
          <line key={`h-${y}`} x1={0} y1={y} x2={screenRect.width} y2={y} />
        ))}
      </g>
    </svg>
  );
}

function RulersOverlay({ screenRect, points }: { screenRect: Rect; points: Size }) {
  if (points.width <= 0 || points.height <= 0) return null;
  const sx = screenRect.width / points.width;
  const sy = screenRect.height / points.height;
  const majorStep = 100;
  const minorStep = 25;

  const hTicks: Array<{ pt: number; px: number; major: boolean }> = [];
  for (let pt = 0; pt <= points.width; pt += minorStep) {
    hTicks.push({ pt, px: pt * sx, major: pt % majorStep === 0 });
  }
  const vTicks: Array<{ pt: number; px: number; major: boolean }> = [];
  for (let pt = 0; pt <= points.height; pt += minorStep) {
    vTicks.push({ pt, px: pt * sy, major: pt % majorStep === 0 });
  }

  return (
    <div className="absolute inset-0 pointer-events-none select-none" aria-hidden="true">
      {/* Top ruler */}
      <div className="absolute top-0 left-0 right-0 h-[16px] bg-black/55 backdrop-blur-xs border-b border-white/15">
        {hTicks.map(({ pt, px, major }) => (
          <span
            key={`ht-${pt}`}
            style={{ left: `${px}px` }}
            className="absolute top-0 bottom-0"
          >
            <span
              className={`absolute bottom-0 left-0 w-px bg-white/55 ${major ? 'h-[8px]' : 'h-[4px]'}`}
            />
            {major && pt > 0 && (
              <span className="absolute top-[1px] left-[3px] font-mono text-[8.5px] leading-none text-white/80 tabular-nums">
                {pt}
              </span>
            )}
          </span>
        ))}
      </div>
      {/* Left ruler */}
      <div className="absolute top-[16px] bottom-0 left-0 w-[18px] bg-black/55 backdrop-blur-xs border-r border-white/15">
        {vTicks.map(({ pt, px, major }) => (
          px >= 16 && (
            <span
              key={`vt-${pt}`}
              style={{ top: `${px - 16}px` }}
              className="absolute left-0 right-0"
            >
              <span
                className={`absolute right-0 top-0 h-px bg-white/55 ${major ? 'w-[7px]' : 'w-[4px]'}`}
              />
              {major && pt > 0 && (
                <span className="absolute top-[2px] left-[1px] font-mono text-[8px] leading-none text-white/80 tabular-nums">
                  {pt}
                </span>
              )}
            </span>
          )
        ))}
      </div>
    </div>
  );
}

interface Geometry {
  screenRect: Rect;
  screenRadius: string;
  uprightPoints: Size;
  designTools: DesignToolsState;
}

export function DesignSurface({ screenRect, screenRadius, uprightPoints, designTools }: Geometry) {
  if (!designTools.showGrid && !designTools.showRulers
    && !(designTools.comparisonUrl && designTools.comparisonVisible)) return null;
  return (
    <div
      className="absolute overflow-hidden pointer-events-none"
      aria-hidden="true"
      style={{
        left: `${screenRect.x}px`,
        top: `${screenRect.y}px`,
        width: `${screenRect.width}px`,
        height: `${screenRect.height}px`,
        borderRadius: screenRadius,
      }}
    >
      {designTools.comparisonUrl && designTools.comparisonVisible && (
        <img
          src={designTools.comparisonUrl}
          alt=""
          className="absolute inset-0 w-full h-full object-fill pointer-events-none"
          style={{
            opacity: designTools.comparisonOpacity,
            mixBlendMode: designTools.comparisonBlend,
          }}
        />
      )}
      {designTools.showGrid && (
        <GridOverlay
          screenRect={screenRect}
          points={uprightPoints}
          spacing={designTools.gridSpacing}
          color={designTools.gridColor}
          opacity={designTools.gridOpacity}
        />
      )}
      {designTools.showRulers && (
        <RulersOverlay screenRect={screenRect} points={uprightPoints} />
      )}
    </div>
  );
}

/** An overlay owns the gesture while its tool is active. */
export function blockEvent(event: { preventDefault: () => void; stopPropagation: () => void }) {
  event.preventDefault();
  event.stopPropagation();
}

interface MeasureBox {
  startX: number;
  startY: number;
  endX: number;
  endY: number;
}

export function MeasureLayer({ screenRect, uprightPoints, unit = 'pt', onStop }: {
  screenRect: Rect | null;
  uprightPoints: Size | null;
  unit?: 'px' | 'pt';
  onStop: () => void;
}) {
  const [measureBox, setMeasureBox] = useState<MeasureBox | null>(null);
  const draggingMeasureRef = useRef(false);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !document.querySelector('.mac-popover[role="dialog"]')) {
        event.preventDefault();
        event.stopPropagation();
        onStop();
      }
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () => window.removeEventListener('keydown', onKeyDown, { capture: true });
  }, [onStop]);

  function localPoint(event: PointerEvent<HTMLDivElement>): { x: number; y: number } {
    const bounds = event.currentTarget.getBoundingClientRect();
    return {
      x: event.clientX - bounds.left + event.currentTarget.scrollLeft,
      y: event.clientY - bounds.top + event.currentTarget.scrollTop,
    };
  }

  function handleMeasureDown(event: PointerEvent<HTMLDivElement>) {
    event.preventDefault();
    event.stopPropagation();
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    draggingMeasureRef.current = true;
    const pt = localPoint(event);
    setMeasureBox({ startX: pt.x, startY: pt.y, endX: pt.x, endY: pt.y });
  }

  function handleMeasureMove(event: PointerEvent<HTMLDivElement>) {
    if (!draggingMeasureRef.current) return;
    event.stopPropagation();
    const pt = localPoint(event);
    setMeasureBox((prev) => (prev ? { ...prev, endX: pt.x, endY: pt.y } : null));
  }

  function handleMeasureUp(event: PointerEvent<HTMLDivElement>) {
    event.stopPropagation();
    draggingMeasureRef.current = false;
  }

  // Compute live measurement geometry in CSS px and upright device points.
  const measurement = (() => {
    if (!measureBox) return null;
    const left = Math.min(measureBox.startX, measureBox.endX);
    const top = Math.min(measureBox.startY, measureBox.endY);
    const width = Math.abs(measureBox.endX - measureBox.startX);
    const height = Math.abs(measureBox.endY - measureBox.startY);
    let label = `${Math.round(width)} × ${Math.round(height)} px`;
    if (screenRect && uprightPoints && screenRect.width > 0 && screenRect.height > 0) {
      const ptW = Math.round((width / screenRect.width) * uprightPoints.width);
      const ptH = Math.round((height / screenRect.height) * uprightPoints.height);
      const ptX = Math.round(((left - screenRect.x) / screenRect.width) * uprightPoints.width);
      const ptY = Math.round(((top - screenRect.y) / screenRect.height) * uprightPoints.height);
      label = `${ptW} × ${ptH} ${unit}  (${ptX}, ${ptY})`;
    }
    return { left, top, width, height, label };
  })();

  return (
    <div
      id="measure-layer"
      className="absolute inset-0 cursor-precision z-10"
      onPointerDown={handleMeasureDown}
      onPointerMove={handleMeasureMove}
      onPointerUp={handleMeasureUp}
      onPointerCancel={handleMeasureUp}
      onClick={blockEvent}
      onContextMenu={blockEvent}
    >
      {measurement && (measurement.width > 1 || measurement.height > 1) && (
        <>
          <div
            className="measure-box"
            style={{
              left: `${measurement.left}px`,
              top: `${measurement.top}px`,
              width: `${measurement.width}px`,
              height: `${measurement.height}px`,
            }}
          />
          <div
            className="measure-badge"
            style={{
              left: `${measurement.left}px`,
              top: `${Math.max(6, measurement.top - 26)}px`,
            }}
          >
            {measurement.label}
          </div>
        </>
      )}
    </div>
  );
}
