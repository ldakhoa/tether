// Pointer and keyboard on the mirrored screen, sent to the device.

import { isModifierUsage, modifierBits, usageForCode } from './hid.ts';
import type { Connection } from './connection.ts';
import type { Mirror, TouchTarget } from './mirror.ts';
import type { Orientation, Point, Protocol } from '../types.ts';

/** Command shortcuts sent to the device rather than left to the browser. */
const DEVICE_COMMAND_KEYS = new Set([
  'KeyA', 'KeyB', 'KeyC', 'KeyI', 'KeyU', 'KeyX', 'KeyZ',
  'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Backspace', 'Delete', 'Enter',
]);

type TouchPhase = 'began' | 'moved' | 'ended' | 'cancelled';

const WHEEL_IDLE_MS = 120;
const WHEEL_LINE_PX = 16;
const HOME_WHEEL_THRESHOLD = 28;
const HOME_WHEEL_COOLDOWN_MS = 180;

interface HomeWheel {
  accumulated: number;
  triggered: boolean;
  timer: ReturnType<typeof setTimeout> | undefined;
}

interface WheelDrag {
  target: TouchTarget;
  streamId: number | null;
  orientation: Orientation;
  model3D: boolean;
  anchor: Point;
  view: Point;
  next: Point;
  sent: Point | null;
}

interface TrackedPointer {
  target: TouchTarget;
  fingers: number[];
  x: number;
  y: number;
  viewX: number;
  viewY: number;
}

export interface InputControllerOptions {
  protocol: Protocol;
  connection: Connection;
  mirror: Mirror;
  stage: HTMLElement;
  onTouchVisual?: (touches: Array<{ id: number; x: number; y: number }>) => void;
}

export class InputController {
  #protocol: Protocol;
  #connection: Connection;
  #mirror: Mirror;
  #stage: HTMLElement;
  #onTouchVisual?: (touches: Array<{ id: number; x: number; y: number }>) => void;
  #capturesKeyboard = false;
  #pointers = new Map<number, TrackedPointer>();
  #wheel: WheelDrag | null = null;
  #wheelFrame: number | undefined;
  #wheelTimer: ReturnType<typeof setTimeout> | undefined;
  #homeWheel: HomeWheel | null = null;
  #cleanups: Array<() => void> = [];

  constructor({ protocol, connection, mirror, stage, onTouchVisual }: InputControllerOptions) {
    this.#protocol = protocol;
    this.#connection = connection;
    this.#mirror = mirror;
    this.#stage = stage;
    this.#onTouchVisual = onTouchVisual;

    const listen = <T extends Event>(
      target: EventTarget,
      type: string,
      handler: (event: T) => void,
      options?: AddEventListenerOptions,
    ): void => {
      const wrapped = handler as EventListener;
      target.addEventListener(type, wrapped, options);
      this.#cleanups.push(() => target.removeEventListener(type, wrapped));
    };

    listen<PointerEvent>(stage, 'pointerdown', (event) => this.#down(event));
    listen<PointerEvent>(stage, 'pointermove', (event) => this.#move(event));
    listen<PointerEvent>(stage, 'pointerleave', () => {
      this.#stage.dataset.overButton = 'false';
      this.#finishWheel('cancelled');
      this.#resetHomeWheel();
    });
    listen<WheelEvent>(stage, 'wheel', (event) => this.#scroll(event), { passive: false });
    listen(window, 'blur', () => {
      this.#finishWheel('cancelled');
      this.#resetHomeWheel();
    });
    listen<PointerEvent>(stage, 'pointerup', (event) => this.#up(event, 'ended'));
    listen<PointerEvent>(stage, 'pointercancel', (event) => this.#up(event, 'cancelled'));
    listen<PointerEvent>(stage, 'lostpointercapture', (event) => this.#up(event, 'cancelled'));
    listen<MouseEvent>(stage, 'contextmenu', (event) => {
      if (this.#mirror.capabilities?.touch) event.preventDefault();
    });
    listen<KeyboardEvent>(stage, 'keydown', (event) => this.#key(event, false));
    listen<KeyboardEvent>(window, 'keydown', (event) => {
      if (!this.#capturesKeyboard) return;
      if (event.target === this.#stage) return;
      if (isEditableTarget(event.target)) return;
      this.#key(event, true);
    });
    listen<ClipboardEvent>(document, 'paste', (event) => this.#paste(event));
  }

  setCapturesKeyboard(enabled: boolean): void {
    this.#capturesKeyboard = Boolean(enabled);
  }

  destroy(): void {
    this.cancelAll();
    for (const cleanup of this.#cleanups) cleanup();
    this.#cleanups = [];
  }

  /** Lets go of every finger, e.g. when the stream stops. */
  cancelAll(): void {
    this.#finishWheel('cancelled');
    this.#resetHomeWheel();
    for (const [pointerId, pointer] of this.#pointers) {
      this.#pointers.delete(pointerId);
      this.#sendLast(pointer, 'cancelled');
    }
    this.#emitTouchVisuals();
  }

  /** Releases old pointers when the stream or the displayed screen changes. */
  syncDisplay(): void {
    const target = this.#mirror.touchTarget;
    const wheel = this.#wheel;
    if (wheel && (!sameTarget(wheel.target, target) || wheel.streamId !== this.#mirror.streamId
      || wheel.orientation !== this.#mirror.orientation || wheel.model3D !== this.#mirror.isModel3D)) {
      this.#finishWheel('cancelled');
    }
    if (this.#homeWheel && !target) this.#resetHomeWheel();
    let changed = false;
    for (const [pointerId, pointer] of this.#pointers) {
      if (sameTarget(pointer.target, target)) continue;
      this.#pointers.delete(pointerId);
      this.#sendLast(pointer, 'cancelled');
      changed = true;
    }
    if (changed) this.#emitTouchVisuals();
  }

  // MARK: Pointer

  #viewPoint(event: MouseEvent): Point {
    const bounds = this.#stage.getBoundingClientRect();
    return {
      x: event.clientX - bounds.left + this.#stage.scrollLeft,
      y: event.clientY - bounds.top + this.#stage.scrollTop,
    };
  }

  #normalised(view: Point, clamped: boolean): Point | undefined {
    if (this.#mirror.isModel3D) {
      return this.#mirror.viewToNative3D(view.x, view.y, clamped);
    }
    const info = this.#mirror.info;
    const screen = this.#mirror.frame;
    if (!info || !screen) return undefined;
    const flat = this.#mirror.flatPoint(view.x, view.y);
    const x = flat.x - screen.x;
    const y = flat.y - screen.y;
    if (!clamped && !this.#mirror.acceptsPoint(x, y)) return undefined;
    return this.#protocol.viewToNative(x, y, screen.width, screen.height, info.pointWidth,
      info.pointHeight, this.#mirror.orientation, clamped);
  }

  #down(event: PointerEvent): void {
    const capabilities = this.#mirror.capabilities;
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    if (this.#mirror.isModel3D && capabilities?.buttons && this.#mirror.deviceId) {
      const bounds = this.#stage.getBoundingClientRect();
      const hitButton = this.#mirror.model3DHitButton(
        event.clientX - bounds.left + this.#stage.scrollLeft,
        event.clientY - bounds.top + this.#stage.scrollTop,
      );
      if (hitButton) {
        this.#finishWheel('cancelled');
        event.preventDefault();
        this.#stage.focus({ preventScroll: true });
        this.#connection.send({ type: 'button', deviceId: this.#mirror.deviceId, button: hitButton });
        return;
      }
    }
    const target = this.#mirror.touchTarget;
    if (!target || !capabilities?.touch) return;
    this.#stage.focus({ preventScroll: true });
    const view = this.#viewPoint(event);
    const onScreen = this.#normalised(view, false);
    const homeEdge = onScreen ? undefined : this.#homeEdgePoint(view);
    if (!onScreen && !homeEdge?.onChin) return;
    this.#finishWheel('cancelled');
    this.#resetHomeWheel();
    const touch = event.pointerType === 'touch';
    let fingers: number[];
    if (touch) {
      const used = new Set([...this.#pointers.values()].flatMap((pointer) => pointer.fingers));
      let finger = 0;
      while (used.has(finger)) finger += 1;
      if (finger > 0 && !capabilities.multiTouch) return;
      fingers = [finger];
    } else {
      if ([...this.#pointers.values()].some((pointer) => pointer.fingers.includes(0))) return;
      fingers = event.altKey && capabilities.multiTouch ? [0, 1] : [0];
    }
    event.preventDefault();
    this.#stage.setPointerCapture(event.pointerId);
    const pointer: TrackedPointer = {
      target,
      fingers,
      x: 0,
      y: 0,
      viewX: view.x,
      viewY: view.y,
    };
    this.#pointers.set(event.pointerId, pointer);
    this.#sendPointer(event, pointer, 'began');
    this.#emitTouchVisuals();
  }

  #move(event: PointerEvent): void {
    const pointer = this.#pointers.get(event.pointerId);
    if (!pointer) {
      const view = this.#viewPoint(event);
      if (this.#wheel && !this.#normalised(view, false)) {
        this.#finishWheel('cancelled');
      }
      if (this.#homeWheel && !this.#homeWheel.triggered && !this.#homeEdgePoint(view)) {
        this.#resetHomeWheel();
      }
      if (this.#mirror.isModel3D && this.#mirror.capabilities?.buttons) {
        const bounds = this.#stage.getBoundingClientRect();
        const hit = this.#mirror.model3DHitButton(
          event.clientX - bounds.left + this.#stage.scrollLeft,
          event.clientY - bounds.top + this.#stage.scrollTop,
        );
        this.#stage.dataset.overButton = hit ? 'true' : 'false';
      } else if (this.#stage.dataset.overButton === 'true') {
        this.#stage.dataset.overButton = 'false';
      }
      return;
    }
    event.preventDefault();
    this.#sendPointer(event, pointer, 'moved');
    this.#emitTouchVisuals();
  }

  #up(event: PointerEvent, phase: TouchPhase): void {
    const pointer = this.#pointers.get(event.pointerId);
    if (!pointer) return;
    this.#pointers.delete(event.pointerId);
    if (event.type !== 'lostpointercapture') {
      this.#sendPointer(event, pointer, phase);
    } else {
      this.#sendLast(pointer, phase);
    }
    this.#emitTouchVisuals();
  }

  #sendPointer(event: PointerEvent, pointer: TrackedPointer, phase: TouchPhase): void {
    const view = this.#viewPoint(event);
    pointer.viewX = view.x;
    pointer.viewY = view.y;
    const point = this.#normalised(view, true);
    if (!point) return;
    pointer.x = point.x;
    pointer.y = point.y;
    this.#sendLast(pointer, phase);
  }

  #emitTouchVisuals(): void {
    if (!this.#onTouchVisual) return;
    const active: Array<{ id: number; x: number; y: number }> = [];
    const screen = this.#mirror.frame;
    for (const [id, pointer] of this.#pointers) {
      active.push({ id: id * 2, x: pointer.viewX, y: pointer.viewY });
      if (pointer.fingers.length === 2 && screen) {
        const cx = screen.x + screen.width / 2;
        const cy = screen.y + screen.height / 2;
        active.push({ id: id * 2 + 1, x: 2 * cx - pointer.viewX, y: 2 * cy - pointer.viewY });
      }
    }
    this.#onTouchVisual(active);
  }

  #sendLast(pointer: TrackedPointer, phase: TouchPhase): void {
    const touches = [{ finger: pointer.fingers[0], phase, x: pointer.x, y: pointer.y }];
    if (pointer.fingers.length === 2) {
      touches.push({ finger: pointer.fingers[1], phase, x: 1 - pointer.x, y: 1 - pointer.y });
    }
    this.#connection.send({ ...pointer.target, touches });
  }

  // MARK: Wheel

  #homeEdgePoint(view: Point): { view: Point; native: Point; onChin: boolean } | undefined {
    if (this.#mirror.allowsHomeGesture === false) return undefined;
    const screen = this.#mirror.screenBounds;
    if (!screen || screen.width <= 0 || screen.height <= 0) return undefined;
    const flat = this.#mirror.isModel3D ? view : this.#mirror.flatPoint(view.x, view.y);
    if (flat.x < screen.x || flat.x > screen.x + screen.width) return undefined;
    const bottom = screen.y + screen.height;
    const chin = this.#mirror.homeGestureChin ?? 24;
    const strip = Math.min(24, Math.max(12, screen.height * 0.04));
    const onChin = chin > 0 && flat.y > bottom && flat.y <= bottom + chin;
    const onStrip = flat.y >= bottom - strip && flat.y <= bottom;
    if (!onChin && !onStrip) return undefined;
    const edgeView = { x: view.x, y: bottom - 0.5 };
    const native = this.#normalised(edgeView, true);
    if (!native) return undefined;
    return { view: edgeView, native, onChin };
  }

  #resetHomeWheel(): void {
    if (!this.#homeWheel) return;
    clearTimeout(this.#homeWheel.timer);
    this.#homeWheel = null;
  }

  #triggerHome(target: TouchTarget, edgeView: Point, edgeNative: Point): void {
    if (this.#mirror.capabilities?.buttons && this.#mirror.deviceId) {
      this.#connection.send({ type: 'button', deviceId: this.#mirror.deviceId, button: 'home' });
      return;
    }
    const screen = this.#mirror.screenBounds;
    const midView = screen
      ? { x: edgeView.x, y: screen.y + screen.height * 0.45 }
      : edgeView;
    const midNative = this.#normalised(midView, true) ?? edgeNative;
    this.#connection.send({ ...target, touches: [{ finger: 0, phase: 'began', ...edgeNative }] });
    this.#connection.send({ ...target, touches: [{ finger: 0, phase: 'moved', ...midNative }] });
    this.#connection.send({ ...target, touches: [{ finger: 0, phase: 'ended', ...midNative }] });
  }

  #scroll(event: WheelEvent): void {
    const target = this.#mirror.touchTarget;
    const screen = this.#mirror.screenBounds;
    if (event.ctrlKey || !target || !screen || !this.#mirror.capabilities?.touch || this.#pointers.size) {
      this.#finishWheel('cancelled');
      this.#resetHomeWheel();
      return;
    }
    const view = this.#viewPoint(event);
    const hit = this.#normalised(view, false);
    const home = this.#homeEdgePoint(view);
    if (!hit && !home?.onChin) {
      this.#finishWheel('cancelled');
      this.#resetHomeWheel();
      return;
    }
    // Read deltaMode first, since browsers can report different units to callers that skip it.
    const mode = event.deltaMode;
    const dx = event.deltaX * (mode === 1 ? WHEEL_LINE_PX : mode === 2 ? this.#stage.clientWidth : 1);
    const dy = event.deltaY * (mode === 1 ? WHEEL_LINE_PX : mode === 2 ? this.#stage.clientHeight : 1);
    if (!Number.isFinite(dx) || !Number.isFinite(dy) || (dx === 0 && dy === 0)) return;
    this.syncDisplay();
    if (this.#homeWheel?.triggered) {
      event.preventDefault();
      clearTimeout(this.#homeWheel.timer);
      this.#homeWheel.timer = setTimeout(() => this.#resetHomeWheel(), HOME_WHEEL_COOLDOWN_MS);
      return;
    }
    if (!this.#wheel && home && dy > 0 && dy > Math.abs(dx) * 1.2) {
      event.preventDefault();
      const gesture = this.#homeWheel ??= { accumulated: 0, triggered: false, timer: undefined };
      gesture.accumulated += dy;
      clearTimeout(gesture.timer);
      if (gesture.accumulated >= HOME_WHEEL_THRESHOLD) {
        gesture.triggered = true;
        this.#triggerHome(target, home.view, home.native);
        gesture.timer = setTimeout(() => this.#resetHomeWheel(), HOME_WHEEL_COOLDOWN_MS);
      } else {
        gesture.timer = setTimeout(() => this.#resetHomeWheel(), WHEEL_IDLE_MS);
      }
      return;
    }
    if (this.#homeWheel) this.#resetHomeWheel();
    if (!hit) {
      this.#finishWheel('cancelled');
      return;
    }
    const wheel = this.#wheel ??= {
      target,
      streamId: this.#mirror.streamId,
      orientation: this.#mirror.orientation,
      model3D: this.#mirror.isModel3D,
      anchor: hit,
      view,
      next: hit,
      sent: null,
    };
    // DOM deltas describe scroll position. The finger moves the content in the opposite direction.
    wheel.view = {
      x: Math.min(screen.x + screen.width, Math.max(screen.x, wheel.view.x - dx)),
      y: Math.min(screen.y + screen.height, Math.max(screen.y, wheel.view.y - dy)),
    };
    const point = this.#normalised(wheel.view, true);
    if (!point) {
      this.#finishWheel('cancelled');
      return;
    }
    event.preventDefault();
    wheel.next = point;
    this.#wheelFrame ??= requestAnimationFrame(() => {
      this.#wheelFrame = undefined;
      this.#flushWheel(wheel);
    });
    clearTimeout(this.#wheelTimer);
    this.#wheelTimer = setTimeout(() => this.#finishWheel('ended'), WHEEL_IDLE_MS);
  }

  #flushWheel(wheel: WheelDrag): void {
    const from = wheel.sent ?? wheel.anchor;
    if (from.x === wheel.next.x && from.y === wheel.next.y) return;
    if (!wheel.sent) this.#sendWheel(wheel, wheel.anchor, 'began');
    this.#sendWheel(wheel, wheel.next, 'moved');
    wheel.sent = wheel.next;
  }

  #finishWheel(phase: 'ended' | 'cancelled'): void {
    const wheel = this.#wheel;
    if (!wheel) return;
    this.#wheel = null;
    clearTimeout(this.#wheelTimer);
    if (this.#wheelFrame !== undefined) cancelAnimationFrame(this.#wheelFrame);
    this.#wheelFrame = undefined;
    if (phase === 'ended') this.#flushWheel(wheel);
    if (wheel.sent) this.#sendWheel(wheel, wheel.sent, phase);
  }

  #sendWheel(wheel: WheelDrag, point: Point, phase: TouchPhase): void {
    this.#connection.send({ ...wheel.target, touches: [{ finger: 0, phase, ...point }] });
  }

  // MARK: Keyboard

  #key(event: KeyboardEvent, captured: boolean): void {
    const deviceId = this.#mirror.deviceId;
    if (!deviceId || !this.#mirror.capabilities?.keyboard) return;
    if (event.isComposing || event.key === 'Process') return;
    if (!captured && event.code === 'Tab') return;
    const usage = usageForCode(event.code);
    if (usage === undefined || isModifierUsage(usage)) return;
    if (event.metaKey && !captured && !DEVICE_COMMAND_KEYS.has(event.code)) return;
    event.preventDefault();
    this.#connection.send({ type: 'key', deviceId, usage, modifiers: modifierBits(event) });
  }

  #paste(event: ClipboardEvent): void {
    const deviceId = this.#mirror.deviceId;
    if (!deviceId || !this.#mirror.capabilities?.keyboard) return;
    if (document.activeElement !== this.#stage && (!this.#capturesKeyboard || isEditableTarget(event.target))) {
      return;
    }
    const text = event.clipboardData?.getData('text/plain');
    if (!text) return;
    event.preventDefault();
    this.#connection.send({ type: 'text', deviceId, text });
  }
}

function sameTarget(a: TouchTarget, b: TouchTarget | null): boolean {
  if (!b || a.type !== b.type) return false;
  if (a.type === 'touches') return b.type === 'touches' && a.deviceId === b.deviceId;
  return b.type === 'foldableTouches' && a.streamId === b.streamId && a.displayRevision === b.displayRevision;
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.closest('dialog[open]')) return true;
  const tag = target.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || target.isContentEditable;
}
