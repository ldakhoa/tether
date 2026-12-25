// The mirror canvas stage: hosts the live video canvas inside the 2D drawn device body (or the
// 3D WebGL2 foldable surface when active), the inspect overlay & element highlight(s), Design
// Tools overlays (Grid, Rulers, Compare with Design, interactive Measure), Show Touches rings,
// and the empty/status message overlay.

import { AlertTriangle, Loader2, Power, Smartphone } from 'lucide-react';
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { CSSProperties, PointerEvent, ReactNode, Ref } from 'react';
import type { Connection } from '../lib/connection.ts';
import { deviceMetalProperties, type DeviceHint } from '../lib/frame.ts';
import type { TouchStore } from '../lib/liveStore.ts';
import { DevicePlaceholder } from './DevicePlaceholder.tsx';
import { MagnifierLayer } from './Magnifier.tsx';
import { ConnectDevice } from './ConnectDevice.tsx';
import { MediaInput, MediaNotice, useMediaImport } from './MediaImport.tsx';
import type {
  AccessibilitySeverity,
  DesignToolsState,
  MirrorStatus,
  Rect,
  Size,
  StageMessage,
} from '../types.ts';

interface MeasureBox {
  startX: number;
  startY: number;
  endX: number;
  endY: number;
}

/**
 * A tool of the page's own that has the screen while it is on. The device gets no input from the
 * stage while any of them is on, so a new one belongs here.
 */
export type StageMode = 'inspect' | 'measure' | 'magnify' | 'review' | null;

interface StageProps {
  hidden: boolean;
  connection: Connection | null;
  mediaDeviceId: string | null;
  mediaInputRef: Ref<HTMLInputElement>;
  /** Installs app files dropped here on the device shown. */
  installApps: (files: File[], folders: string[]) => void;
  stageRef: Ref<HTMLDivElement>;
  canvasRef: Ref<HTMLCanvasElement>;
  modelCanvasRef: Ref<HTMLCanvasElement>;
  modelOverlayRef: Ref<SVGSVGElement>;
  bodyRef: Ref<HTMLDivElement>;
  homeButtonRef: Ref<HTMLDivElement>;
  /** The buttons on the drawn device's sides. */
  frameButtons?: ReactNode;
  hingeRef: Ref<HTMLDivElement>;
  foldPanelsRef: Ref<HTMLDivElement>;
  cutoutRef: Ref<HTMLDivElement>;
  overlayRef: Ref<HTMLDivElement>;
  highlightRef: Ref<HTMLDivElement>;
  mirrorStatus: MirrorStatus;
  screenRect: Rect | null;
  /** Where the picture's pixels are now, for the Magnifier (`Mirror.pictureFrame`). */
  pictureRect: () => Rect | null;
  screenRadius: string;
  uprightPoints: Size | null;
  extraHighlights: Array<{ rect: Rect; severity?: AccessibilitySeverity }>;
  designTools: DesignToolsState;
  /** Ends Measure or the Magnifier. */
  onStopMeasuring: () => void;
  touches: TouchStore;
  mode: StageMode;
  onInspectDown: (event: PointerEvent) => void;
  onInspectMove: (event: PointerEvent) => void;
  onInspectLeave: () => void;
  message: StageMessage;
  /** Show Device Frame, for the device drawn while it shows no picture. */
  showsFrame: boolean;
  /** Frozen-screen SVG annotation overlay rendered when `mode === 'review'`. */
  reviewOverlay?: ReactNode;
  /** The Unlock button of a locked device; not in the modes that take the stage's clicks. */
  unlockButton?: ReactNode;
  /** The device drawn, so its body and buttons take its model's metal colour. */
  frameDevice: DeviceHint | null;
}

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

/**
 * The marks of the fingers on the screen, for Show Touches and an Option pinch. They follow every
 * pointer move, so only this renders when one does, and moving a mark lays nothing out.
 */
export function TouchRings({ store }: { store: TouchStore }) {
  const touches = useSyncExternalStore(store.subscribe, store.getSnapshot);
  return touches.map((touch) => (
    <div
      key={touch.lifted ? `lifted-${touch.lifted}` : touch.id}
      className={touch.lifted ? 'touch-ring lifted' : 'touch-ring'}
      aria-hidden="true"
      style={{ transform: `translate(${touch.x}px, ${touch.y}px)` }}
    />
  ));
}

/**
 * The message on a drawn device's black screen, in dark appearance whatever the page's theme, as
 * `NotBootedMessage` and `UnavailableDeviceMessage` in the Mac app.
 */
function PlaceholderMessage({ message }: { message: StageMessage }) {
  const { style, title, text, button, secondary, link } = message;
  return (
    <div id="stage-message" className="placeholder-message" role="status" hidden={!message.visible}>
      {style === 'busy' && <Loader2 className="placeholder-spinner animate-spin" strokeWidth={2} aria-hidden />}
      {style === 'warning' && <AlertTriangle className="placeholder-warning" strokeWidth={2} aria-hidden />}
      <h3 id="stage-title" className="placeholder-title" hidden={!title}>{title}</h3>
      <p id="stage-text" className="placeholder-text" hidden={!text}>{text}</p>
      {button && (
        <button
          id="stage-button"
          type="button"
          className={style === 'start' ? 'push-button primary extra-large'
            : style === 'warning' ? 'push-button' : 'push-button primary'}
          title={button.help}
          onClick={button.action}
        >
          {style === 'start' && <Power className="w-[17px] h-[17px]" strokeWidth={2.4} aria-hidden />}
          {button.label}
        </button>
      )}
      {secondary && (
        <button id="stage-secondary" type="button" className="push-button" onClick={secondary.action}>
          {secondary.label}
        </button>
      )}
      {link && (
        <a id="stage-link" className={button || secondary ? 'push-button' : 'push-button primary'} href={link.href}>
          {link.label}
        </a>
      )}
    </div>
  );
}

export function Stage({
  hidden,
  connection,
  mediaDeviceId,
  mediaInputRef,
  stageRef,
  canvasRef,
  modelCanvasRef,
  modelOverlayRef,
  bodyRef,
  homeButtonRef,
  frameButtons,
  hingeRef,
  foldPanelsRef,
  cutoutRef,
  overlayRef,
  highlightRef,
  mirrorStatus,
  screenRect,
  pictureRect,
  screenRadius,
  uprightPoints,
  extraHighlights,
  designTools,
  onStopMeasuring,
  touches,
  mode,
  onInspectDown,
  onInspectMove,
  onInspectLeave,
  message,
  showsFrame,
  installApps,
  reviewOverlay,
  unlockButton,
  frameDevice,
}: StageProps) {
  const [measureBox, setMeasureBox] = useState<MeasureBox | null>(null);
  const draggingMeasureRef = useRef(false);

  const media = useMediaImport(connection, mediaDeviceId, installApps);

  // Clear measure rectangle when measure mode turns off or Esc is pressed.
  useEffect(() => {
    if (!designTools.measuring) {
      draggingMeasureRef.current = false;
      setMeasureBox(null);
      return undefined;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onStopMeasuring();
      }
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () => window.removeEventListener('keydown', onKeyDown, { capture: true });
  }, [designTools.measuring, onStopMeasuring]);

  function blockEvent(event: { preventDefault: () => void; stopPropagation: () => void }) {
    event.preventDefault();
    event.stopPropagation();
  }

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

  const isLoading = message.text.endsWith('…');
  const showDesignSurface = mirrorStatus === 'live' && Boolean(screenRect && uprightPoints) && (
    designTools.showGrid
    || designTools.showRulers
    || Boolean(designTools.comparisonUrl && designTools.comparisonVisible)
  );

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
      label = `${ptW} × ${ptH} pt  (${ptX}, ${ptY})`;
    }
    return { left, top, width, height, label };
  })();

  return (
    <div
      ref={stageRef}
      id="stage"
      className="stage"
      hidden={hidden}
      tabIndex={0}
      role="application"
      aria-label="Device screen"
      aria-describedby={mirrorStatus === 'live' ? 'stage-hint mirror-state' : 'stage-hint'}
      onDragOver={media.onDragOver}
      onDrop={media.onDrop}
      data-live={String(mirrorStatus === 'live')}
      data-inspecting={String(mode !== null)}
      style={deviceMetalProperties(frameDevice) as CSSProperties}
    >
      {/* Opened by More Actions ▸ Import Media…; the canvas has its own while it shows. */}
      {!hidden && <MediaInput inputRef={mediaInputRef} media={media} />}
      <MediaNotice media={media} />
      <div ref={bodyRef} id="device-body" className="device-body" aria-hidden="true" hidden>
        <div ref={homeButtonRef} id="device-home-button" className="device-home-button" hidden />
      </div>
      <canvas ref={canvasRef} id="screen" className="screen" hidden />
      <div ref={hingeRef} id="device-hinge" className="device-hinge" aria-hidden="true" hidden />
      <div ref={foldPanelsRef} id="fold-panels" className="fold-panels" aria-hidden="true" hidden />
      <div ref={cutoutRef} id="device-cutout" className="device-cutout" aria-hidden="true" hidden />
      {!hidden && frameButtons}
      <canvas ref={modelCanvasRef} id="foldable-3d" className="foldable-3d" aria-hidden="true" hidden />
      <svg ref={modelOverlayRef} id="foldable-3d-overlay" className="foldable-3d-overlay" aria-hidden="true" />

      {/* Design Tools surface: Comparison mockup, alignment grid, and point rulers clipped to screen. */}
      {showDesignSurface && screenRect && uprightPoints && (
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
      )}

      {/* Cut to the drawn screen, so a highlight never spills onto the device's body. */}
      <div ref={overlayRef} id="screen-overlay" className="screen-overlay" aria-hidden="true" hidden>
        <div ref={highlightRef} id="element-highlight" className="element-highlight" />
        {screenRect && extraHighlights.map((entry, idx) => (
          <div
            key={idx}
            className="element-highlight"
            data-severity={entry.severity}
            style={{
              left: `${entry.rect.x - screenRect.x}px`,
              top: `${entry.rect.y - screenRect.y}px`,
              width: `${Math.max(entry.rect.width, 1)}px`,
              height: `${Math.max(entry.rect.height, 1)}px`,
            }}
          />
        ))}
      </div>

      {/* Show Touches visual rings */}
      <TouchRings store={touches} />

      {/* Interactive Measure overlay. */}
      {mode === 'measure' && (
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
      )}

      {mode === 'magnify' && mirrorStatus === 'live' && screenRect && uprightPoints
        && canvasRef && typeof canvasRef === 'object' && (
        <MagnifierLayer canvasRef={canvasRef} screenRect={screenRect} pictureRect={pictureRect}
          uprightPoints={uprightPoints} onStop={onStopMeasuring} />
      )}

      {mode === 'review' && reviewOverlay}

      {/* Over the whole canvas while Inspect is on, where a click picks an element. */}
      <div
        id="inspect-layer"
        className="inspect-layer"
        aria-hidden="true"
        hidden={mode !== 'inspect'}
        onPointerDown={onInspectDown}
        onPointerMove={onInspectMove}
        onPointerLeave={onInspectLeave}
        onPointerUp={blockEvent}
        onPointerCancel={blockEvent}
        onClick={blockEvent}
        onContextMenu={blockEvent}
      />

      {message.device ? (
        <DevicePlaceholder device={message.device} showsFrame={showsFrame}>
          <PlaceholderMessage message={message} />
        </DevicePlaceholder>
      ) : message.style === 'connect' ? (
        <ConnectDevice message={message} />
      ) : (
        <div
          id="stage-message"
          className="absolute inset-0 flex flex-col items-center justify-center gap-2 p-6 text-center text-secondary"
          role="status"
          hidden={!message.visible}
        >
          <div className="flex items-center justify-center w-11 h-11 mb-1 rounded-2xl border border-card-border bg-card text-secondary">
            {isLoading
              ? <Loader2 className="w-5 h-5 animate-spin text-accent" strokeWidth={1.8} aria-hidden />
              : <Smartphone className="w-5 h-5" strokeWidth={1.6} aria-hidden />}
          </div>
          <h3
            id="stage-title"
            className="text-[14px] font-semibold text-primary"
            hidden={!message.title}
          >
            {message.title}
          </h3>
          <p id="stage-text" className="max-w-[280px] text-[12px] leading-relaxed text-secondary">
            {message.text}
          </p>
          <button
            id="stage-button"
            type="button"
            className="push-button primary mt-2"
            hidden={!message.button}
            onClick={message.button?.action}
          >
            {message.button?.label ?? ''}
          </button>
          {message.link && (
            <a id="stage-link" className="push-button primary mt-2" href={message.link.href}>{message.link.label}</a>
          )}
        </div>
      )}
      {mode === null && unlockButton}
      <p id="stage-hint" className="visually-hidden">
        Click or touch the screen to tap. Pinch on a trackpad, or hold Option while dragging, to
        pinch; hold Shift too to move both fingers together. While the screen has focus, typing and
        pasting go to the device; Tab moves on.
      </p>
    </div>
  );
}
