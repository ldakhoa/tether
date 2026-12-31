// Pointer and keyboard on the mirrored screen, sent to the device.

import { isModifierUsage, modifierBits, usageForCode } from './hid.ts';
import {
  PINCH_SLOP, optionFingers, pinchFingers, pinchStartSpan, pinchWheelFactor, type OptionFingers,
} from './pinch.ts';
import { crownTurnForKey, crownTurnForWheel, type CrownTurn } from './crown.ts';
import { clipboardChord, hasCommandKey, type PendingCopy } from './clipboard.ts';
import { elementRect } from './tools.ts';
import { isEditableTarget } from './shortcuts.ts';
export { isEditableTarget } from './shortcuts.ts';
import type { Connection } from './connection.ts';
import type { Mirror, TouchTarget } from './mirror.ts';
import type { Orientation, Point, Protocol, Rect, Size, TouchIndicator } from '../types.ts';

/** Command shortcuts sent to the device rather than left to the browser. */
const DEVICE_COMMAND_KEYS = new Set([
  'KeyA', 'KeyB', 'KeyC', 'KeyI', 'KeyU', 'KeyX', 'KeyZ',
  'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Backspace', 'Delete', 'Enter',
]);

export type TouchPhase = 'began' | 'moved' | 'ended' | 'cancelled';

const WHEEL_IDLE_MS = 120;
/** How long a tap the page makes stays down. */
const TAP_MS = 60;
const WHEEL_LINE_PX = 16;
const HOME_WHEEL_THRESHOLD = 28;
const HOME_WHEEL_COOLDOWN_MS = 180;
/** A pinch reported as wheel events has no end: the fingers lift after this pause. */
const PINCH_IDLE_MS = 160;

interface HomeWheel {
  accumulated: number;
  triggered: boolean;
  timer: ReturnType<typeof setTimeout> | undefined;
}

interface GestureDisplay {
  target: TouchTarget;
  streamId: number | null;
  orientation: Orientation;
  model3D: boolean;
}

interface WheelDrag extends GestureDisplay {
  anchor: Point;
  view: Point;
  next: Point;
  sent: Point | null;
}

/** A trackpad pinch under way, as two fingers about where the pointer was when it began. */
interface Pinch extends GestureDisplay {
  /** Reported as wheel events with Control (Chrome, Edge, Firefox) or gesture events (Safari). */
  source: 'wheel' | 'gesture';
  /** The screen on the page and in upright display points; `anchor` is in the points. */
  screen: Rect;
  area: Size;
  anchor: Point;
  startSpan: number;
  span: number;
  /** The last `scale` of a gesture event, which counts from the start of the gesture. */
  scale: number;
  /** Where the fingers are while they are down. */
  fingers: PinchFinger[] | null;
  timer: ReturnType<typeof setTimeout> | undefined;
}

interface PinchFinger {
  view: Point;
  native: Point;
}

/** Safari's `GestureEvent`, which TypeScript does not declare. */
interface GestureLikeEvent extends MouseEvent {
  scale: number;
}

/** An Option pinch's fingers on the page and in the device's own coordinates, from 0 to 1. */
interface OptionPair {
  /** The screen they were placed on; on another one they start about its middle again. */
  place: string;
  view: OptionFingers;
  native: OptionFingers;
}

const WHOLE_SCREEN: Rect = { x: 0, y: 0, width: 1, height: 1 };

interface TrackedPointer extends GestureDisplay {
  /** Both fingers, when this pointer is an Option pinch. */
  pair?: OptionPair | null;
  fingers: number[];
  x: number;
  y: number;
  viewX: number;
  viewY: number;
  firstMotion?: 'waiting' | Point;
}

export interface InputControllerOptions {
  protocol: Protocol;
  connection: Connection;
  mirror: Mirror;
  stage: HTMLElement;
  /** Told where the fingers are, only while `enabled`, for Show Touches. */
  touchVisuals?: { readonly enabled: boolean; set(touches: TouchIndicator[]): void };
  /** A view-only screen can offer setup without sending an input event. */
  onViewOnlyTap?: (deviceId: string) => void;
  /** Pasted text as it is to be typed, or null when the device cannot type it. */
  prepareText?: (text: string) => string | null;
  /**
   * Takes ⌘C or ⌘X to bring what the device copies to this computer; `press` sends the key after
   * all. False leaves the key to go to the device as any other (see `DeviceCopier`).
   */
  copy?: (deviceId: string, cut: boolean, press: () => void) => boolean;
  /**
   * What a copy from a device that is still on its way will put on this computer's clipboard
   * (`DeviceCopier.pending`). A paste waits for it and types that text instead of what the
   * browser's clipboard held when the paste began.
   */
  pendingCopy?: () => PendingCopy | null;
  /** Whether this computer's keyboard has a ⌘ key; without one Control copies and pastes. */
  commandKey?: boolean;
  /**
   * How to turn the device's Digital Crown, or null when it has none (only an Apple Watch does).
   * Scrolling over its screen, and ⌘↑ or ⌘↓, then turn the crown; ⌥-scroll still drags.
   */
  crownFor?: (deviceId: string) => ((turn: CrownTurn) => void) | null;
}

export class InputController {
  recordingTouches: { set(touches: TouchIndicator[]): void } | null = null;
  #protocol: Protocol;
  #connection: Connection;
  #mirror: Mirror;
  #stage: HTMLElement;
  #onViewOnlyTap: InputControllerOptions['onViewOnlyTap'];
  #touchVisuals: InputControllerOptions['touchVisuals'];
  #prepareText?: (text: string) => string | null;
  #copy: InputControllerOptions['copy'];
  #pendingCopy: InputControllerOptions['pendingCopy'];
  #commandKey: boolean;
  #crownFor?: (deviceId: string) => ((turn: CrownTurn) => void) | null;
  #capturesKeyboard = false;
  #keyboardSession = 0;
  #keyboardActive = true;
  #held = false;
  #pointers = new Map<number, TrackedPointer>();
  #tap: (GestureDisplay & { point: Point; timer: ReturnType<typeof setTimeout> }) | null = null;
  #wheel: WheelDrag | null = null;
  #wheelFrame: number | undefined;
  #wheelTimer: ReturnType<typeof setTimeout> | undefined;
  #homeWheel: HomeWheel | null = null;
  #pinch: Pinch | null = null;
  /** Where the mouse is over the stage, and whether Option (Alt) is held. */
  #over: Pick<MouseEvent, 'clientX' | 'clientY'> | null = null;
  #option = false;
  /** Whether Shift was held when the mouse last moved: an Option pinch's fingers then move together. */
  #shift = false;
  /** Where Option's fingers are or would go down; null again once Option is let go. */
  #optionPair: OptionPair | null = null;
  /** Whether the marks shown last include an Option pinch's fingers. */
  #optionMarked = false;
  #cleanups: Array<() => void> = [];

  constructor({
    protocol, connection, mirror, stage, touchVisuals, prepareText, copy, pendingCopy, commandKey = hasCommandKey(),
    crownFor, onViewOnlyTap,
  }: InputControllerOptions) {
    this.#onViewOnlyTap = onViewOnlyTap;
    this.#prepareText = prepareText;
    this.#copy = copy;
    this.#pendingCopy = pendingCopy;
    this.#commandKey = commandKey;
    this.#crownFor = crownFor;
    this.#protocol = protocol;
    this.#connection = connection;
    this.#mirror = mirror;
    this.#stage = stage;
    this.#touchVisuals = touchVisuals;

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

    // A touch or a click also focuses the stage, so that the keys go to the device. The focus ring
    // is for someone who came here with the keyboard, not for someone playing with a pointer.
    // A button on the stage takes the focus itself, so the stage would never lose the mark.
    listen<PointerEvent>(stage, 'pointerdown', (event) => {
      if (!onStageControl(event.target)) stage.dataset.pointerFocus = 'true';
    }, { capture: true });
    listen(stage, 'blur', () => {
      // The stage keeps the focus while another window is in front.
      if (document.activeElement !== stage) delete stage.dataset.pointerFocus;
    });
    listen<PointerEvent>(stage, 'pointerdown', (event) => this.#down(event));
    listen<PointerEvent>(stage, 'pointermove', (event) => this.#move(event));
    listen<PointerEvent>(stage, 'pointerleave', () => {
      this.#over = null;
      if (this.#optionMarked) this.#emitTouchVisuals();
      this.#stage.dataset.overButton = 'false';
      this.#finishWheel('cancelled');
      this.#resetHomeWheel();
      this.#finishPinch('cancelled');
    });
    listen<WheelEvent>(stage, 'wheel', (event) => this.#scroll(event), { passive: false });
    listen<GestureLikeEvent>(stage, 'gesturestart', (event) => this.#gestureStart(event), { passive: false });
    listen<GestureLikeEvent>(stage, 'gesturechange', (event) => this.#gestureChange(event), { passive: false });
    listen<GestureLikeEvent>(stage, 'gestureend', (event) => this.#gestureEnd(event), { passive: false });
    listen(window, 'blur', () => {
      this.#keyboardSession++;
      // The key's release would go to another window.
      this.#releaseOption();
      this.#finishWheel('cancelled');
      this.#resetHomeWheel();
      this.#finishPinch('cancelled');
    });
    listen<PointerEvent>(stage, 'pointerup', (event) => this.#up(event, 'ended'));
    listen<PointerEvent>(stage, 'pointercancel', (event) => this.#up(event, 'cancelled'));
    listen<PointerEvent>(stage, 'lostpointercapture', (event) => this.#up(event, 'cancelled'));
    listen<MouseEvent>(stage, 'contextmenu', (event) => {
      if (this.#mirror.capabilities?.touch) event.preventDefault();
    });
    listen<KeyboardEvent>(stage, 'keydown', (event) => {
      // A control drawn on the stage has its own keyboard handling.
      if (event.target !== stage && onStageControl(event.target)) return;
      this.#key(event, false);
    });
    listen<KeyboardEvent>(window, 'keydown', (event) => {
      if (!this.#capturesKeyboard) return;
      if (event.target === this.#stage) return;
      if (event.defaultPrevented || isEditableTarget(event.target)) return;
      // Keep toolbar buttons operable by keyboard, including Release Keyboard itself.
      if (onStageControl(event.target) && ['Enter', ' ', 'Tab'].includes(event.key)) return;
      this.#key(event, true);
    });
    listen<ClipboardEvent>(document, 'paste', (event) => this.#paste(event));
    // Option marks where a pinch's two fingers would go down, and letting go of it ends the pinch.
    listen<KeyboardEvent>(window, 'keydown', (event) => {
      if (event.key !== 'Alt' || this.#option) return;
      this.#option = true;
      if (this.#over) this.#emitTouchVisuals();
    });
    listen<KeyboardEvent>(window, 'keyup', (event) => {
      if (event.key === 'Alt') this.#releaseOption();
    });
  }

  /** An unselected Canvas stage can still have DOM focus after a sidebar selection. */
  setCapturesKeyboard(enabled: boolean, active = true): void {
    if ((this.#capturesKeyboard && !enabled) || (this.#keyboardActive && !active)) this.#keyboardSession++;
    this.#capturesKeyboard = Boolean(enabled);
    this.#keyboardActive = active;
  }

  /**
   * Holds the screen for a tool of the page's own, such as the element picker: while held, nothing
   * done on the stage reaches the device. Everything this class sends goes through `#send`, so a
   * gesture added later is held back too.
   */
  setHeld(held: boolean): void {
    if (held === this.#held) return;
    // Fingers already down lift first, while the device can still be told.
    if (held) this.cancelAll();
    this.#held = held;
    if (this.#optionMarked || this.#option) this.#emitTouchVisuals();
  }

  destroy(): void {
    this.cancelAll();
    for (const cleanup of this.#cleanups) cleanup();
    this.#cleanups = [];
  }

  /** Lets go of every finger, e.g. when the stream stops. */
  cancelAll(): void {
    this.#keyboardSession++;
    this.#finishTap('cancelled');
    this.#finishWheel('cancelled');
    this.#resetHomeWheel();
    this.#finishPinch('cancelled');
    for (const [pointerId, pointer] of this.#pointers) {
      this.#pointers.delete(pointerId);
      this.#stopFirstMotion(pointer);
      this.#sendLast(pointer, 'cancelled');
    }
    this.#emitTouchVisuals();
  }

  /** Whether a gesture is under way, which a change of the stream or of the screen cancels. */
  get isTouching(): boolean {
    return this.#pointers.size > 0 || Boolean(this.#tap ?? this.#wheel ?? this.#pinch);
  }

  /** Releases old pointers when the stream or the displayed screen changes. */
  syncDisplay(): void {
    const target = this.#mirror.touchTarget;
    if (this.#tap && this.#isStale(this.#tap)) this.#finishTap('cancelled');
    if (this.#wheel && this.#isStale(this.#wheel)) this.#finishWheel('cancelled');
    if (this.#pinch && this.#isStale(this.#pinch)) this.#finishPinch('cancelled');
    if (this.#homeWheel && !target) this.#resetHomeWheel();
    let changed = false;
    for (const [pointerId, pointer] of this.#pointers) {
      if (!this.#isStale(pointer)) continue;
      this.#pointers.delete(pointerId);
      this.#stopFirstMotion(pointer);
      this.#sendLast(pointer, 'cancelled');
      changed = true;
    }
    if (changed) this.#emitTouchVisuals();
  }

  /** The only way to the device. */
  #send(message: Parameters<Connection['send']>[0]): void {
    if (this.#held) return;
    this.#connection.send(message);
    this.#mirror.inputSent();
  }

  /** Whether a gesture's screen has gone since it began: another stream, turn or display. */
  #isStale(gesture: GestureDisplay): boolean {
    return !sameTarget(gesture.target, this.#mirror.touchTarget) || gesture.streamId !== this.#mirror.streamId
      || gesture.orientation !== this.#mirror.orientation || gesture.model3D !== this.#mirror.isModel3D;
  }

  /**
   * Taps a point of the screen as the element tree gives it (upright points of a `treeScreen`
   * sized screen), the way a finger on the mirrored screen would. False when no touch can be
   * sent now.
   */
  tapAt(point: Point, treeScreen: Size): boolean {
    const target = this.#mirror.touchTarget;
    const info = this.#mirror.info;
    if (this.#held || this.#pointers.size || !target || !info || !this.#mirror.capabilities?.touch) return false;
    const turns = this.#protocol.quarterTurns(this.#mirror.orientation);
    const picture = {
      x: 0, y: 0,
      width: turns % 2 ? info.pointHeight : info.pointWidth,
      height: turns % 2 ? info.pointWidth : info.pointHeight,
    };
    const at = elementRect({ ...point, width: 0, height: 0 }, treeScreen, picture, turns);
    const native = this.#protocol.viewToNative(at.x, at.y, picture.width, picture.height, info.pointWidth,
      info.pointHeight, this.#mirror.orientation, true);
    if (!native) return false;
    // A tap from the inspector shares finger zero with drags. Release it before
    // another gesture takes over so its timer cannot lift the new finger.
    this.#finishWheel('cancelled');
    this.#finishPinch('ended');
    this.#finishTap('ended');
    this.#tap = {
      target, point: native, streamId: this.#mirror.streamId, orientation: this.#mirror.orientation,
      model3D: this.#mirror.isModel3D, timer: setTimeout(() => this.#finishTap('ended'), TAP_MS),
    };
    this.#send({ ...target, touches: [{ finger: 0, phase: 'began', x: native.x, y: native.y }] });
    return true;
  }

  #finishTap(phase: 'ended' | 'cancelled'): void {
    const tap = this.#tap;
    if (!tap) return;
    this.#tap = null;
    clearTimeout(tap.timer);
    this.#send({ ...tap.target, touches: [{ finger: 0, phase, x: tap.point.x, y: tap.point.y }] });
  }

  // MARK: Pointer

  #viewPoint(event: MouseEvent): Point {
    return stagePoint(this.#stage, event);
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
    if (this.#held) return;
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    if (onStageControl(event.target)) return;
    if (this.#mirror.isModel3D && capabilities?.buttons && this.#mirror.deviceId) {
      const view = this.#viewPoint(event);
      const hitButton = this.#mirror.model3DHitButton(view.x, view.y);
      if (hitButton) {
        this.#finishWheel('cancelled');
        this.#finishPinch('ended');
        event.preventDefault();
        this.#stage.focus({ preventScroll: true });
        this.#send({ type: 'button', deviceId: this.#mirror.deviceId, button: hitButton });
        return;
      }
    }
    const target = this.#mirror.touchTarget;
    if (!target) return;
    if (!capabilities?.touch) {
      if (this.#onViewOnlyTap && this.#mirror.deviceId && this.#normalised(this.#viewPoint(event), false)) {
        this.#onViewOnlyTap(this.#mirror.deviceId);
      }
      return;
    }
    this.#stage.focus({ preventScroll: true });
    const view = this.#viewPoint(event);
    const onScreen = this.#normalised(view, false);
    const homeEdge = onScreen ? undefined : this.#homeEdgePoint(view);
    if (!onScreen && !homeEdge?.onChin) return;
    const point = onScreen ?? this.#normalised(view, true);
    if (!point) return;
    this.#finishTap('ended');
    this.#finishWheel('cancelled');
    this.#resetHomeWheel();
    this.#finishPinch('ended');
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
      streamId: this.#mirror.streamId,
      orientation: this.#mirror.orientation,
      model3D: this.#mirror.isModel3D,
      fingers,
      x: point.x,
      y: point.y,
      viewX: view.x,
      viewY: view.y,
    };
    if (fingers.length === 2) {
      this.#shift = Boolean(event.shiftKey);
      this.#placePair(pointer, view, point);
    }
    this.#pointers.set(event.pointerId, pointer);
    this.#sendLast(pointer, 'began');
    // A browser can hold pointermove until the next animation frame. Listen
    // for just the first raw mouse sample so the device starts dragging now,
    // then rely on coalesced moves even with a high polling rate mouse.
    if (event.pointerType === 'mouse' && 'onpointerrawupdate' in window) {
      pointer.firstMotion = 'waiting';
      this.#stage.addEventListener('pointerrawupdate', this.#firstMotion, { passive: true });
    }
    this.#emitTouchVisuals();
  }

  #firstMotion = (event: Event): void => {
    const raw = event as PointerEvent;
    const pointer = this.#pointers.get(raw.pointerId);
    if (pointer?.firstMotion !== 'waiting' || !(raw.buttons & 1)) return;
    this.#stopFirstMotion(pointer);
    pointer.firstMotion = { x: raw.clientX, y: raw.clientY };
    this.#sendPointer(raw, pointer, 'moved');
    this.#emitTouchVisuals();
  };

  #stopFirstMotion(pointer: TrackedPointer): void {
    if (pointer.firstMotion === 'waiting') this.#stage.removeEventListener('pointerrawupdate', this.#firstMotion);
    pointer.firstMotion = undefined;
  }

  #move(event: PointerEvent): void {
    if (this.#held) {
      this.#stage.dataset.overButton = 'false';
      return;
    }
    if (event.pointerType !== 'touch') {
      this.#over = { clientX: event.clientX, clientY: event.clientY };
      this.#option = Boolean(event.altKey);
      this.#shift = Boolean(event.shiftKey);
      if (!this.#option) this.#optionPair = null;
    }
    const pointer = this.#pointers.get(event.pointerId);
    // Option was let go of where the page did not hear of it, as over another window.
    if (pointer?.fingers.length === 2 && !event.altKey) {
      this.#releaseOption();
      return;
    }
    if (!pointer) {
      if (this.#option || this.#optionMarked) this.#emitTouchVisuals();
      const view = this.#viewPoint(event);
      if (this.#wheel && !this.#normalised(view, false)) {
        this.#finishWheel('cancelled');
      }
      if (this.#pinch && !this.#normalised(view, false)) this.#finishPinch('ended');
      if (this.#homeWheel && !this.#homeWheel.triggered && !this.#homeEdgePoint(view)) {
        this.#resetHomeWheel();
      }
      if (this.#mirror.isModel3D && this.#mirror.capabilities?.buttons) {
        const hit = this.#mirror.model3DHitButton(view.x, view.y);
        this.#stage.dataset.overButton = hit ? 'true' : 'false';
      } else if (this.#stage.dataset.overButton === 'true') {
        this.#stage.dataset.overButton = 'false';
      }
      return;
    }
    event.preventDefault();
    const first = pointer.firstMotion;
    if (first) {
      this.#stopFirstMotion(pointer);
      if (first !== 'waiting' && first.x === event.clientX && first.y === event.clientY) return;
    }
    this.#sendPointer(event, pointer, 'moved');
    this.#emitTouchVisuals();
  }

  #up(event: PointerEvent, phase: TouchPhase): void {
    const pointer = this.#pointers.get(event.pointerId);
    if (!pointer) return;
    this.#pointers.delete(event.pointerId);
    this.#stopFirstMotion(pointer);
    if (event.type !== 'lostpointercapture') {
      this.#sendPointer(event, pointer, phase);
    } else {
      this.#sendLast(pointer, phase);
    }
    this.#emitTouchVisuals();
  }

  /** Ends an Option pinch where its fingers are, and takes its marks away. */
  #releaseOption(): void {
    this.#option = false;
    for (const [pointerId, pointer] of this.#pointers) {
      if (pointer.fingers.length !== 2) continue;
      this.#pointers.delete(pointerId);
      this.#sendLast(pointer, 'ended');
    }
    this.#optionPair = null;
    this.#emitTouchVisuals();
  }

  /** Places Option's two fingers for the pointer at `view`, which is `native` on the device. */
  #placeOption(view: Point, native: Point): OptionPair | null {
    const { frame, deviceId, orientation } = this.#mirror;
    if (!frame) return null;
    const place = [deviceId, orientation, frame.x, frame.y, frame.width, frame.height].join(' ');
    const last = this.#optionPair?.place === place ? this.#optionPair : null;
    this.#optionPair = {
      place,
      view: optionFingers(frame, view, last?.view ?? null, this.#shift),
      native: optionFingers(WHOLE_SCREEN, native, last?.native ?? null, this.#shift),
    };
    return this.#optionPair;
  }

  #placePair(pointer: TrackedPointer, view: Point, native: Point): void {
    pointer.pair = this.#placeOption(view, native);
    if (!pointer.pair) return;
    // Moving together, the first finger stops short of the pointer when the second is at an edge.
    ({ x: pointer.viewX, y: pointer.viewY } = pointer.pair.view.fingers[0]);
    ({ x: pointer.x, y: pointer.y } = pointer.pair.native.fingers[0]);
  }

  /** Where Option's two fingers would go down on the page, while nothing is pressed yet. */
  #optionHint(): [Point, Point] | null {
    if (!this.#option || !this.#over || this.#held || this.#pointers.size || this.#pinch) return null;
    const capabilities = this.#mirror.capabilities;
    if (!capabilities?.touch || !capabilities.multiTouch || !this.#mirror.touchTarget) return null;
    const view = this.#viewPoint(this.#over as MouseEvent);
    const native = this.#normalised(view, false);
    return native ? this.#placeOption(view, native)?.view.fingers ?? null : null;
  }

  #sendPointer(event: PointerEvent, pointer: TrackedPointer, phase: TouchPhase): void {
    const view = this.#viewPoint(event);
    pointer.viewX = view.x;
    pointer.viewY = view.y;
    const point = this.#normalised(view, true);
    if (!point) return;
    pointer.x = point.x;
    pointer.y = point.y;
    if (pointer.fingers.length === 2) {
      this.#shift = Boolean(event.shiftKey);
      this.#placePair(pointer, view, point);
    }
    this.#sendLast(pointer, phase);
  }

  #emitTouchVisuals(): void {
    const visuals = this.#touchVisuals;
    if (!visuals && !this.recordingTouches) return;
    const hint = this.#optionHint();
    const option = hint !== null
      || [...this.#pointers.values()].some((pointer) => pointer.fingers.length === 2);
    // With Show Touches off, only an Option pinch's fingers are marked, and then taken away.
    const show = visuals?.enabled || option || this.#optionMarked;
    if (!show && !this.recordingTouches) return;
    this.#optionMarked = option;
    const active: TouchIndicator[] = [];
    for (const [id, pointer] of this.#pointers) {
      const paired = pointer.fingers.length === 2;
      const at = { x: pointer.viewX, y: pointer.viewY };
      active.push({ id: id * 2, ...at, ...(paired && { option: true }) });
      const other = pointer.pair?.view.fingers[1];
      if (other) active.push({ id: id * 2 + 1, ...other, option: true });
    }
    // Negative, so these rings are never taken for a pointer's.
    this.#pinch?.fingers?.forEach((finger, index) => active.push({ id: -1 - index, ...finger.view }));
    hint?.forEach((finger, index) => active.push({ id: -10 - index, ...finger, option: true, hover: true }));
    if (show) visuals?.set(active);
    this.recordingTouches?.set(active);
  }

  #sendLast(pointer: TrackedPointer, phase: TouchPhase): void {
    const touches = [{ finger: pointer.fingers[0], phase, x: pointer.x, y: pointer.y }];
    if (pointer.fingers.length === 2) {
      const other = pointer.pair?.native.fingers[1] ?? { x: 1 - pointer.x, y: 1 - pointer.y };
      touches.push({ finger: pointer.fingers[1], phase, ...other });
    }
    this.#send({ ...pointer.target, touches });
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
      this.#send({ type: 'button', deviceId: this.#mirror.deviceId, button: 'home' });
      return;
    }
    const screen = this.#mirror.screenBounds;
    const midView = screen
      ? { x: edgeView.x, y: screen.y + screen.height * 0.45 }
      : edgeView;
    const midNative = this.#normalised(midView, true) ?? edgeNative;
    this.#send({ ...target, touches: [{ finger: 0, phase: 'began', ...edgeNative }] });
    this.#send({ ...target, touches: [{ finger: 0, phase: 'moved', ...midNative }] });
    this.#send({ ...target, touches: [{ finger: 0, phase: 'ended', ...midNative }] });
  }

  #scroll(event: WheelEvent): void {
    if (onStageControl(event.target)) return;
    if (this.#held) {
      // A held pinch does not zoom the page instead.
      if (event.ctrlKey && this.#takesPinch(event)) event.preventDefault();
      return;
    }
    // A trackpad pinch, in the browsers that report it as a wheel with Control.
    if (event.ctrlKey) {
      this.#wheelPinch(event);
      return;
    }
    this.#finishPinch('ended');
    if (!event.altKey && this.#turnCrown(event)) return;
    const target = this.#mirror.touchTarget;
    const screen = this.#mirror.screenBounds;
    if (!target || !screen || !this.#mirror.capabilities?.touch || this.#pointers.size) {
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
    // Pixel deltas are the page's; the stage may be drawn larger or smaller than its layout.
    const zoom = mode === 0 ? stageScale(this.#stage) : 1;
    const dx = event.deltaX * (mode === 1 ? WHEEL_LINE_PX : mode === 2 ? this.#stage.clientWidth : 1) / zoom;
    const dy = event.deltaY * (mode === 1 ? WHEEL_LINE_PX : mode === 2 ? this.#stage.clientHeight : 1) / zoom;
    if (!Number.isFinite(dx) || !Number.isFinite(dy) || (dx === 0 && dy === 0)) return;
    this.syncDisplay();
    this.#finishTap('ended');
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
    if (this.#wheelFrame === undefined) {
      // Send the first motion as soon as the event finishes. Coalesce the
      // rest of a trackpad burst to one update per display refresh.
      if (!wheel.sent) queueMicrotask(() => {
        if (this.#wheel === wheel && !wheel.sent) this.#flushWheel(wheel);
      });
      this.#wheelFrame = requestAnimationFrame(() => {
        this.#wheelFrame = undefined;
        this.#flushWheel(wheel);
      });
    }
    clearTimeout(this.#wheelTimer);
    this.#wheelTimer = setTimeout(() => this.#finishWheel('ended'), WHEEL_IDLE_MS);
  }

  /** Scrolling over a watch's screen turns its crown. Returns whether the event was taken. */
  #turnCrown(event: WheelEvent): boolean {
    const deviceId = this.#mirror.deviceId;
    const turn = deviceId ? this.#crownFor?.(deviceId) : null;
    const screen = this.#mirror.screenBounds;
    const points = this.#mirror.info?.pointHeight;
    if (!turn || !screen || !points || this.#pointers.size) return false;
    if (!this.#normalised(this.#viewPoint(event), false)) return false;
    event.preventDefault();
    this.#finishWheel('cancelled');
    this.#resetHomeWheel();
    // Only the vertical part turns the crown, as on the Mac.
    const scale = (this.#mirror.orientation === 'landscapeLeft' || this.#mirror.orientation === 'landscapeRight'
      ? screen.width / points
      : screen.height / points) * stageScale(this.#stage);
    const crown = crownTurnForWheel(event.deltaY, event.deltaMode, scale, this.#stage.clientHeight);
    if (crown) turn(crown);
    return true;
  }

  #flushWheel(wheel: WheelDrag): void {
    if (this.#isStale(wheel)) {
      this.#finishWheel('cancelled');
      return;
    }
    const from = wheel.sent ?? wheel.anchor;
    if (from.x === wheel.next.x && from.y === wheel.next.y) return;
    if (!wheel.sent) this.#sendWheel(wheel, wheel.anchor, 'began');
    this.#sendWheel(wheel, wheel.next, 'moved');
    wheel.sent = wheel.next;
  }

  #finishWheel(phase: 'ended' | 'cancelled'): void {
    const wheel = this.#wheel;
    if (!wheel) return;
    if (phase === 'ended' && this.#isStale(wheel)) phase = 'cancelled';
    this.#wheel = null;
    clearTimeout(this.#wheelTimer);
    if (this.#wheelFrame !== undefined) cancelAnimationFrame(this.#wheelFrame);
    this.#wheelFrame = undefined;
    if (phase === 'ended') this.#flushWheel(wheel);
    if (wheel.sent) this.#sendWheel(wheel, wheel.sent, phase);
  }

  #sendWheel(wheel: WheelDrag, point: Point, phase: TouchPhase): void {
    this.#send({ ...wheel.target, touches: [{ finger: 0, phase, ...point }] });
  }

  // MARK: Pinch

  /** Whether a pinch here is the device's to take, rather than the browser's page zoom. */
  #takesPinch(event: MouseEvent): boolean {
    if (onStageControl(event.target)) return false;
    const capabilities = this.#mirror.capabilities;
    return Boolean(this.#mirror.touchTarget && capabilities?.touch && capabilities.multiTouch
      && this.#normalised(this.#viewPoint(event), false));
  }

  #startPinch(event: MouseEvent, source: Pinch['source']): void {
    const target = this.#mirror.touchTarget;
    const screen = this.#mirror.screenBounds;
    const info = this.#mirror.info;
    // Fingers already down (a drag, or two on a touch screen) keep the screen to themselves.
    if (!target || !screen || !info || this.#pointers.size || screen.width <= 0 || screen.height <= 0) return;
    this.#finishTap('ended');
    const orientation = this.#mirror.orientation;
    const turned = orientation === 'landscapeLeft' || orientation === 'landscapeRight';
    const area = {
      width: turned ? info.pointHeight : info.pointWidth,
      height: turned ? info.pointWidth : info.pointHeight,
    };
    const view = this.#viewPoint(event);
    const flat = this.#mirror.isModel3D ? view : this.#mirror.flatPoint(view.x, view.y);
    const span = pinchStartSpan(area);
    this.#pinch = {
      target,
      streamId: this.#mirror.streamId,
      orientation,
      model3D: this.#mirror.isModel3D,
      source,
      screen: { ...screen },
      area,
      anchor: {
        x: (flat.x - screen.x) / screen.width * area.width,
        y: (flat.y - screen.y) / screen.height * area.height,
      },
      startSpan: span,
      span,
      scale: 1,
      fingers: null,
      timer: undefined,
    };
  }

  #wheelPinch(event: WheelEvent): void {
    this.#finishWheel('cancelled');
    this.#resetHomeWheel();
    this.syncDisplay();
    if (this.#pinch?.source !== 'wheel') {
      if (!this.#takesPinch(event)) return;
      event.preventDefault();
      // Safari's own gesture events are already pinching.
      if (this.#pinch) return;
      this.#startPinch(event, 'wheel');
    }
    const pinch = this.#pinch;
    if (!pinch) return;
    event.preventDefault();
    const mode = event.deltaMode;
    const dy = event.deltaY * (mode === 1 ? WHEEL_LINE_PX : mode === 2 ? this.#stage.clientHeight : 1);
    if (Number.isFinite(dy)) this.#pinchBy(pinch, pinchWheelFactor(dy));
    clearTimeout(pinch.timer);
    pinch.timer = setTimeout(() => this.#finishPinch('ended'), PINCH_IDLE_MS);
  }

  #gestureStart(event: GestureLikeEvent): void {
    this.#finishWheel('cancelled');
    this.#resetHomeWheel();
    this.#finishPinch('ended');
    if (!this.#takesPinch(event)) return;
    event.preventDefault();
    if (!this.#held) this.#startPinch(event, 'gesture');
  }

  #gestureChange(event: GestureLikeEvent): void {
    this.syncDisplay();
    const pinch = this.#pinch;
    if (pinch?.source !== 'gesture') {
      if (this.#takesPinch(event)) event.preventDefault();
      return;
    }
    event.preventDefault();
    if (!Number.isFinite(event.scale) || event.scale <= 0) return;
    const factor = event.scale / pinch.scale;
    pinch.scale = event.scale;
    this.#pinchBy(pinch, factor);
  }

  #gestureEnd(event: GestureLikeEvent): void {
    if (this.#pinch?.source !== 'gesture') return;
    event.preventDefault();
    this.#finishPinch('ended');
  }

  #pinchBy(pinch: Pinch, factor: number): void {
    const next = pinchFingers(pinch.area, pinch.anchor, pinch.span * factor);
    if (next.span === pinch.span) return;
    pinch.span = next.span;
    if (!pinch.fingers) {
      if (Math.abs(next.span - pinch.startSpan) < PINCH_SLOP) return;
      const start = pinchFingers(pinch.area, pinch.anchor, pinch.startSpan);
      if (!this.#movePinch(pinch, start.fingers, 'began')) return;
    }
    if (this.#movePinch(pinch, next.fingers, 'moved')) this.#emitTouchVisuals();
  }

  #movePinch(pinch: Pinch, points: Point[], phase: 'began' | 'moved'): boolean {
    const fingers: PinchFinger[] = [];
    for (const point of points) {
      const view = {
        x: pinch.screen.x + point.x / pinch.area.width * pinch.screen.width,
        y: pinch.screen.y + point.y / pinch.area.height * pinch.screen.height,
      };
      const info = this.#mirror.info;
      const native = pinch.model3D
        ? this.#mirror.viewToNative3D(view.x, view.y, true)
        : info && this.#protocol.viewToNative(point.x, point.y, pinch.area.width, pinch.area.height,
          info.pointWidth, info.pointHeight, pinch.orientation, true);
      if (!native) {
        this.#finishPinch('cancelled');
        return false;
      }
      fingers.push({ view, native: { x: native.x, y: native.y } });
    }
    pinch.fingers = fingers;
    this.#sendPinch(pinch, phase);
    return true;
  }

  #finishPinch(phase: 'ended' | 'cancelled'): void {
    const pinch = this.#pinch;
    if (!pinch) return;
    this.#pinch = null;
    clearTimeout(pinch.timer);
    if (!pinch.fingers) return;
    this.#sendPinch(pinch, phase);
    this.#emitTouchVisuals();
  }

  #sendPinch(pinch: Pinch, phase: TouchPhase): void {
    const touches = (pinch.fingers ?? []).map((finger, index) => ({ finger: index, phase, ...finger.native }));
    this.#send({ ...pinch.target, touches });
  }

  // MARK: Keyboard

  #keyboardTarget(deviceId: string) {
    const session = this.#keyboardSession;
    const focus = document.activeElement;
    // A new hold can keep the same mirror and keyboard focus.
    const control = this.#connection.sessionAccess?.controlKey(deviceId);
    return () => session === this.#keyboardSession && !this.#held && deviceId === this.#mirror.deviceId
      && control === this.#connection.sessionAccess?.controlKey(deviceId)
      && this.#mirror.capabilities?.keyboard && document.activeElement === focus;
  }

  #key(event: KeyboardEvent, captured: boolean): void {
    const deviceId = this.#mirror.deviceId;
    if (this.#held || !this.#keyboardActive || !deviceId) return;
    // ⌘↑ turns a watch's crown up (toward the end of a list), as a held key repeats.
    if (event.metaKey && !event.altKey && !event.ctrlKey && (event.code === 'ArrowUp' || event.code === 'ArrowDown')) {
      const turn = this.#crownFor?.(deviceId);
      if (turn) {
        event.preventDefault();
        turn(crownTurnForKey(event.code === 'ArrowUp'));
        return;
      }
    }
    const chord = clipboardChord(event, this.#commandKey);
    // ⌘C with text selected on the page copies that text, whatever has the keyboard.
    if ((chord === 'copy' || (event.metaKey && event.code === 'KeyC'))
      && globalThis.getSelection?.()?.toString()) return;
    if (!this.#mirror.capabilities?.keyboard) return;
    // Left to the browser, whose paste event brings this computer's text (see `#paste`).
    if (chord === 'paste') return;
    if (event.isComposing || event.key === 'Process') return;
    if (!captured && event.code === 'Tab') return;
    const usage = usageForCode(event.code);
    if (usage === undefined || isModifierUsage(usage)) return;
    if (event.metaKey && !captured && !DEVICE_COMMAND_KEYS.has(event.code)) return;
    event.preventDefault();
    const message = { type: 'key', deviceId, usage, modifiers: modifierBits(event) };
    if ((chord === 'copy' || chord === 'cut') && this.#copy) {
      // A held key copies once.
      if (event.repeat) return;
      const current = this.#keyboardTarget(deviceId);
      // Only the holder may start a clipboard tool. Otherwise leave the ordinary
      // key to Connection.send, which also handles booked screens separately.
      if (this.#connection.sessionAccess?.controlKey(deviceId) !== null
        && this.#copy(deviceId, chord === 'cut', () => { if (current()) this.#send(message); })) return;
    }
    this.#send(message);
  }

  #paste(event: ClipboardEvent): void {
    const deviceId = this.#mirror.deviceId;
    if (this.#held || !this.#keyboardActive || !deviceId || !this.#mirror.capabilities?.keyboard) return;
    if (document.activeElement !== this.#stage && (!this.#capturesKeyboard || isEditableTarget(event.target))) {
      return;
    }
    const text = event.clipboardData?.getData('text/plain');
    const pending = this.#pendingCopy?.();
    if (!text && !pending) return;
    event.preventDefault();
    const type = (value: string | null | undefined) => {
      if (!value || this.#held) return;
      const typed = this.#prepareText ? this.#prepareText(value) : value;
      if (typed !== null) this.#send({ type: 'text', deviceId, text: typed });
    };
    if (!pending) {
      type(text);
      return;
    }
    // A lost source cancels this paste, including the old clipboard fallback.
    const current = this.#keyboardTarget(deviceId);
    void pending.text.then((copied) => { if (pending.current() && current()) type(copied ?? text); });
  }
}

/**
 * How much larger than its layout the stage is drawn: 1 in the single view, the canvas's zoom
 * there, where the stage is inside a scaled surface.
 */
export function stageScale(stage: HTMLElement): number {
  const width = stage.offsetWidth;
  if (!width) return 1;
  const scale = stage.getBoundingClientRect().width / width;
  return scale > 0 && Number.isFinite(scale) ? scale : 1;
}

/** Where a pointer is on the stage, in the stage's own (layout) pixels, scrolled or scaled. */
export function stagePoint(stage: HTMLElement, event: Pick<MouseEvent, 'clientX' | 'clientY'>): Point {
  const bounds = stage.getBoundingClientRect();
  const scale = stage.offsetWidth ? bounds.width / stage.offsetWidth : 1;
  const factor = scale > 0 && Number.isFinite(scale) ? scale : 1;
  return {
    x: (event.clientX - bounds.left) / factor + stage.scrollLeft,
    y: (event.clientY - bounds.top) / factor + stage.scrollTop,
  };
}

function sameTarget(a: TouchTarget, b: TouchTarget | null): boolean {
  if (!b || a.type !== b.type) return false;
  if (a.type === 'touches') return b.type === 'touches' && a.deviceId === b.deviceId;
  return b.type === 'foldableTouches' && a.streamId === b.streamId && a.displayRevision === b.displayRevision;
}

/** A control or message over the picture owns gestures at that point. */
function onStageControl(target: EventTarget | null): boolean {
  return Boolean((target as Element | null)?.closest?.('button, a[href], .side-button, [data-unlock-screen], #stage-message'));
}
