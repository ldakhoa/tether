// The canvas: several devices side by side on one surface, each a live mirror controlled where it
// stands. This file holds what can be worked out without a page: where each device stands and how
// large it is drawn (canvas units, independent of the window), the viewport that zooms and pans
// the whole surface, which devices are on it and how that list is kept, and how the selection
// moves. `components/CanvasPanel.tsx` draws it.

import type { Device, Point, Rect, Size } from '../types.ts';
import { inDisplayOrder } from './devices.ts';
import { BARE_MARGIN, BARE_SHAPE, VIEW_MARGIN, placeholderScreenSize, shapeForDevice } from './frame.ts';
import { PREVIEW_VERSION, SESSIONS_PROTOCOL_VERSION, mayPreview } from './sessions.ts';
import type { SessionsSnapshot } from './sessions.ts';

/**
 * The most devices the canvas holds. Neither host limits the streams one connection may run (the
 * Mac app and `tether serve` both start one capture and encoder per stream asked for), so the
 * limit is the page's: each stream costs the host a capture and an encoder and the page a decoder.
 */
export const CANVAS_LIMIT = 9;

/** How many running devices the canvas takes by itself when it is first shown, as the Mac app does. */
export const CANVAS_SEED_LIMIT = 4;

/** The prefix of where the canvas's devices are kept in the browser's storage, followed by the host's identifier. */
export const CANVAS_STORAGE_KEY = 'tether.remote.canvas';
/** Whether the canvas was showing when the page was left. */
export const CANVAS_ACTIVE_KEY = 'tether.remote.canvasActive';

/**
 * Canvas units per screen point for a device placed by Arrange. Every device gets the same, so
 * they keep their physical proportions: a point is about the same length on a watch, a phone and a
 * tablet, so a watch stands small beside a tablet, as it does on a desk.
 */
export const ARRANGE_SCALE = 0.5;
/** Space between devices placed by Arrange, in canvas units. */
export const ARRANGE_GAP = 56;
/** The smallest and largest a device's longer side may be resized to, in canvas units. */
export const MIN_LONG_SIDE = 110;
export const MAX_LONG_SIDE = 2400;
/** How far the viewport zooms out and in. */
export const MIN_ZOOM = 0.1;
export const MAX_ZOOM = 4;
/** One step of Zoom In or Zoom Out. */
export const ZOOM_STEP = 1.25;
/** Space kept around the devices by Zoom to Fit, in CSS pixels. */
export const FIT_PADDING = 56;
/** Room above a device's body for its name label, in canvas units at zoom 1. */
export const LABEL_ROOM = 30;

/** A device on the canvas: where its body's centre stands, and how many canvas units a point takes. */
export interface CanvasMember {
  id: string;
  x: number;
  y: number;
  scale: number;
}

/** What the canvas keeps between visits. `seeded` is set once it has taken the running devices. */
export interface CanvasState {
  members: CanvasMember[];
  seeded: boolean;
}

/** The surface's zoom and pan: a canvas point `p` is drawn at `p × zoom + (x, y)` in the view. */
export interface Viewport {
  x: number;
  y: number;
  zoom: number;
}

/** The shape a device has now, as its mirror reports it: its screen in points and how it is turned. */
export interface DeviceShapeHint {
  pointWidth: number;
  pointHeight: number;
  /** Quarter turns clockwise from upright. */
  turns: number;
  foldable: boolean;
}

// MARK: Sizes

/**
 * The device's drawn body, upright, in points: its screen (the one it shows now, as it is turned
 * now) with the frame around it, or the screen alone without Show Device Frame. A device that is
 * not showing a picture is drawn with a typical screen for its kind, as its placeholder is.
 */
export function bodyPoints(device: Device, shape: DeviceShapeHint | null, showsFrame: boolean): Body {
  const live = shape && shape.pointWidth > 0 && shape.pointHeight > 0;
  const screen = live ? { width: shape.pointWidth, height: shape.pointHeight } : placeholderScreenSize(device);
  const frame = showsFrame
    ? shapeForDevice(device, screen.width, screen.height, Boolean(live && shape.foldable))
    : BARE_SHAPE;
  const width = frame.insets.left + screen.width + frame.insets.right;
  const height = frame.insets.top + screen.height + frame.insets.bottom;
  const radius = Math.max(frame.bodyRadius, ...(frame.bodyCorners ?? []));
  const native = frame.bodyCorners?.length === 4 ? frame.bodyCorners : [radius, radius, radius, radius];
  const turns = live ? ((shape.turns % 4) + 4) % 4 : 0;
  // Turned clockwise, the corner that was at the top left is at the top right.
  const corners = native.map((_, index) => native[(index - turns + 4) % 4]);
  return turns % 2 ? { width: height, height: width, radius, corners } : { width, height, radius, corners };
}

/**
 * A device's drawn body in points, with its largest corner radius and each corner's (top left,
 * top right, bottom right, bottom left, as it stands now) for the selection's outline: a closed
 * foldable is square at its hinge and round on the other side.
 */
export interface Body extends Size {
  radius: number;
  corners: number[];
}


/** Keeps a scale within the sizes a device may be resized to. */
export function clampScale(scale: number, body: Size): number {
  const long = Math.max(body.width, body.height);
  if (!(long > 0) || !Number.isFinite(scale)) return ARRANGE_SCALE;
  return Math.min(MAX_LONG_SIDE / long, Math.max(MIN_LONG_SIDE / long, scale));
}

/**
 * Where the member's body lands, in canvas units. It is worked out from the centre and the scale
 * each time, so a turn or a fold that changes the device's shape keeps it where it stands, at the
 * same size per point, and it does not jump.
 */
export function memberBox(member: CanvasMember, body: Size): Rect {
  const width = body.width * member.scale;
  const height = body.height * member.scale;
  return { x: member.x - width / 2, y: member.y - height / 2, width, height };
}

/**
 * The room a mirror's stage needs around a body of this size so that the mirror, which keeps a
 * margin inside its stage (`frameLayout`), draws the body exactly the box's size.
 */
export function stageMargin(body: Size, showsFrame: boolean): number {
  const margin = showsFrame ? VIEW_MARGIN : BARE_MARGIN;
  // frameLayout keeps min(margin, shorter side / 8): with the shorter side `s + 2m`, that is m
  // while s + 2m ≥ 8 × margin, and s / 6 below it.
  const shorter = Math.min(body.width, body.height);
  return shorter + 2 * margin >= 8 * margin ? margin : shorter / 6;
}

// MARK: Placement

/**
 * The devices the canvas laid out by itself before their mirrors said what shape they are: until
 * then a device is placed at a likely size (a foldable as its cover display), and an iPhone Duo
 * open on its inner display, or a turned iPad, is wider once its picture arrives, wide enough to
 * cover its neighbours. While nobody has moved, resized, added or removed a device, each of these
 * devices' first shape lays the row out again; after that, a shape keeps a device where it stands.
 */
export class FirstShapes {
  #waiting = new Set<string>();

  /** The canvas has just laid out these devices, whose shapes it did not know. */
  arranged(ids: Iterable<string>) {
    this.#waiting = new Set(ids);
  }

  /** Someone changed the canvas: its layout is theirs now. */
  touched() {
    this.#waiting.clear();
  }

  /** A device's first shape arrived; whether the row should be laid out again for it. */
  shaped(id: string): boolean {
    return this.#waiting.delete(id);
  }
}

/**
 * One tidy row: every device at its Arrange scale, centred on a common line, with even gaps, the
 * row centred on the canvas's origin. Devices keep their order.
 */
export function arrange(entries: ReadonlyArray<{ id: string; body: Size }>): CanvasMember[] {
  const scaled = entries.map((entry) => {
    const scale = clampScale(ARRANGE_SCALE, entry.body);
    return { id: entry.id, scale, width: entry.body.width * scale };
  });
  const total = scaled.reduce((sum, entry) => sum + entry.width, 0) + ARRANGE_GAP * Math.max(0, scaled.length - 1);
  let left = -total / 2;
  return scaled.map(({ id, scale, width }) => {
    const member = { id, x: left + width / 2, y: 0, scale };
    left += width + ARRANGE_GAP;
    return member;
  });
}

/** What a sidebar row dragged towards the canvas carries: the device's identifier. */
export const DEVICE_DRAG_TYPE = 'application/x-tether-device';

/**
 * Where a device added to the canvas goes: centred on `at` when it was dropped there, and
 * otherwise at the end of the row, a gap to the right of whatever stands furthest right, centred
 * on the row's line (or on the origin when the canvas is empty).
 */
export function placeNew(id: string, body: Size, boxes: readonly Rect[], at?: Point): CanvasMember {
  const scale = clampScale(ARRANGE_SCALE, body);
  if (at) return { id, x: at.x, y: at.y, scale };
  const width = body.width * scale;
  if (!boxes.length) return { id, x: 0, y: 0, scale };
  const right = Math.max(...boxes.map((box) => box.x + box.width));
  return { id, x: right + ARRANGE_GAP + width / 2, y: 0, scale };
}

/** The member moved by `delta` canvas units. */
export function moveMember(member: CanvasMember, delta: Point): CanvasMember {
  return { ...member, x: member.x + delta.x, y: member.y + delta.y };
}

/**
 * The member resized by its bottom-right corner handle to reach `pointer` (canvas units), its
 * proportions kept and its top-left corner where it was.
 */
export function resizeFromCorner(member: CanvasMember, body: Size, pointer: Point): CanvasMember {
  const box = memberBox(member, body);
  const wanted = Math.max((pointer.x - box.x) / body.width, (pointer.y - box.y) / body.height);
  const scale = clampScale(wanted, body);
  return { ...member, scale, x: box.x + body.width * scale / 2, y: box.y + body.height * scale / 2 };
}

/** The member whose body is at `point` (canvas units): the last drawn, which is on top, wins. */
export function hitTest(boxes: ReadonlyArray<{ id: string; box: Rect }>, point: Point): string | null {
  for (let index = boxes.length - 1; index >= 0; index -= 1) {
    const { id, box } = boxes[index];
    if (point.x >= box.x && point.x <= box.x + box.width && point.y >= box.y && point.y <= box.y + box.height) {
      return id;
    }
  }
  return null;
}

// MARK: Viewport

export function clampZoom(zoom: number): number {
  return Number.isFinite(zoom) ? Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, zoom)) : 1;
}

/** The smallest rectangle around every box, or null for none. */
export function boundsOf(boxes: readonly Rect[]): Rect | null {
  if (!boxes.length) return null;
  const left = Math.min(...boxes.map((box) => box.x));
  const top = Math.min(...boxes.map((box) => box.y));
  const right = Math.max(...boxes.map((box) => box.x + box.width));
  const bottom = Math.max(...boxes.map((box) => box.y + box.height));
  return { x: left, y: top, width: right - left, height: bottom - top };
}

/** A view point, in CSS pixels from the surface's top-left, as a canvas point. */
export function toCanvas(viewport: Viewport, point: Point): Point {
  return { x: (point.x - viewport.x) / viewport.zoom, y: (point.y - viewport.y) / viewport.zoom };
}

/** A canvas point as a view point. */
export function toView(viewport: Viewport, point: Point): Point {
  return { x: point.x * viewport.zoom + viewport.x, y: point.y * viewport.zoom + viewport.y };
}

/**
 * Zoom to Fit: every box in view, centred, with padding around them and room for the labels above.
 * Never zooms in past actual size, so a lone watch is not blown up.
 */
export function fitViewport(boxes: readonly Rect[], view: Size, padding = FIT_PADDING): Viewport {
  const bounds = boundsOf(boxes);
  if (!bounds || !(view.width > 0 && view.height > 0)) {
    return { x: view.width / 2, y: view.height / 2, zoom: 1 };
  }
  const room = { width: Math.max(1, view.width - 2 * padding), height: Math.max(1, view.height - 2 * padding - LABEL_ROOM) };
  const zoom = clampZoom(Math.min(1, room.width / bounds.width, room.height / bounds.height));
  const centre = { x: bounds.x + bounds.width / 2, y: bounds.y + bounds.height / 2 };
  return { zoom, x: view.width / 2 - centre.x * zoom, y: view.height / 2 + LABEL_ROOM / 2 - centre.y * zoom };
}

/** The viewport zoomed by `factor` about a view point, which stays where it is. */
export function zoomAbout(viewport: Viewport, factor: number, about: Point): Viewport {
  const zoom = clampZoom(viewport.zoom * factor);
  const anchor = toCanvas(viewport, about);
  return { zoom, x: about.x - anchor.x * zoom, y: about.y - anchor.y * zoom };
}

/** The viewport at `zoom` about a view point. */
export function zoomTo(viewport: Viewport, zoom: number, about: Point): Viewport {
  return zoomAbout(viewport, clampZoom(zoom) / viewport.zoom, about);
}

/** The viewport moved by `delta` view pixels. */
export function panBy(viewport: Viewport, delta: Point): Viewport {
  return { ...viewport, x: viewport.x + delta.x, y: viewport.y + delta.y };
}

/** How much a Control- or Command-scroll (or a trackpad pinch reported as one) zooms. */
export function wheelZoomFactor(deltaY: number): number {
  return Math.exp(-Math.max(-50, Math.min(50, deltaY)) * 0.01);
}

/**
 * Brings a box into view: the viewport moved the least that shows it whole, with its label, or
 * zoomed out to fit it when it is larger than the view.
 */
export function revealBox(viewport: Viewport, box: Rect, view: Size, padding = 24): Viewport {
  const top = box.y - LABEL_ROOM;
  const height = box.height + LABEL_ROOM;
  if (box.width * viewport.zoom > view.width - 2 * padding || height * viewport.zoom > view.height - 2 * padding) {
    return fitViewport([box], view, padding);
  }
  const shown = toView(viewport, { x: box.x, y: top });
  const right = shown.x + box.width * viewport.zoom;
  const bottom = shown.y + height * viewport.zoom;
  let dx = 0;
  let dy = 0;
  if (shown.x < padding) dx = padding - shown.x;
  else if (right > view.width - padding) dx = view.width - padding - right;
  if (shown.y < padding) dy = padding - shown.y;
  else if (bottom > view.height - padding) dy = view.height - padding - bottom;
  return dx || dy ? panBy(viewport, { x: dx, y: dy }) : viewport;
}

/** Whether two viewports are the same, to skip work for a pan or zoom that changes nothing. */
export function sameViewport(a: Viewport, b: Viewport): boolean {
  return a.x === b.x && a.y === b.y && a.zoom === b.zoom;
}

// MARK: Members

/** The devices the canvas takes when it is first shown: the running ones, by name, up to the seed limit. */
export function initialMembers(devices: readonly Device[]): string[] {
  return devices.filter((device) => device.state === 'booted').sort(inDisplayOrder)
    .slice(0, CANVAS_SEED_LIMIT).map((device) => device.id);
}

export interface CanvasSeedContext {
  sessions: SessionsSnapshot;
  keepsSessions: boolean;
  fleetHub: boolean;
  protocolVersion: number;
}

/** Wait for the first report on this connection, including after a reconnect. */
export function canvasWaitingForSessions({
  sessions, keepsSessions, fleetHub, protocolVersion,
}: CanvasSeedContext): boolean {
  return (keepsSessions || fleetHub) && !sessions.kept && protocolVersion >= SESSIONS_PROTOCOL_VERSION;
}

type CanvasSeedPlan = { status: 'wait' } | { status: 'ready'; ids: string[] };

/** An older hub connection cannot report sessions. Leave its canvas empty until the person adds a device. */
export function canvasSeedPlan(context: CanvasSeedContext & { devices: readonly Device[] }): CanvasSeedPlan {
  if (canvasWaitingForSessions(context)) return { status: 'wait' };
  const { devices, sessions, keepsSessions, fleetHub } = context;
  const managed = sessions.kept || keepsSessions || fleetHub;
  if (managed && context.protocolVersion < PREVIEW_VERSION) return { status: 'ready', ids: [] };
  const available = managed ? devices.filter((device) => mayPreview(sessions.byDevice.get(device.id), true)) : devices;
  return { status: 'ready', ids: initialMembers(available) };
}

/** The members whose devices the host still lists: a device it no longer lists drops off. */
export function keepListed(members: readonly CanvasMember[], devices: readonly Device[]): CanvasMember[] {
  const listed = new Set(devices.map((device) => device.id));
  const kept = members.filter((member) => listed.has(member.id));
  return kept.length === members.length ? members as CanvasMember[] : kept;
}

/** Whether another device fits, and if not, why. */
export function addRefusal(members: readonly CanvasMember[]): string | null {
  return members.length >= CANVAS_LIMIT
    ? `The canvas shows up to ${CANVAS_LIMIT} devices at once. Remove one to add another.`
    : null;
}

/**
 * What Add offers: running devices not on the canvas, and stopped simulators and emulators to
 * start and add, as the Grid's start list has them.
 */
export function addCandidates(devices: readonly Device[], members: readonly CanvasMember[]) {
  const on = new Set(members.map((member) => member.id));
  const off = devices.filter((device) => !on.has(device.id));
  return {
    running: off.filter((device) => device.state === 'booted').sort(inDisplayOrder),
    startable: off.filter((device) => (device.canBoot && device.state === 'shutdown') || device.state === 'booting')
      .sort(inDisplayOrder),
  };
}

/** The list with a member taken off. */
export function removeMember(members: readonly CanvasMember[], id: string): CanvasMember[] {
  return members.filter((member) => member.id !== id);
}

/** The list with one member replaced. */
export function replaceMember(members: readonly CanvasMember[], next: CanvasMember): CanvasMember[] {
  return members.map((member) => (member.id === next.id ? next : member));
}

// MARK: Selection

/**
 * What choosing a device in the sidebar does while the canvas shows: one on the canvas is selected
 * there and brought into view; another leaves the canvas and shows alone, as without it.
 */
export function sidebarChoice(members: readonly CanvasMember[], id: string): 'select' | 'leave' {
  return members.some((member) => member.id === id) ? 'select' : 'leave';
}

/** The device the selection moves to from the keyboard: the next or previous on the canvas, wrapping. */
export function stepSelection(members: readonly CanvasMember[], selectedId: string | null, step: 1 | -1): string | null {
  if (!members.length) return null;
  const index = members.findIndex((member) => member.id === selectedId);
  if (index < 0) return members[step > 0 ? 0 : members.length - 1].id;
  return members[(index + step + members.length) % members.length].id;
}

/**
 * The selection after `removedId` leaves the canvas: unchanged unless it was the one selected,
 * then the device after it (or before it, at the end), or none when the canvas is empty.
 */
export function selectionAfterRemoval(
  members: readonly CanvasMember[],
  removedId: string,
  selectedId: string | null,
): string | null {
  if (selectedId !== removedId) return selectedId;
  const index = members.findIndex((member) => member.id === removedId);
  const rest = members.filter((member) => member.id !== removedId);
  if (!rest.length) return null;
  return rest[Math.min(Math.max(0, index), rest.length - 1)].id;
}

/**
 * The device to select when the canvas shows: the selected one if it is on the canvas, else the
 * first device on it, else the selection as it was.
 */
export function selectionOnEntering(members: readonly CanvasMember[], selectedId: string | null): string | null {
  if (members.some((member) => member.id === selectedId) || !members.length) return selectedId;
  return members[0].id;
}

// MARK: Storage

const finite = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value);

/** What was kept, checked: anything malformed is left out, and the list is cut to the limit. */
export function parseCanvasState(raw: string | null): CanvasState {
  if (!raw) return { members: [], seeded: false };
  try {
    const value = JSON.parse(raw) as { members?: unknown; seeded?: unknown };
    const seen = new Set<string>();
    const members = (Array.isArray(value.members) ? value.members : []).flatMap((entry: unknown) => {
      const member = entry as Partial<CanvasMember> | null;
      if (!member || typeof member.id !== 'string' || !member.id || seen.has(member.id)) return [];
      if (!finite(member.x) || !finite(member.y) || !finite(member.scale) || member.scale <= 0) return [];
      seen.add(member.id);
      return [{ id: member.id, x: member.x, y: member.y, scale: member.scale }];
    }).slice(0, CANVAS_LIMIT);
    return { members, seeded: value.seeded === true };
  } catch {
    return { members: [], seeded: false };
  }
}

/** Where a host's canvas is kept: each Mac the browser pairs with has its own devices. */
export function canvasStorageKey(hostId: string): string {
  return `${CANVAS_STORAGE_KEY}.${hostId}`;
}

export function readCanvasState(storage: Pick<Storage, 'getItem'> | null, hostId: string): CanvasState {
  try {
    return parseCanvasState(storage?.getItem(canvasStorageKey(hostId)) ?? null);
  } catch {
    return { members: [], seeded: false };
  }
}

export function saveCanvasState(storage: Pick<Storage, 'setItem'> | null, hostId: string, state: CanvasState): void {
  try {
    storage?.setItem(canvasStorageKey(hostId), JSON.stringify(state));
  } catch {
    // The canvas lasts for this page only.
  }
}

export function readCanvasActive(storage: Pick<Storage, 'getItem'> | null): boolean {
  try {
    return storage?.getItem(CANVAS_ACTIVE_KEY) === 'true';
  } catch {
    return false;
  }
}

export function saveCanvasActive(storage: Pick<Storage, 'setItem'> | null, active: boolean): void {
  try {
    storage?.setItem(CANVAS_ACTIVE_KEY, String(active));
  } catch {
    // Remembered for this page only.
  }
}

/** "4 devices · Apple Watch Ultra 4": the title bar's subtitle while the canvas shows. */
export function canvasSubtitle(count: number, selected: Device | null): string {
  const devices = `${count} ${count === 1 ? 'device' : 'devices'}`;
  return selected ? `${devices} · ${selected.name}` : devices;
}
