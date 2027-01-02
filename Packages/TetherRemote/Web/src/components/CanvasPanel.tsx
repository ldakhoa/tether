// The canvas: the devices on it side by side on one dotted surface, each a live mirror controlled
// where it stands. The surface zooms and pans as a whole by a transform set straight on the DOM, so
// a pinch or a scroll renders nothing; each device's mirror is asked for a new stream size only once
// the zoom has settled. Where devices stand, and the geometry, are in lib/canvas.ts; which devices
// are on the canvas is in canvasModel.ts. The page's actions use the selected device's mirror,
// which this component hands to App through `onEngine`.

import { AlertTriangle, AlignHorizontalSpaceAround, LayoutFreeform, Loader2, Play, Plus, Power, X } from 'lucide-react';
import {
  memo, useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState,
} from 'react';
import type {
  CSSProperties, DragEvent as ReactDragEvent, KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent,
  ReactNode, Ref,
} from 'react';
import {
  DEVICE_DRAG_TYPE, MAX_ZOOM, MIN_ZOOM, ZOOM_STEP, addCandidates, addRefusal, bodyPoints, fitViewport, memberBox, moveMember,
  panBy, resizeFromCorner, revealBox, sameViewport, stageMargin, toCanvas, wheelZoomFactor, zoomAbout, zoomTo,
} from '../lib/canvas.ts';
import type { Body, CanvasMember, DeviceShapeHint, Viewport } from '../lib/canvas.ts';
import { deviceMetalProperties, foldableDisplayKind } from '../lib/frame.ts';
import type { Connection } from '../lib/connection.ts';
import { describeState, describeSystem, startingText, unavailabilityAdvice } from '../lib/devices.ts';
import { watchInView } from '../lib/inView.ts';
import { InputController } from '../lib/input.ts';
import { TouchStore } from '../lib/liveStore.ts';
import { Mirror } from '../lib/mirror.ts';
import { heldCover, streamStep } from '../lib/sessions.ts';
import type { StreamCodecPreference } from '../lib/streamCodec.ts';
import type { Device, MirrorStatus, Point, Protocol, Rect, Size } from '../types.ts';
import {
  MacContextMenu, MacMenu, MacMenuGroup, MacMenuItem, MacMenuSeparator,
} from '../ui/MacMenu.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import type { CanvasModel } from './canvasModel.ts';
import type { Comparison } from '../lib/comparisonState.ts';
import { CompareDevices } from './CompareDevices.tsx';
import { DevicePlaceholder } from './DevicePlaceholder.tsx';
import { MediaInput, MediaNotice, useMediaImport } from './MediaImport.tsx';
import { pageSessions, useSessionClock, useSessions, useTakingOver } from './Sessions.tsx';
import type { StageMode } from './Stage.tsx';
import { TouchRings } from './Stage.tsx';

/** How long the zoom must rest before the streams are asked for their new size. */
const ZOOM_SETTLE_MS = 250;
/** The dots' spacing on the surface at zoom 1, in CSS pixels. */
const DOT_SPACING = 24;

/** One device's mirror on the canvas, as the page's actions use it while that device is selected. */
export interface CanvasEngine {
  deviceId: string;
  mirror: Mirror;
  input: InputController;
  stage: HTMLDivElement;
  overlay: HTMLDivElement;
  highlight: HTMLDivElement;
  /** Starts the picture again, as Reconnect and Try Again do. */
  restart(): void;
}

/** What the title bar's zoom controls and the page's shortcuts do while the canvas shows. */
export interface CanvasHandle {
  zoomIn(): void;
  zoomOut(): void;
  fitToWindow(): void;
  actualSize(): void;
  /** Brings a device into view, moving the surface the least that shows it. */
  reveal(id: string): void;
}

export interface CanvasZoomState {
  mode: 'fit' | number;
  canZoomIn: boolean;
  canZoomOut: boolean;
}

interface CanvasPanelProps {
  comparison: Comparison;
  model: CanvasModel;
  devices: Device[];
  connection: Connection | null;
  protocol: Protocol | null;
  codecPreference: StreamCodecPreference;
  /** Connected, with the device list in. */
  ready: boolean;
  waitingMessage: string;
  selectedId: string | null;
  showsFrame: boolean;
  showTouches: boolean;
  capturesKeyboard: boolean;
  bootingIds: ReadonlySet<string>;
  shuttingDownIds: ReadonlySet<string>;
  stoppedMirrorIds: ReadonlySet<string>;
  stageMode: StageMode;
  /** The device photos and videos dropped on the canvas go to: the selected one, when it takes them. */
  mediaDeviceId: string | null;
  mediaInputRef: Ref<HTMLInputElement>;
  /** Installs app files dropped on the canvas on the device named. */
  installApps: (deviceId: string | null, files: File[], folders: string[]) => void;
  createInput: (mirror: Mirror, stage: HTMLDivElement, touches: TouchStore) => InputController;
  onSelect: (id: string) => void;
  /** A click on the empty space, which selects nothing. */
  onDeselect: () => void;
  onOpenAlone: (id: string) => void;
  /** `at` is the canvas point a device dragged from the sidebar was dropped on. */
  onAdd: (device: Device, start: boolean, at?: Point) => void;
  onRemove: (id: string) => void;
  onBoot: (device: Device, registration?: string) => void;
  onStartMirroring: (device: Device) => void;
  onEngine: (id: string, engine: CanvasEngine | null) => void;
  /** The selected device's mirror changed: its status, its shape or how it is turned. */
  onSelectedMirrorChange: () => void;
  onZoomChange: (zoom: CanvasZoomState) => void;
  onInspectDown: (event: ReactPointerEvent) => void;
  onInspectMove: (event: ReactPointerEvent) => void;
  onInspectLeave: () => void;
  handleRef: Ref<CanvasHandle>;
  /** The selected device's controls, floated over the canvas. */
  toolbar: ReactNode;
  /** The selected device's Unlock button, on its screen while it is locked. */
  unlockButton: ReactNode;
}

function sameShape(a: DeviceShapeHint | undefined, b: DeviceShapeHint | null): boolean {
  if (!a || !b) return !a && !b;
  return a.pointWidth === b.pointWidth && a.pointHeight === b.pointHeight && a.turns === b.turns
    && a.foldable === b.foldable;
}

export function CanvasPanel(props: CanvasPanelProps) {
  const {
    model, devices, connection, protocol, ready, waitingMessage, selectedId, showsFrame, onSelect, onAdd,
    onZoomChange, handleRef, mediaDeviceId, mediaInputRef, toolbar,
  } = props;
  const surfaceRef = useRef<HTMLDivElement>(null);
  const worldRef = useRef<HTMLDivElement>(null);
  /** The empty space behind the devices, which a right-click opens the canvas's menu on. */
  const backdropRef = useRef<HTMLDivElement>(null);
  const viewportRef = useRef<Viewport>({ x: 0, y: 0, zoom: 1 });
  /** Whether the viewport follows Zoom to Fit, refitting as the window or the devices change. */
  const fittingRef = useRef(true);
  const settleTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const [settledZoom, setSettledZoom] = useState(1);
  const [shapeVersion, setShapeVersion] = useState(0);
  // An app dropped on a device goes to that one; dropped between devices, to the selected one.
  const dropTarget = useRef<string | null>(null);
  const media = useMediaImport(connection, mediaDeviceId, (files, folders) => {
    const target = dropTarget.current ?? selectedId;
    dropTarget.current = null;
    props.installApps(target, files, folders);
  });

  const byId = useMemo(() => new Map(devices.map((device) => [device.id, device])), [devices]);
  const members = model.members;
  // The bodies, as drawn now: `shapeVersion` changes when a device turns or folds.
  const bodies = useMemo(() => {
    void shapeVersion;
    return new Map(members.map((member) => [member.id, model.body(member.id)]));
  }, [members, model, shapeVersion]);
  const boxes = useMemo(
    () => members.map((member) => memberBox(member, bodies.get(member.id) ?? { width: 1, height: 1 })),
    [members, bodies],
  );
  const boxesRef = useRef(boxes);
  boxesRef.current = boxes;
  const membersRef = useRef(members);
  membersRef.current = members;

  const viewSize = (): Size => ({
    width: surfaceRef.current?.clientWidth ?? 0, height: surfaceRef.current?.clientHeight ?? 0,
  });

  /** Draws the viewport: one transform on the world and the dots' offset, nothing rendered. */
  const apply = useCallback((next: Viewport, fitting: boolean) => {
    const surface = surfaceRef.current;
    const world = worldRef.current;
    const changed = !sameViewport(viewportRef.current, next);
    viewportRef.current = next;
    fittingRef.current = fitting;
    if (!surface || !world) return;
    world.style.transform = `translate(${next.x}px, ${next.y}px) scale(${next.zoom})`;
    world.style.setProperty('--canvas-zoom', String(next.zoom));
    let spacing = DOT_SPACING * next.zoom;
    while (spacing < 12) spacing *= 2;
    surface.style.backgroundSize = `${spacing}px ${spacing}px`;
    surface.style.backgroundPosition = `${next.x}px ${next.y}px`;
    clearTimeout(settleTimer.current);
    const report = () => {
      setSettledZoom(next.zoom);
      onZoomChange({ mode: fitting ? 'fit' : next.zoom, canZoomIn: next.zoom < MAX_ZOOM, canZoomOut: next.zoom > MIN_ZOOM });
    };
    if (changed) settleTimer.current = setTimeout(report, ZOOM_SETTLE_MS);
    else report();
  }, [onZoomChange]);
  useEffect(() => () => clearTimeout(settleTimer.current), []);

  const fit = useCallback(() => {
    const view = viewSize();
    if (!view.width || !view.height) return;
    apply(fitViewport(boxesRef.current, view), true);
  }, [apply]);

  const zoomBy = useCallback((factor: number, about?: { x: number; y: number }) => {
    const view = viewSize();
    const point = about ?? { x: view.width / 2, y: view.height / 2 };
    apply(zoomAbout(viewportRef.current, factor, point), false);
  }, [apply]);

  const reveal = useCallback((id: string) => {
    const index = membersRef.current.findIndex((member) => member.id === id);
    const box = boxesRef.current[index];
    if (!box) return;
    const next = revealBox(viewportRef.current, box, viewSize());
    if (!sameViewport(next, viewportRef.current)) apply(next, false);
  }, [apply]);

  useImperativeHandle(handleRef, () => ({
    zoomIn: () => zoomBy(ZOOM_STEP),
    zoomOut: () => zoomBy(1 / ZOOM_STEP),
    fitToWindow: fit,
    actualSize: () => {
      const view = viewSize();
      apply(zoomTo(viewportRef.current, 1, { x: view.width / 2, y: view.height / 2 }), false);
    },
    reveal,
  }), [apply, fit, reveal, zoomBy]);

  // Shown first, and while following Zoom to Fit, every device is in view.
  const shownOnce = useRef(false);
  useLayoutEffect(() => {
    if (!shownOnce.current) {
      shownOnce.current = true;
      fit();
      return;
    }
    if (fittingRef.current) fit();
  }, [boxes, fit]);
  useEffect(() => {
    const surface = surfaceRef.current;
    if (!surface) return undefined;
    const observer = new ResizeObserver(() => {
      if (fittingRef.current) fit();
    });
    observer.observe(surface);
    return () => observer.disconnect();
  }, [fit]);

  // Scrolling the background pans; Control- or Command-scroll, or a pinch, zooms about the pointer.
  // Over a device's screen the device takes the wheel first (scrolling, a watch's crown).
  useEffect(() => {
    const surface = surfaceRef.current;
    if (!surface) return undefined;
    const local = (event: MouseEvent) => {
      const bounds = surface.getBoundingClientRect();
      return { x: event.clientX - bounds.left, y: event.clientY - bounds.top };
    };
    const onWheel = (event: WheelEvent) => {
      if (event.defaultPrevented) return;
      event.preventDefault();
      if (event.ctrlKey || event.metaKey) {
        zoomBy(wheelZoomFactor(event.deltaY * (event.deltaMode === 1 ? 16 : 1)), local(event));
        return;
      }
      const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? surface.clientHeight : 1;
      apply(panBy(viewportRef.current, { x: -event.deltaX * unit, y: -event.deltaY * unit }), false);
    };
    // Safari reports a trackpad pinch as gesture events.
    let gestureScale = 1;
    const onGestureStart = (event: Event) => {
      if (event.defaultPrevented) return;
      event.preventDefault();
      gestureScale = 1;
    };
    const onGestureChange = (event: Event) => {
      if (event.defaultPrevented) return;
      event.preventDefault();
      const scale = (event as Event & { scale: number }).scale;
      zoomBy(scale / gestureScale, local(event as MouseEvent));
      gestureScale = scale;
    };
    surface.addEventListener('wheel', onWheel, { passive: false });
    surface.addEventListener('gesturestart', onGestureStart, { passive: false });
    surface.addEventListener('gesturechange', onGestureChange, { passive: false });
    return () => {
      surface.removeEventListener('wheel', onWheel);
      surface.removeEventListener('gesturestart', onGestureStart);
      surface.removeEventListener('gesturechange', onGestureChange);
    };
  }, [apply, zoomBy]);

  // Dragging the background pans; two fingers on it pan and pinch.
  const pointers = useRef(new Map<number, { x: number; y: number }>());
  /** Where the press that may turn out to be a click began; null once it is a pan or a pinch. */
  const click = useRef<{ pointer: number; x: number; y: number } | null>(null);
  const onBackgroundDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.target !== surfaceRef.current && event.target !== worldRef.current && event.target !== backdropRef.current) return;
    if (event.pointerType === 'mouse' && event.button !== 0 && event.button !== 1) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    click.current = pointers.current.size || event.button !== 0
      ? null
      : { pointer: event.pointerId, x: event.clientX, y: event.clientY };
    pointers.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
  };
  const onBackgroundMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const last = pointers.current.get(event.pointerId);
    if (!last) return;
    const others = [...pointers.current.entries()].filter(([id]) => id !== event.pointerId);
    const now = { x: event.clientX, y: event.clientY };
    const began = click.current;
    if (began && Math.hypot(now.x - began.x, now.y - began.y) >= 3) click.current = null;
    if (others.length === 1) {
      // Two fingers: the midpoint pans, the spread zooms about it.
      const other = others[0][1];
      const before = Math.hypot(last.x - other.x, last.y - other.y);
      const after = Math.hypot(now.x - other.x, now.y - other.y);
      const bounds = event.currentTarget.getBoundingClientRect();
      const mid = { x: (now.x + other.x) / 2 - bounds.left, y: (now.y + other.y) / 2 - bounds.top };
      let next = panBy(viewportRef.current, { x: (now.x - last.x) / 2, y: (now.y - last.y) / 2 });
      if (before > 0 && after > 0) next = zoomAbout(next, after / before, mid);
      apply(next, false);
    } else if (others.length === 0) {
      apply(panBy(viewportRef.current, { x: now.x - last.x, y: now.y - last.y }), false);
    }
    pointers.current.set(event.pointerId, now);
  };
  const onBackgroundUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    const clicked = event.type === 'pointerup' && click.current?.pointer === event.pointerId;
    if (pointers.current.delete(event.pointerId)) click.current = null;
    if (!clicked) return;
    // The device that was selected stops taking the keyboard with the selection.
    const focused = document.activeElement;
    if (focused instanceof HTMLElement && surfaceRef.current?.contains(focused)) focused.blur();
    props.onDeselect();
  };

  /** A device moved or resized by hand: the view stays where it is instead of refitting. */
  const update = useCallback((member: CanvasMember) => {
    if (fittingRef.current) {
      fittingRef.current = false;
      const zoom = viewportRef.current.zoom;
      onZoomChange({ mode: zoom, canZoomIn: zoom < MAX_ZOOM, canZoomOut: zoom > MIN_ZOOM });
    }
    model.update(member);
  }, [model, onZoomChange]);

  const noteShape = useCallback((id: string, shape: DeviceShapeHint | null) => {
    if (sameShape(model.shapeOf(id), shape)) return;
    model.noteShape(id, shape);
    setShapeVersion((version) => version + 1);
  }, [model]);

  const candidates = useMemo(() => addCandidates(devices, members), [devices, members]);
  const refusal = addRefusal(members);

  const addMenu = (
    <MacMenu
      side="top"
      align="start"
      trigger={(
        <button type="button" className="capsule-button" aria-label="Add Device to Canvas" title="Add Device">
          <Plus size={16} strokeWidth={1.9} aria-hidden="true" />
        </button>
      )}
    >
      {refusal && <MacMenuItem label={refusal} disabled onClick={() => {}} />}
      {refusal && (candidates.running.length > 0 || candidates.startable.length > 0) && <MacMenuSeparator />}
      {candidates.running.length > 0 && (
        <MacMenuGroup label="Running">
          {candidates.running.map((device) => (
            <MacMenuItem
              key={device.id}
              label={device.name}
              disabled={Boolean(refusal)}
              onClick={() => onAdd(device, false)}
            />
          ))}
        </MacMenuGroup>
      )}
      {candidates.startable.length > 0 && (
        <MacMenuGroup label="Start and Add">
          {candidates.startable.map((device) => (
            <MacMenuItem
              key={device.id}
              icon={<Play size={13} aria-hidden="true" />}
              label={device.name}
              disabled={Boolean(refusal) || props.bootingIds.has(device.id) || device.state === 'booting'}
              onClick={() => onAdd(device, true)}
            />
          ))}
        </MacMenuGroup>
      )}
      {!candidates.running.length && !candidates.startable.length && (
        <MacMenuItem label="No other devices to add" disabled onClick={() => {}} />
      )}
    </MacMenu>
  );

  const waiting = !ready || !connection || !protocol;

  // Delete takes the selected device off the canvas, unless the keyboard is with a device (a
  // click on its screen, or Capture Keyboard), which types it, or with a field or a menu. It is
  // heard on the window: a browser may leave the focus on the page after a click on a name.
  const selectedRef = useRef(selectedId);
  selectedRef.current = selectedId;
  const capturesRef = useRef(props.capturesKeyboard);
  capturesRef.current = props.capturesKeyboard;
  const removeRef = useRef(props.onRemove);
  removeRef.current = props.onRemove;
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Backspace' && event.key !== 'Delete') return;
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || capturesRef.current) return;
      const id = selectedRef.current;
      if (!id || !membersRef.current.some((member) => member.id === id)) return;
      const focused = document.activeElement;
      const onPage = !focused || focused === document.body;
      const onCanvas = focused instanceof HTMLElement && surfaceRef.current?.contains(focused)
        && !focused.closest('.canvas-stage, input, textarea, select, [contenteditable="true"]');
      if (!onPage && !onCanvas) return;
      event.preventDefault();
      removeRef.current(id);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  // A device dragged from the sidebar is added where it is dropped; anything else dropped here
  // is a file for the device under it, or else the selected one.
  const onSurfaceDragOver = (event: ReactDragEvent<HTMLElement>) => {
    if (!event.dataTransfer.types.includes(DEVICE_DRAG_TYPE)) {
      media.onDragOver(event);
      return;
    }
    event.preventDefault();
    event.dataTransfer.dropEffect = 'copy';
  };
  const onSurfaceDrop = (event: ReactDragEvent<HTMLElement>) => {
    const id = event.dataTransfer.getData(DEVICE_DRAG_TYPE);
    if (!id) {
      const over = (event.target as Element).closest<HTMLElement>('[data-canvas-device]');
      dropTarget.current = over?.dataset.canvasDevice ?? null;
      media.onDrop(event);
      return;
    }
    event.preventDefault();
    const device = byId.get(id);
    if (!device || membersRef.current.some((member) => member.id === id)) return;
    const bounds = event.currentTarget.getBoundingClientRect();
    onAdd(device, false, toCanvas(viewportRef.current, { x: event.clientX - bounds.left, y: event.clientY - bounds.top }));
  };

  return (
    <section
      ref={surfaceRef}
      className="canvas-surface"
      aria-label="Canvas"
      aria-roledescription="canvas"
      onPointerDown={onBackgroundDown}
      onPointerMove={onBackgroundMove}
      onPointerUp={onBackgroundUp}
      onPointerCancel={onBackgroundUp}
      onDragOver={onSurfaceDragOver}
      onDrop={onSurfaceDrop}
    >
      <MediaInput inputRef={mediaInputRef} media={media} />
      <MacContextMenu trigger={<div ref={backdropRef} className="canvas-backdrop" />}>
        {candidates.running.map((device) => (
          <MacMenuItem key={device.id} label={`Add ${device.name}`} disabled={Boolean(refusal)} onClick={() => onAdd(device, false)} />
        ))}
        {candidates.startable.map((device) => (
          <MacMenuItem
            key={device.id}
            icon={<Play size={13} aria-hidden="true" />}
            label={`Start and Add ${device.name}`}
            disabled={Boolean(refusal)}
            onClick={() => onAdd(device, true)}
          />
        ))}
        {(candidates.running.length > 0 || candidates.startable.length > 0) && <MacMenuSeparator />}
        <MacMenuItem
          label="Arrange Devices"
          disabled={!members.length}
          onClick={() => {
            model.tidy();
            fittingRef.current = true;
          }}
        />
        <MacMenuItem label="Zoom to Fit" disabled={!members.length} onClick={fit} />
      </MacContextMenu>
      <div ref={worldRef} className="canvas-world">
        {!waiting && members.map((member, index) => {
          const device = byId.get(member.id);
          const body = bodies.get(member.id);
          if (!device || !body) return null;
          return (
            <CanvasDevice
              key={member.id}
              member={member}
              box={boxes[index]}
              body={body}
              device={device}
              connection={connection}
              protocol={protocol}
              codecPreference={props.codecPreference}
              selected={member.id === selectedId}
              zoom={settledZoom}
              viewportRef={viewportRef}
              surfaceRef={surfaceRef}
              showsFrame={showsFrame}
              showTouches={props.showTouches}
              capturesKeyboard={props.capturesKeyboard && member.id === selectedId}
              booting={props.bootingIds.has(member.id)}
              shuttingDown={props.shuttingDownIds.has(member.id)}
              mirrorStopped={props.stoppedMirrorIds.has(member.id)}
              inspecting={member.id === selectedId && props.stageMode === 'inspect'}
              held={member.id === selectedId && props.stageMode !== null}
              unlockButton={member.id === selectedId && props.stageMode === null ? props.unlockButton : null}
              createInput={props.createInput}
              onSelect={onSelect}
              onStep={(step) => {
                const list = membersRef.current;
                const at = list.findIndex((entry) => entry.id === member.id);
                const next = list[(at + step + list.length) % list.length];
                if (next) {
                  onSelect(next.id);
                  surfaceRef.current?.querySelector<HTMLElement>(`[data-canvas-label="${CSS.escape(next.id)}"]`)?.focus();
                }
              }}
              onUpdate={update}
              onRemove={props.onRemove}
              onOpenAlone={props.onOpenAlone}
              onBoot={props.onBoot}
              onStartMirroring={props.onStartMirroring}
              onEngine={props.onEngine}
              onSelectedMirrorChange={props.onSelectedMirrorChange}
              onShape={noteShape}
              onInspectDown={props.onInspectDown}
              onInspectMove={props.onInspectMove}
              onInspectLeave={props.onInspectLeave}
            />
          );
        })}
      </div>

      {waiting ? (
        <div className="canvas-empty" role="status">
          <p>{waitingMessage}</p>
        </div>
      ) : !members.length && (
        <div className="canvas-empty">
          <LayoutFreeform size={26} strokeWidth={1.5} aria-hidden="true" />
          <h3 className="text-[14px] font-semibold text-primary">No Devices on the Canvas</h3>
          <p>Add devices to see them side by side and use each where it stands.</p>
          <MacMenu
            side="bottom"
            align="center"
            trigger={(
              <button type="button" className="push-button primary mt-1">
                <Plus size={14} strokeWidth={2} aria-hidden="true" />
                Add Device
              </button>
            )}
          >
            {candidates.running.map((device) => (
              <MacMenuItem key={device.id} label={device.name} onClick={() => onAdd(device, false)} />
            ))}
            {candidates.running.length > 0 && candidates.startable.length > 0 && <MacMenuSeparator />}
            {candidates.startable.map((device) => (
              <MacMenuItem
                key={device.id}
                icon={<Play size={13} aria-hidden="true" />}
                label={`Start ${device.name}`}
                onClick={() => onAdd(device, true)}
              />
            ))}
            {!candidates.running.length && !candidates.startable.length && (
              <MacMenuItem label="No devices to add" disabled onClick={() => {}} />
            )}
          </MacMenu>
        </div>
      )}

      <MediaNotice media={media} />

      {!waiting && (
        <div className="canvas-bar">
          <div className="capsule">
            <MacTooltip label="Add Device" side="top">{addMenu}</MacTooltip>
            {connection && !connection.config?.fleetHub && connection.config?.storageKey === props.comparison.host && <CompareDevices
              comparison={props.comparison} devices={devices} members={members} link={connection} booting={props.bootingIds}
              add={onAdd} boot={props.onBoot} inspect={id => { onSelect(id); reveal(id); }}
            />}
          </div>
          <div className="canvas-bar-controls">{toolbar}</div>
          <div className="capsule">
            <MacTooltip label="Arrange in a Row" side="top">
              <button
                type="button"
                className="capsule-button"
                aria-label="Arrange in a Row"
                disabled={!members.length}
                onClick={() => {
                  model.tidy();
                  fittingRef.current = true;
                }}
              >
                <AlignHorizontalSpaceAround size={16} strokeWidth={1.8} aria-hidden="true" />
              </button>
            </MacTooltip>
          </div>
        </div>
      )}
    </section>
  );
}

interface CanvasDeviceProps {
  unlockButton: ReactNode;
  member: CanvasMember;
  box: Rect;
  body: Body;
  device: Device;
  connection: Connection | null;
  protocol: Protocol | null;
  codecPreference: StreamCodecPreference;
  selected: boolean;
  /** The zoom the stream is sized for: the viewport's, once it has settled. */
  zoom: number;
  viewportRef: { readonly current: Viewport };
  surfaceRef: { readonly current: HTMLDivElement | null };
  showsFrame: boolean;
  showTouches: boolean;
  capturesKeyboard: boolean;
  booting: boolean;
  shuttingDown: boolean;
  mirrorStopped: boolean;
  inspecting: boolean;
  held: boolean;
  createInput: CanvasPanelProps['createInput'];
  onSelect: (id: string) => void;
  onStep: (step: 1 | -1) => void;
  onUpdate: (member: CanvasMember) => void;
  onRemove: (id: string) => void;
  onOpenAlone: (id: string) => void;
  onBoot: (device: Device) => void;
  onStartMirroring: (device: Device) => void;
  onEngine: CanvasPanelProps['onEngine'];
  onSelectedMirrorChange: () => void;
  onShape: (id: string, shape: DeviceShapeHint | null) => void;
  onInspectDown: (event: ReactPointerEvent) => void;
  onInspectMove: (event: ReactPointerEvent) => void;
  onInspectLeave: () => void;
}

interface DeviceMessage {
  style?: 'busy' | 'start' | 'warning';
  title?: string;
  text?: string;
  button?: { label: string; action: () => void; help?: string };
}

/** What a device shows on its black screen while it has no picture. */
function deviceMessage(
  device: Device,
  status: MirrorStatus,
  reason: string,
  { booting, shuttingDown, mirrorStopped }: { booting: boolean; shuttingDown: boolean; mirrorStopped: boolean },
  actions: { boot: () => void; startMirroring: () => void; retry: () => void },
): DeviceMessage | null {
  if (shuttingDown || device.state === 'shuttingDown') return { style: 'busy', text: 'Shutting Down…' };
  if (device.state !== 'booted') {
    if (booting || device.state === 'booting') return { style: 'busy', text: startingText(device) };
    if (device.state === 'shutdown' && device.canBoot) {
      return { style: 'start', button: { label: 'Start', help: `Start ${device.name}`, action: actions.boot } };
    }
    if (device.state === 'unavailable') {
      return {
        style: 'warning',
        title: device.unavailabilityReason?.trim() || 'Unavailable',
        text: unavailabilityAdvice(device),
      };
    }
    return { text: describeState(device) };
  }
  if (mirrorStopped) {
    return {
      title: 'Mirroring Stopped',
      text: 'The device keeps running, and agents can still use it.',
      button: { label: 'Start Mirroring', action: actions.startMirroring },
    };
  }
  if (status === 'ended') return { text: reason, button: { label: 'Try Again', action: actions.retry } };
  if (status !== 'live') return { style: 'busy', text: 'Connecting…' };
  return null;
}

const CanvasDevice = memo(function CanvasDevice({
  member, box, body, device, connection, protocol, codecPreference, selected, zoom, viewportRef, surfaceRef,
  showsFrame, showTouches, capturesKeyboard, booting, shuttingDown, mirrorStopped, inspecting, held, unlockButton, createInput,
  onSelect, onStep, onUpdate, onRemove, onOpenAlone, onBoot, onStartMirroring, onEngine, onSelectedMirrorChange,
  onShape, onInspectDown, onInspectMove, onInspectLeave,
}: CanvasDeviceProps) {
  const { id, name } = device;
  const stageRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const modelCanvasRef = useRef<HTMLCanvasElement>(null);
  const modelOverlayRef = useRef<SVGSVGElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const homeButtonRef = useRef<HTMLDivElement>(null);
  const hingeRef = useRef<HTMLDivElement>(null);
  const foldPanelsRef = useRef<HTMLDivElement>(null);
  const cutoutRef = useRef<HTMLDivElement>(null);
  const overlayRef = useRef<HTMLDivElement>(null);
  const highlightRef = useRef<HTMLDivElement>(null);
  const engineRef = useRef<CanvasEngine | null>(null);
  const [touches] = useState(() => new TouchStore(showTouches));
  const [view, setView] = useState<{ status: MirrorStatus; reason: string }>({ status: 'idle', reason: '' });
  /** The closed foldable's shape while its box keeps the open body's place, for the selection. */
  const [outlineShape, setOutlineShape] = useState<DeviceShapeHint | null>(null);
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const inViewRef = useRef(true);
  const deviceRef = useRef(device);
  deviceRef.current = device;
  const callbacks = useRef({ onShape, onSelectedMirrorChange });
  callbacks.current = { onShape, onSelectedMirrorChange };

  const showsFrameRef = useRef(showsFrame);
  showsFrameRef.current = showsFrame;
  useLayoutEffect(() => touches.setEnabled(showTouches), [touches, showTouches]);

  // One mirror and one input controller for as long as the device is on the canvas.
  useLayoutEffect(() => {
    const stage = stageRef.current;
    const canvas = canvasRef.current;
    if (!stage || !canvas || !connection || !protocol) return undefined;
    let mounted = true;
    let input: InputController | null = null;
    // A foldable drawn in 3D keeps the place of its open body on the canvas, closed or open: the
    // model folds inside it, and a box that changed size as the display switched, partway through
    // the fold, drew the turning model at another size and threw it about.
    let openShape: DeviceShapeHint | null = null;
    let coverShape: DeviceShapeHint | null = null;
    const mirror: Mirror = new Mirror({
      protocol,
      connection,
      stage,
      canvas,
      codecPreference,
      keepsEnded: () => pageSessions.keepsSessions,
      inUse: () => Boolean(input?.isTouching),
      canRestartLegacy: id => pageSessions.view(id) === 'open' && !pageSessions.isTakingOver(id),
      onEnded: (deviceId, reason) => pageSessions.streamEnded(deviceId, reason),
      modelCanvas: modelCanvasRef.current,
      modelOverlay: modelOverlayRef.current,
      frame: {
        body: bodyRef.current,
        cutout: cutoutRef.current,
        homeButton: homeButtonRef.current,
        hinge: hingeRef.current,
        foldPanels: foldPanelsRef.current,
      },
      displayScale: zoom,
      onChange: () => {
        if (!mounted) return;
        input?.syncDisplay();
        const { status, reason, info } = mirror;
        setView((old) => (old.status === status && old.reason === reason ? old : { status, reason }));
        const shape: DeviceShapeHint | null = info && info.pointWidth > 0 && status !== 'ended' && status !== 'idle'
          ? {
            pointWidth: info.pointWidth,
            pointHeight: info.pointHeight,
            turns: protocol.quarterTurns(mirror.orientation),
            foldable: Boolean(mirror.posture),
          }
          : null;
        if (shape?.foldable) {
          if (foldableDisplayKind(shape.pointWidth, shape.pointHeight) === 'inner') openShape = shape;
          else coverShape = shape;
        }
        const heldOpen = Boolean(shape?.foldable && openShape && mirror.isModel3D && deviceRef.current.platform === 'ios');
        callbacks.current.onShape(id, heldOpen ? openShape : shape);
        // The selection outlines the body as it is now: the closed one inside the open body's box.
        // The cover display takes over as a fold begins, so the outline closes in with the fold.
        const closed = heldOpen && shape && coverShape === shape ? coverShape : null;
        setOutlineShape((old) => (sameShape(old ?? undefined, closed) ? old : closed));
        if (selectedRef.current) callbacks.current.onSelectedMirrorChange();
      },
    });
    mirror.setShowsFrame(showsFrameRef.current);
    // The page outlives a mirror on every layout or codec change, even without a disconnect.
    const carriedEnd = pageSessions.keepsSessions
      ? pageSessions.takeCarriedEnd(id) ?? pageSessions.endedStreams.getSnapshot().get(id) : undefined;
    if (carriedEnd !== undefined) mirror.restoreEnded(id, carriedEnd);
    const controller = createInput(mirror, stage, touches);
    input = controller;
    const engine: CanvasEngine = {
      deviceId: id,
      mirror,
      input: controller,
      stage,
      overlay: overlayRef.current!,
      highlight: highlightRef.current!,
      restart: () => {
        controller.cancelAll();
        pageSessions.open(id);
        mirror.stop();
        const kind = pageSessions.view(id);
        if (kind !== 'idle' && deviceRef.current.state === 'booted') void mirror.show(id, deviceRef.current, kind === 'preview');
      },
    };
    engineRef.current = engine;
    onEngine(id, engine);
    const stopWatching = watchInView(stage, stage.closest('.canvas-surface'), (shows) => {
      inViewRef.current = shows;
      mirror.setInView(shows || selectedRef.current);
    });
    return () => {
      mounted = false;
      stopWatching();
      engineRef.current = null;
      onEngine(id, null);
      controller.destroy();
      mirror.destroy();
    };
    // The mirror is made again only for another connection, protocol or codec.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connection, protocol, codecPreference, id]);

  useEffect(() => engineRef.current?.mirror.setShowsFrame(showsFrame), [showsFrame]);

  // Someone else's device shows who has it instead of its picture.
  const sessions = useSessions();
  const takingOver = useTakingOver(id);
  const hold = sessions.byDevice.get(id);
  const intent = pageSessions.view(id);
  const cover = heldCover(name, hold, useSessionClock(sessions));

  // The picture runs while the device does, unless the person stopped it. A stream that ended
  // while someone else has the device stays ended (see `streamStep`).
  const streamable = device.state === 'booted' && !mirrorStopped && Boolean(connection?.isConnected);
  useEffect(() => {
    const engine = engineRef.current;
    if (!engine) return;
    const step = streamStep({
      wanted: id, streamable, session: hold, shown: engine.mirror.deviceId, status: engine.mirror.status,
      lost: engine.mirror.endedByConnection, kept: pageSessions.keepsSessions, takingOver,
    });
    if (step === 'start') {
      const kind = pageSessions.view(id);
      if (kind === 'idle' || (pageSessions.keepsSessions && pageSessions.endedStreams.getSnapshot().has(id))) return;
      engine.input.cancelAll();
      void engine.mirror.show(id, deviceRef.current, kind === 'preview');
    } else if (step === 'stop') {
      engine.input.cancelAll();
      engine.mirror.stop();
    }
  }, [streamable, hold, takingOver, id, connection, protocol, codecPreference, intent]);

  useEffect(() => engineRef.current?.mirror.updateDevice(device), [device]);

  // The toolbar, the keyboard and the inspector use the selected device's picture wherever it is.
  useEffect(() => {
    engineRef.current?.mirror.setInView(inViewRef.current || selected);
  }, [selected]);

  // Changing selection must leave every decoder running. Only a change in drawn size needs a new stream.
  useEffect(() => {
    engineRef.current?.mirror.setDisplayScale(zoom);
  }, [zoom]);
  // Route the next keystroke with the selection, including when the controller
  // was just recreated and the inspector still owns the stage.
  useLayoutEffect(() => {
    const input = engineRef.current?.input;
    input?.setCapturesKeyboard(capturesKeyboard, selected);
    input?.setHeld(held);
  }, [capturesKeyboard, selected, held, connection, protocol, codecPreference, id]);

  const margin = stageMargin(box, showsFrame);
  const live = view.status === 'live';
  const message: DeviceMessage | null = cover ? {
    title: cover.title,
    text: cover.text,
    button: cover.takeOver ? { label: 'Take Over…', action: () => pageSessions.askTakeOver(device, hold) } : undefined,
  } : streamable && view.status === 'idle' && intent === 'idle' ? {
    title: name,
    button: { label: 'Open', action: () => engineRef.current?.restart() },
  } : deviceMessage(device, view.status, view.reason, { booting, shuttingDown, mirrorStopped }, {
    boot: () => onBoot(deviceRef.current),
    startMirroring: () => onStartMirroring(deviceRef.current),
    retry: () => engineRef.current?.restart(),
  });

  // Dragging the label moves the device; the corner handle resizes it.
  const drag = useRef<{ pointer: number; startX: number; startY: number; member: CanvasMember; moved: boolean } | null>(null);
  const onLabelDown = (event: ReactPointerEvent<HTMLElement>) => {
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    onSelect(id);
    // Not every browser gives a clicked button the keyboard, and Delete here removes the device.
    event.currentTarget.focus({ preventScroll: true });
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { pointer: event.pointerId, startX: event.clientX, startY: event.clientY, member, moved: false };
  };
  const onLabelMove = (event: ReactPointerEvent<HTMLElement>) => {
    const state = drag.current;
    if (!state || state.pointer !== event.pointerId) return;
    const dx = event.clientX - state.startX;
    const dy = event.clientY - state.startY;
    if (!state.moved && Math.hypot(dx, dy) < 3) return;
    state.moved = true;
    const zoomNow = viewportRef.current.zoom;
    onUpdate(moveMember(state.member, { x: dx / zoomNow, y: dy / zoomNow }));
  };
  const onLabelUp = () => {
    drag.current = null;
  };
  const onLabelKey = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (event.key === 'ArrowRight' || event.key === 'ArrowDown') {
      event.preventDefault();
      onStep(1);
    } else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') {
      event.preventDefault();
      onStep(-1);
    } else if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      onSelect(id);
      stageRef.current?.focus({ preventScroll: true });
    }
  };

  const resizing = useRef<number | null>(null);
  const canvasPoint = (event: ReactPointerEvent) => {
    const bounds = surfaceRef.current?.getBoundingClientRect();
    return toCanvas(viewportRef.current, { x: event.clientX - (bounds?.left ?? 0), y: event.clientY - (bounds?.top ?? 0) });
  };
  const onHandleDown = (event: ReactPointerEvent<HTMLElement>) => {
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    event.currentTarget.setPointerCapture(event.pointerId);
    resizing.current = event.pointerId;
  };
  const onHandleMove = (event: ReactPointerEvent<HTMLElement>) => {
    if (resizing.current !== event.pointerId) return;
    onUpdate(resizeFromCorner(member, body, canvasPoint(event)));
  };
  const onHandleUp = () => {
    resizing.current = null;
  };

  const label = `${name}${selected ? ', selected' : ''}`;
  const outlined = outlineShape ? bodyPoints(device, outlineShape, showsFrame) : body;
  const outlineX = Math.max(0, (box.width - outlined.width * member.scale) / 2);
  const outlineY = Math.max(0, (box.height - outlined.height * member.scale) / 2);
  const style = {
    left: `${box.x - margin}px`,
    top: `${box.y - margin}px`,
    width: `${box.width + 2 * margin}px`,
    height: `${box.height + 2 * margin}px`,
    '--box-width': `${box.width}px`,
    '--outline-radius': showsFrame ? outlined.corners.map((radius) => `${radius * member.scale}px`).join(' ') : '4px',
    '--outline-x': `${outlineX}px`,
    '--outline-y': `${outlineY}px`,
    '--margin': `${margin}px`,
    // The body and its buttons in the model's own metal.
    ...deviceMetalProperties(device),
  } as CSSProperties;

  return (
    <div
      className="canvas-device"
      role="group"
      aria-label={label}
      data-canvas-device={id}
      data-selected={String(selected)}
      style={style}
      onPointerDownCapture={(event) => {
        if (!selected) onSelect(id);
        if (event.target === stageRef.current || stageRef.current?.contains(event.target as Node)) {
          stageRef.current?.focus({ preventScroll: true });
        }
      }}
    >
      <div
        ref={stageRef}
        className="stage canvas-stage"
        tabIndex={0}
        role="application"
        aria-label={`${name} screen`}
        aria-describedby="canvas-stage-hint"
        data-live={String(live)}
        data-inspecting={String(held)}
      >
        <div ref={bodyRef} className="device-body" aria-hidden="true" hidden>
          <div ref={homeButtonRef} className="device-home-button" hidden />
        </div>
        <canvas ref={canvasRef} className="screen" hidden />
        <div ref={hingeRef} className="device-hinge" aria-hidden="true" hidden />
        <div ref={foldPanelsRef} className="fold-panels" aria-hidden="true" hidden />
        <div ref={cutoutRef} className="device-cutout" aria-hidden="true" hidden />
        <canvas ref={modelCanvasRef} className="foldable-3d" aria-hidden="true" hidden />
        <svg ref={modelOverlayRef} className="foldable-3d-overlay" aria-hidden="true" />
        <div ref={overlayRef} className="screen-overlay" aria-hidden="true" hidden>
          <div ref={highlightRef} className="element-highlight" />
        </div>
        <TouchRings store={touches} />
        {inspecting && (
          <div
            className="inspect-layer"
            aria-hidden="true"
            onPointerDown={onInspectDown}
            onPointerMove={onInspectMove}
            onPointerLeave={onInspectLeave}
            onPointerUp={(event) => { event.preventDefault(); event.stopPropagation(); }}
            onClick={(event) => { event.preventDefault(); event.stopPropagation(); }}
            onContextMenu={(event) => { event.preventDefault(); event.stopPropagation(); }}
          />
        )}
        {(!live || message) && (
          <DevicePlaceholder device={device} showsFrame={showsFrame} standalone={false}>
            {message && <CanvasMessage message={message} />}
          </DevicePlaceholder>
        )}
        {unlockButton}
      </div>

      {selected && <div className="canvas-outline" aria-hidden="true" />}

      <div className="canvas-label-row">
        <MacContextMenu
          trigger={(
            <button
              type="button"
              className="canvas-label"
              data-canvas-label={id}
              aria-label={`${name}, ${describeSystem(device)}${selected ? ', selected' : ''}`}
              aria-pressed={selected}
              aria-keyshortcuts="ArrowLeft ArrowRight Delete"
              title={`${name}. Drag to move; arrow keys choose another device, Delete removes this one.`}
              onPointerDown={onLabelDown}
              onPointerMove={onLabelMove}
              onPointerUp={onLabelUp}
              onPointerCancel={onLabelUp}
              onKeyDown={onLabelKey}
            >
              {name}
            </button>
          )}
        >
          <MacMenuItem label="Open Alone" onClick={() => onOpenAlone(id)} />
          {device.state === 'shutdown' && device.canBoot && (
            <MacMenuItem icon={<Power size={13} aria-hidden="true" />} label="Start" onClick={() => onBoot(device)} />
          )}
          <MacMenuSeparator />
          <MacMenuItem label="Remove from Canvas" onClick={() => onRemove(id)} />
        </MacContextMenu>
        <button
          type="button"
          className="canvas-remove"
          aria-label={`Remove ${name} from Canvas`}
          title="Remove from Canvas"
          onClick={() => onRemove(id)}
        >
          <X size={11} strokeWidth={2.4} aria-hidden="true" />
        </button>
      </div>

      {selected && (
        <div
          className="canvas-handle"
          role="presentation"
          title="Drag to resize"
          onPointerDown={onHandleDown}
          onPointerMove={onHandleMove}
          onPointerUp={onHandleUp}
          onPointerCancel={onHandleUp}
        />
      )}
    </div>
  );
});

function CanvasMessage({ message }: { message: DeviceMessage }) {
  const { style, title, text, button } = message;
  return (
    <div className="placeholder-message" role="status">
      {style === 'busy' && <Loader2 className="placeholder-spinner animate-spin" strokeWidth={2} aria-hidden />}
      {style === 'warning' && <AlertTriangle className="placeholder-warning" strokeWidth={2} aria-hidden />}
      {title && <h3 className="placeholder-title">{title}</h3>}
      {text && <p className="placeholder-text">{text}</p>}
      {button && (
        <button
          type="button"
          className={style === 'warning' ? 'push-button' : 'push-button primary'}
          title={button.help}
          onClick={button.action}
        >
          {style === 'start' && <Power className="w-[14px] h-[14px]" strokeWidth={2.4} aria-hidden />}
          {button.label}
        </button>
      )}
    </div>
  );
}
