// The mirror canvas stage: hosts the live video canvas inside the 2D drawn device body (or the
// 3D WebGL2 foldable surface when active), the inspect overlay & element highlight(s), Design
// Tools overlays (Grid, Rulers, Compare with Design, interactive Measure), Show Touches rings,
// and the empty/status message overlay.

import { AlertTriangle, Loader2, Power, Smartphone } from 'lucide-react';
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { DragEvent, PointerEvent, Ref } from 'react';
import type { Connection } from '../lib/connection.ts';
import type { TouchStore } from '../lib/liveStore.ts';
import { classifyDrop, MAX_MEDIA_BYTES, MEDIA_ACCEPT, uploadMedia } from '../lib/mediaUpload.ts';
import { DevicePlaceholder } from './DevicePlaceholder.tsx';
import { MagnifierLayer } from './Magnifier.tsx';
import { ConnectDevice } from './ConnectDevice.tsx';
import { errorMessage } from '../types.ts';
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
export type StageMode = 'inspect' | 'measure' | 'magnify' | null;

interface StageProps {
  hidden: boolean;
  connection: Connection | null;
  mediaDeviceId: string | null;
  mediaInputRef: Ref<HTMLInputElement>;
  stageRef: Ref<HTMLDivElement>;
  canvasRef: Ref<HTMLCanvasElement>;
  modelCanvasRef: Ref<HTMLCanvasElement>;
  modelOverlayRef: Ref<SVGSVGElement>;
  bodyRef: Ref<HTMLDivElement>;
  homeButtonRef: Ref<HTMLDivElement>;
  hingeRef: Ref<HTMLDivElement>;
  foldPanelsRef: Ref<HTMLDivElement>;
  cutoutRef: Ref<HTMLDivElement>;
  overlayRef: Ref<HTMLDivElement>;
  highlightRef: Ref<HTMLDivElement>;
  mirrorStatus: MirrorStatus;
  screenRect: Rect | null;
  screenRadius: string;
  uprightPoints: Size | null;
  extraHighlights: Array<{ rect: Rect; severity?: AccessibilitySeverity }>;
  designTools: DesignToolsState;
  /** Ends Measure or the Magnifier. */
  onStopMeasuring: () => void;
  showTouches: boolean;
  touches: TouchStore;
  mode: StageMode;
  onInspectDown: (event: PointerEvent) => void;
  onInspectMove: (event: PointerEvent) => void;
  onInspectLeave: () => void;
  message: StageMessage;
  /** Show Device Frame, for the device drawn while it shows no picture. */
  showsFrame: boolean;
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

/** The Show Touches rings. They follow every pointer move, so only this renders when one does. */
function TouchRings({ store }: { store: TouchStore }) {
  const touches = useSyncExternalStore(store.subscribe, store.getSnapshot);
  return touches.map((touch) => (
    <div
      key={touch.id}
      className="touch-ring"
      aria-hidden="true"
      style={{ left: `${touch.x}px`, top: `${touch.y}px` }}
    />
  ));
}

/**
 * The message on a drawn device's black screen, in dark appearance whatever the page's theme, as
 * `NotBootedMessage` and `UnavailableDeviceMessage` in the Mac app.
 */
function PlaceholderMessage({ message }: { message: StageMessage }) {
  const { style, title, text, button } = message;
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
  hingeRef,
  foldPanelsRef,
  cutoutRef,
  overlayRef,
  highlightRef,
  mirrorStatus,
  screenRect,
  screenRadius,
  uprightPoints,
  extraHighlights,
  designTools,
  onStopMeasuring,
  showTouches,
  touches,
  mode,
  onInspectDown,
  onInspectMove,
  onInspectLeave,
  message,
  showsFrame,
}: StageProps) {
  const [measureBox, setMeasureBox] = useState<MeasureBox | null>(null);
  const draggingMeasureRef = useRef(false);

  const upload = useRef<AbortController | null>(null);
  const [dropNotice, setDropNotice] = useState<{ text: string; error?: boolean; done?: boolean } | null>(null);

  // A finished import is news for a moment; a problem stays until it is dismissed.
  useEffect(() => {
    if (!dropNotice?.done) return;
    const timer = setTimeout(() => setDropNotice(null), 6000);
    return () => clearTimeout(timer);
  }, [dropNotice]);

  useEffect(() => {
    setDropNotice(null);
    return () => {
      upload.current?.abort();
      upload.current = null;
    };
  }, [connection, mediaDeviceId]);

  function dropMedia(event: DragEvent<HTMLDivElement>) {
    if (!event.dataTransfer.types.includes('Files')) return;
    event.preventDefault();
    const files = Array.from(event.dataTransfer.files);
    // Some browsers expose an app bundle only as a directory in the item list.
    void importMedia(files, Array.from(event.dataTransfer.items).map((item) => item.webkitGetAsEntry?.()));
  }

  /** Sends dropped or chosen files to the device, or says why they cannot be. */
  async function importMedia(files: File[], entries: (FileSystemEntry | null | undefined)[] = []) {
    if (files.some((file) => classifyDrop(file.name).kind === 'app')
        || entries.some((entry) => entry && classifyDrop(entry.name).kind === 'app')) {
      setDropNotice({ text: 'App installation requires approval on the Mac or via tether install.', error: true });
      return;
    }
    if (upload.current) return;
    if (!connection || !mediaDeviceId || connection.protocolVersion < 5) {
      setDropNotice({ text: 'Open a live iPhone or iPad simulator or Android emulator mirror to import media.', error: true });
      return;
    }
    const media = files.flatMap((file) => {
      const classification = classifyDrop(file.name);
      return classification.kind === 'media' ? [{ file, fileExtension: classification.fileExtension }] : [];
    });
    if (!media.length || media.length !== files.length || entries.some((entry) => entry?.isDirectory)) {
      setDropNotice({ text: 'Only image and video files can be imported, such as PNG, JPEG, MOV or MP4.', error: true });
      return;
    }
    if (files.some((file) => file.size === 0 || file.size > MAX_MEDIA_BYTES)) {
      setDropNotice({ text: 'Each file must be between 1 byte and 25 MiB.', error: true });
      return;
    }

    const controller = new AbortController();
    upload.current = controller;
    let imported = 0;
    try {
      for (const { file, fileExtension } of media) {
        const label = `Uploading ${file.name} (${imported + 1} of ${media.length})`;
        setDropNotice({ text: `${label} · 0%` });
        await uploadMedia(connection, mediaDeviceId, file, fileExtension, (percent) => {
          setDropNotice({ text: `${label} · ${percent}%` });
        }, controller.signal);
        imported += 1;
      }
      setDropNotice({ text: `Imported ${imported} ${imported === 1 ? 'file' : 'files'}.`, done: true });
    } catch (error) {
      if (!controller.signal.aborted) {
        const prefix = imported ? `Imported ${imported} of ${media.length} files. ` : '';
        setDropNotice({ text: prefix + errorMessage(error), error: true });
      }
    } finally {
      if (upload.current === controller) upload.current = null;
    }
  }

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
      aria-describedby="stage-hint"
      onDragOver={(event) => {
        if (event.dataTransfer.types.includes('Files')) {
          event.preventDefault();
          event.dataTransfer.dropEffect = 'copy';
        }
      }}
      onDrop={dropMedia}
      data-live={String(mirrorStatus === 'live')}
      data-inspecting={String(mode !== null)}
    >
      {/* Opened by More Actions ▸ Import Media… */}
      <input
        ref={mediaInputRef}
        id="media-input"
        type="file"
        className="visually-hidden"
        tabIndex={-1}
        aria-hidden="true"
        multiple
        accept={MEDIA_ACCEPT}
        onChange={(event) => {
          const files = Array.from(event.target.files ?? []);
          event.target.value = '';
          if (files.length) void importMedia(files);
        }}
      />
      {dropNotice && (
        <div className="absolute bottom-3 left-1/2 z-30 flex max-w-[90%] -translate-x-1/2 items-center gap-2 rounded-lg border border-separator bg-elevated px-3 py-2 shadow-lg">
          <p className={`break-words text-[12px] ${dropNotice.error ? 'text-error' : 'text-primary'}`}
            role={dropNotice.error ? 'alert' : 'status'}>{dropNotice.text}</p>
          <button type="button" className="push-button small" onClick={() => setDropNotice(null)}>Dismiss</button>
        </div>
      )}
      <div ref={bodyRef} id="device-body" className="device-body" aria-hidden="true" hidden>
        <div ref={homeButtonRef} id="device-home-button" className="device-home-button" hidden />
      </div>
      <canvas ref={canvasRef} id="screen" className="screen" hidden />
      <div ref={hingeRef} id="device-hinge" className="device-hinge" aria-hidden="true" hidden />
      <div ref={foldPanelsRef} id="fold-panels" className="fold-panels" aria-hidden="true" hidden />
      <div ref={cutoutRef} id="device-cutout" className="device-cutout" aria-hidden="true" hidden />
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
      {showTouches && <TouchRings store={touches} />}

      {/* Interactive Measure overlay. */}
      {mode === 'measure' && (
        <div
          id="measure-layer"
          className="absolute inset-0 cursor-crosshair z-10"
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
        <MagnifierLayer canvasRef={canvasRef} screenRect={screenRect} uprightPoints={uprightPoints}
          onStop={onStopMeasuring} />
      )}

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
        </div>
      )}
      <p id="stage-hint" className="visually-hidden">
        Click or touch the screen to tap. Pinch on a trackpad, or hold Option while dragging, to
        pinch. While the screen has focus, typing and pasting go to the device; Tab moves on.
      </p>
    </div>
  );
}
