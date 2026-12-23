// The buttons on the sides of the drawn device, where Tether's Mac window draws them (see
// `DeviceShape` in the app), where they land in the view, what each device can do with them, and
// what a click or a held click sends.

import type { Device, HardwareButton, Rect } from '../types.ts';
import type { FrameLayout, FrameShape } from './frame.ts';

/** `mute` is the Ring/Silent switch: the page mutes a simulator, as it does from More Actions. */
export type FrameControl = HardwareButton | 'mute';

export type ButtonEdge = 'top' | 'right' | 'bottom' | 'left';

/** A button on an edge of the upright body, in points: `center` runs along the edge from the
 *  body's top (left and right edges) or left (top edge). */
export interface SideButtonSpec {
  edge: ButtonEdge;
  center: number;
  length: number;
  control: FrameControl;
  /** Held on the device when the click is held, as the Mac window does. */
  holds: boolean;
}

export interface PlacedButton {
  /** The edge as drawn, after the device turned. */
  edge: ButtonEdge;
  /** In the view, in CSS pixels. */
  rect: Rect;
  control: FrameControl;
  holds: boolean;
}

/** How far a button stands out from the body, in points. */
export const BUTTON_DEPTH = 4;
/** How far it reaches into the body, so there is no seam. */
const OVERLAP = 1;

/** A click held at least this long holds a button that holds (`FrameControl.holdThreshold`). */
export const HOLD_THRESHOLD_MS = 500;
/** The longest hold `press_button` takes. */
export const MAX_HOLD_MS = 10_000;

const spec = (edge: ButtonEdge, center: number, length: number, control: FrameControl, holds = false): SideButtonSpec =>
  ({ edge, center, length, control, holds });

/**
 * The side buttons of a body drawn around a screen of `width` × `height` points. A watch's crown
 * and buttons are not among them.
 */
export function sideButtons(shape: FrameShape, width: number, height: number): SideButtonSpec[] {
  // A model the catalogue knows has its own buttons, where that model has them.
  if (shape.buttons) return shape.buttons;
  const body = height + shape.insets.top + shape.insets.bottom;
  const phone = (center: number, length: number): SideButtonSpec[] => [
    spec('left', body * 0.20, body * 0.038, 'mute'),
    spec('left', body * 0.285, body * 0.068, 'volumeUp'),
    spec('left', body * 0.37, body * 0.068, 'volumeDown'),
    spec('right', body * center, body * length, 'lock', true),
  ];
  switch (shape.family) {
    case 'phoneWithIsland':
    case 'phoneWithNotch':
      return phone(0.31, 0.11);
    case 'phoneWithHomeButton':
      return phone(0.27, 0.075);
    case 'tablet':
    case 'tabletWithHomeButton':
    case 'androidTablet': {
      // The unit the body was measured in: 30, 44 and 28 points of side inset.
      const u = shape.insets.left / { tablet: 30, tabletWithHomeButton: 44, androidTablet: 28 }[shape.family];
      const bodyWidth = width + shape.insets.left + shape.insets.right;
      return [
        spec('top', bodyWidth - 120 * u, 70 * u, 'lock', true),
        spec('right', 150 * u, 64 * u, 'volumeUp'),
        spec('right', 230 * u, 64 * u, 'volumeDown'),
      ];
    }
    case 'foldableCover': {
      const u = width / 466;
      return [
        spec('top', 269 * u, 66 * u, 'volumeDown'),
        spec('top', 349 * u, 66 * u, 'volumeUp'),
        spec('right', 258 * u, 113 * u, 'lock', true),
      ];
    }
    case 'foldableInner': {
      const u = width / 669;
      return [
        spec('left', 147 * u, 66 * u, 'volumeUp'),
        spec('left', 221 * u, 66 * u, 'volumeDown'),
        spec('top', 252 * u, 113 * u, 'lock', true),
      ];
    }
    case 'androidPhone':
    case 'androidFoldableCover':
    case 'androidFoldableInner':
    case 'androidFlipCover':
    case 'androidFlipInner':
      return [
        spec('right', body * 0.27, body * 0.068, 'volumeUp'),
        spec('right', body * 0.355, body * 0.068, 'volumeDown'),
        spec('right', body * 0.48, body * 0.085, 'lock', true),
      ];
    default:
      return [];
  }
}

const NEXT_EDGE: Record<ButtonEdge, ButtonEdge> = { top: 'right', right: 'bottom', bottom: 'left', left: 'top' };

/** Where the buttons land in the view, for the body laid out as `layout`, turned with it. */
export function placeSideButtons(
  specs: readonly SideButtonSpec[],
  shape: FrameShape,
  width: number,
  height: number,
  layout: Pick<FrameLayout, 'body' | 'scale' | 'turns'>,
): PlacedButton[] {
  const bodyWidth = width + shape.insets.left + shape.insets.right;
  const bodyHeight = height + shape.insets.top + shape.insets.bottom;
  const quarter = ((layout.turns % 4) + 4) % 4;
  return specs.map(({ edge, center, length, control, holds }) => {
    const depth = BUTTON_DEPTH;
    const along = center - length / 2;
    let rect: Rect;
    if (edge === 'left') rect = { x: -depth, y: along, width: depth + OVERLAP, height: length };
    else if (edge === 'right') rect = { x: bodyWidth - OVERLAP, y: along, width: depth + OVERLAP, height: length };
    else if (edge === 'top') rect = { x: along, y: -depth, width: length, height: depth + OVERLAP };
    else rect = { x: along, y: bodyHeight - OVERLAP, width: length, height: depth + OVERLAP };
    let drawn = edge;
    let boxHeight = bodyHeight;
    let boxWidth = bodyWidth;
    for (let turn = 0; turn < quarter; turn += 1) {
      rect = { x: boxHeight - rect.y - rect.height, y: rect.x, width: rect.height, height: rect.width };
      [boxWidth, boxHeight] = [boxHeight, boxWidth];
      drawn = NEXT_EDGE[drawn];
    }
    return {
      edge: drawn,
      control,
      holds,
      rect: {
        x: layout.body.x + rect.x * layout.scale,
        y: layout.body.y + rect.y * layout.scale,
        width: rect.width * layout.scale,
        height: rect.height * layout.scale,
      },
    };
  });
}

export function sameButtons(a: readonly PlacedButton[], b: readonly PlacedButton[]): boolean {
  return a.length === b.length && a.every((button, index) => {
    const other = b[index];
    return button.control === other.control && button.edge === other.edge
      && button.rect.x === other.rect.x && button.rect.y === other.rect.y
      && button.rect.width === other.rect.width && button.rect.height === other.rect.height;
  });
}

type ButtonDevice = Pick<Device, 'kind' | 'platform'>;

/**
 * Whether the device has a way to press `button`: an Apple Watch has no volume buttons Tether can
 * press, and a real iPhone or iPad offers no way to press its side button.
 */
export function supportsButton(device: ButtonDevice, button: HardwareButton): boolean {
  if (device.platform === 'watchOs') return button !== 'volumeUp' && button !== 'volumeDown';
  const realApple = device.kind === 'physical' && (device.platform === 'ios' || device.platform === 'ipadOs');
  return !(realApple && button === 'lock');
}

/** Whether Tether can hold the device's buttons down: a simulator's only. */
export function canHoldButtons(device: ButtonDevice): boolean {
  return device.kind === 'simulator' && device.platform !== 'android';
}

/** What a click held for `heldMs` sends. */
export function frameClick(
  button: Pick<PlacedButton, 'holds'>,
  heldMs: number,
  canHold: boolean,
): { type: 'press' } | { type: 'hold'; ms: number } {
  if (button.holds && canHold && heldMs >= HOLD_THRESHOLD_MS) {
    return { type: 'hold', ms: Math.min(Math.round(heldMs), MAX_HOLD_MS) };
  }
  return { type: 'press' };
}

export function buttonName(control: FrameControl, device: Pick<Device, 'platform'>, muted: boolean): string {
  switch (control) {
    case 'mute': return muted ? 'Unmute' : 'Mute';
    case 'lock': return device.platform === 'android' ? 'Power' : 'Lock';
    case 'volumeUp': return 'Volume Up';
    case 'volumeDown': return 'Volume Down';
    default: return control;
  }
}

/** The name `press_button` takes. */
export function toolButtonName(button: HardwareButton): string {
  return button.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
}
