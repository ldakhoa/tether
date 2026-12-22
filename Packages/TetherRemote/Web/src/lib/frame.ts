// The device drawn around the mirrored screen, as Tether's Mac window draws it (see
// `DeviceShape` in the app): which kind of body a device gets, its measurements for a screen of a
// given size, and where the body, the screen and the screen's cutout land in a view.

import type { Device, Point, Rect, Size } from '../types.ts';
import { DEVICE_CATALOG, type DeviceCatalogEntry } from './deviceCatalog.generated.ts';
import type { SideButtonSpec } from './frameButtons.ts';

/** Space between the drawn body and the edges of the view, in CSS pixels. */
export const VIEW_MARGIN = 16;

export type FrameFamily =
  | 'phoneWithIsland'
  | 'phoneWithNotch'
  | 'phoneWithHomeButton'
  | 'tablet'
  | 'tabletWithHomeButton'
  | 'foldableCover'
  | 'foldableInner'
  | 'androidPhone'
  | 'androidTablet'
  | 'androidFoldableCover'
  | 'androidFoldableInner'
  | 'androidFlipCover'
  | 'androidFlipInner'
  | 'watch'
  | 'watchWithActionButton'
  | 'generic';

export type FoldableDisplayKind = 'cover' | 'inner';
export type FoldAxis = 'horizontal' | 'vertical';

export interface EdgeInsets {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

export interface CutoutSpec {
  kind: 'island' | 'notch' | 'punch-hole';
  width: number;
  height: number;
  top: number;
}

export interface FrameShape {
  family: FrameFamily;
  insets: EdgeInsets;
  screenRadius: number;
  bodyRadius: number;
  band: number;
  cutout: CutoutSpec | null;
  homeButton: number | null;
  screenCorners?: number[];
  bodyCorners?: number[];
  spine?: number;
  topSpine?: number;
  crease?: FoldAxis;
  /** The model's own buttons, in points, when the catalogue knows the model. */
  buttons?: SideButtonSpec[];
  /** The metal band's colour (`#rrggbb`), when the catalogue knows the model. */
  metal?: string;
}

export interface FrameLayout {
  scale: number;
  fitScale: number;
  turns: number;
  body: Rect;
  screen: Rect;
  cutout: Rect | null;
  cutoutKind: 'island' | 'notch' | 'punch-hole' | null;
  homeButton: Rect | null;
  screenRadius: number;
  bodyRadius: number;
  band: number;
  screenCorners: number[] | undefined;
  bodyCorners: number[] | undefined;
  hinge: Rect | null;
  hingeKind: 'spine' | 'top-spine' | 'crease' | null;
  creaseAxis: FoldAxis | null;
}

export interface HingeBend {
  vertical: boolean;
  halfTurn: number;
  distance: number;
  depth: number;
  cosine: number;
  scale: number;
  x: number;
  y: number;
}

export interface HingePanelStyle {
  transform: string;
  clipPath: string;
}

/**
 * What the page knows about a device to draw it. `modelIdentifier` (such as `iPhone18,1`) and
 * `enclosureColor` (the device's colour code) pick the exact model and finish when the host
 * reports them; without them the model is found by its name and drawn in its default colour.
 */
export type DeviceHint = Pick<Device, 'platform' | 'modelName'> & {
  name?: string;
  modelIdentifier?: string;
  enclosureColor?: string;
};

function androidModel(device: DeviceHint | null | undefined): string | undefined {
  if (device?.platform !== 'android') return undefined;
  return (device.modelName || device.name)?.toLowerCase().replaceAll('_', ' ').replace(/^google /, '');
}

const contains = (device: DeviceHint | null | undefined, needles: readonly string[]): boolean => {
  const hay = `${device?.modelName ?? ''} ${device?.name ?? ''}`.toLowerCase();
  return needles.some((needle) => hay.includes(needle.toLowerCase()));
};

const aspect = (width: number, height: number): number => {
  const short = Math.min(width, height);
  return short > 0 ? Math.max(width, height) / short : 0;
};

/** True for Xcode's iPhone Duo foldable simulator (which uses Apple's 3D USDZ shell). */
export function isAppleFoldable(device: DeviceHint | null | undefined): boolean {
  if (!device || device.platform !== 'ios') return false;
  return contains(device, ['iPhone Duo']);
}

/** True for clamshell / flip Android foldables (Galaxy Z Flip, Razr, 6.7" Flip). */
export function isAndroidFlip(device: DeviceHint | null | undefined): boolean {
  if (!device || device.platform !== 'android') return false;
  return contains(device, ['flip', 'razr', '6.7in', 'clamshell']);
}

/** True for book-style Android foldables (Pixel 9 Pro Fold, Pixel Fold, Galaxy Z Fold, 7.6" Foldable). */
export function isAndroidBookFoldable(device: DeviceHint | null | undefined, foldable = false): boolean {
  if (!device || device.platform !== 'android' || isAndroidFlip(device)) return false;
  return foldable || contains(device, ['fold']);
}

/** True for Android tablets (Pixel Tablet, Pixel C, Galaxy Tab, or smallest width >= 600 dp). */
export function isAndroidTablet(
  device: DeviceHint | null | undefined,
  width = 1,
  height = 3,
  foldable = false,
): boolean {
  if (!device || device.platform !== 'android') return false;
  if (isAndroidFlip(device) || isAndroidBookFoldable(device, foldable)) return false;
  if (contains(device, ['tablet', 'tab ', 'pixel c', 'tangorpro'])) return true;
  return Math.min(width, height) >= 600;
}

/** Native fold axis of a foldable device (matching `AndroidFoldableSpec.axis` and `DeviceShape.Hinge`). */
export function foldableAxis(device: DeviceHint | null | undefined): FoldAxis {
  if (device?.platform === 'android' && !isAndroidFlip(device)) return 'vertical';
  return 'horizontal';
}

/** The Mac chooses the active Duo display by its shorter dimension in points. */
export function foldableDisplayKind(width: number, height: number): FoldableDisplayKind {
  return Math.min(width, height) >= 560 ? 'inner' : 'cover';
}

/** Active display label ("Inner" or "Cover") for any foldable device, matching Mac's `activeDisplayName`. */
export function foldableDisplayLabel(
  device: DeviceHint | null | undefined,
  width: number,
  height: number,
  foldable = false,
): 'Cover' | 'Inner' | null {
  if (!foldable && !isAppleFoldable(device) && !isAndroidFlip(device) && !isAndroidBookFoldable(device)) {
    return null;
  }
  const family = frameFamily(device, width, height, foldable);
  if (family === 'foldableInner' || family === 'androidFoldableInner' || family === 'androidFlipInner') {
    return 'Inner';
  }
  if (family === 'foldableCover' || family === 'androidFoldableCover' || family === 'androidFlipCover') {
    return 'Cover';
  }
  return null;
}

/**
 * The kind of body to draw, matching `DeviceShapeCatalog` on Mac:
 * Apple phones/tablets/watches/iPhone Duo AND native Android phones, tablets, book foldables, and flips.
 */
export function frameFamily(
  device: DeviceHint | null | undefined,
  width = 1,
  height = 3,
  foldable = false,
): FrameFamily {
  if (isAppleFoldable(device) || (foldable && device?.platform === 'ios')) {
    return foldableDisplayKind(width, height) === 'inner' ? 'foldableInner' : 'foldableCover';
  }
  if (device?.platform === 'android') {
    if (isAndroidFlip(device)) {
      return Math.max(width, height) >= 500 && aspect(width, height) >= 1.6
        ? 'androidFlipInner'
        : 'androidFlipCover';
    }
    if (isAndroidBookFoldable(device, foldable)) {
      if (androidModel(device) === 'pixel 9 pro fold') {
        return aspect(width, height) < 1.55 ? 'androidFoldableInner' : 'androidFoldableCover';
      }
      return (Math.min(width, height) >= 560 || aspect(width, height) < 1.55)
        ? 'androidFoldableInner'
        : 'androidFoldableCover';
    }
    if (isAndroidTablet(device, width, height, foldable)) return 'androidTablet';
    return 'androidPhone';
  }
  if (foldable) {
    return foldableDisplayKind(width, height) === 'inner' ? 'foldableInner' : 'foldableCover';
  }
  switch (device?.platform) {
    case 'ios':
      if (contains(device, ['iPhone SE', 'iPhone 8', 'iPhone 7', 'iPhone 6'])
          || aspect(width, height) < 2) return 'phoneWithHomeButton';
      if (contains(device, ['iPhone 14']) && contains(device, ['Pro'])) return 'phoneWithIsland';
      if (contains(device, ['iPhone X', 'iPhone 11', 'iPhone 12', 'iPhone 13', 'iPhone 14',
        'iPhone 16e'])) return 'phoneWithNotch';
      return 'phoneWithIsland';
    case 'ipadOs':
      return contains(device, [
        'iPad (5th', 'iPad (6th', 'iPad (7th', 'iPad (8th', 'iPad (9th', 'iPad mini 4',
        'iPad mini (5th', 'iPad Air 2', 'iPad Air (3rd', 'iPad Pro (9.7', 'iPad Pro (10.5',
        '(12.9-inch) (2nd', '(12.9-inch) (1st',
      ]) ? 'tabletWithHomeButton' : 'tablet';
    case 'watchOs':
      return contains(device, ['Ultra']) ? 'watchWithActionButton' : 'watch';
    default:
      return 'generic';
  }
}

const uniform = (value: number): EdgeInsets => ({ top: value, right: value, bottom: value, left: value });

/**
 * A family's body for a screen of `width` × `height` points, all in points.
 */
export function frameShape(family: FrameFamily, width: number, height: number): FrameShape {
  const short = Math.min(width, height);
  switch (family) {
    case 'phoneWithIsland': {
      const u = short / 402;
      return {
        family, insets: uniform(17 * u), screenRadius: 55 * u, bodyRadius: 72 * u, band: 4 * u,
        cutout: { kind: 'island', width: 125 * u, height: 37 * u, top: 11 * u }, homeButton: null,
      };
    }
    case 'phoneWithNotch': {
      const u = short / 390;
      return {
        family, insets: uniform(19 * u), screenRadius: 47 * u, bodyRadius: 66 * u, band: 4 * u,
        cutout: { kind: 'notch', width: 162 * u, height: 33 * u, top: 0 }, homeButton: null,
      };
    }
    case 'phoneWithHomeButton': {
      const u = short / 375;
      return {
        family, insets: { top: 104 * u, right: 22 * u, bottom: 104 * u, left: 22 * u },
        screenRadius: 0, bodyRadius: 62 * u, band: 4 * u, cutout: null, homeButton: 62 * u,
      };
    }
    case 'tablet': {
      const u = short / 820;
      return {
        family, insets: uniform(30 * u), screenRadius: 20 * u, bodyRadius: 50 * u, band: 4 * u,
        cutout: null, homeButton: null,
      };
    }
    case 'tabletWithHomeButton': {
      const u = short / 810;
      return {
        family, insets: { top: 96 * u, right: 44 * u, bottom: 96 * u, left: 44 * u },
        screenRadius: 0, bodyRadius: 56 * u, band: 4 * u, cutout: null, homeButton: 58 * u,
      };
    }
    case 'foldableCover': {
      const u = width / 466;
      return {
        family, insets: { top: 14 * u, right: 22 * u, bottom: 14 * u, left: 26 * u },
        screenRadius: 59 * u, bodyRadius: 80 * u, band: 3 * u,
        screenCorners: [8, 59, 59, 8].map((radius) => radius * u),
        bodyCorners: [18, 80, 80, 18].map((radius) => radius * u),
        spine: 9 * u, cutout: null, homeButton: null,
      };
    }
    case 'foldableInner': {
      const u = width / 669;
      return {
        family, insets: uniform(17 * u), screenRadius: 55 * u, bodyRadius: 72 * u, band: 3 * u,
        crease: 'horizontal', cutout: null, homeButton: null,
      };
    }
    case 'androidPhone': {
      const u = short / 412;
      return {
        family, insets: uniform(15 * u), screenRadius: 42 * u, bodyRadius: 56 * u, band: 3.5 * u,
        cutout: { kind: 'punch-hole', width: 18 * u, height: 18 * u, top: 13 * u }, homeButton: null,
      };
    }
    case 'androidTablet': {
      const u = short / 800;
      return {
        family, insets: uniform(28 * u), screenRadius: 18 * u, bodyRadius: 46 * u, band: 3.5 * u,
        cutout: null, homeButton: null,
      };
    }
    case 'androidFoldableCover': {
      const u = short / 412;
      return {
        family, insets: { top: 14 * u, right: 16 * u, bottom: 14 * u, left: 24 * u },
        screenRadius: 44 * u, bodyRadius: 58 * u, band: 3 * u,
        screenCorners: [10, 44, 44, 10].map((radius) => radius * u),
        bodyCorners: [18, 58, 58, 18].map((radius) => radius * u),
        spine: 8 * u,
        cutout: { kind: 'punch-hole', width: 17 * u, height: 17 * u, top: 12 * u },
        homeButton: null,
      };
    }
    case 'androidFoldableInner': {
      const u = short / 790;
      return {
        family, insets: uniform(20 * u), screenRadius: 26 * u, bodyRadius: 46 * u, band: 3.5 * u,
        crease: 'vertical', cutout: null, homeButton: null,
      };
    }
    case 'androidFlipCover': {
      const u = short / 400;
      return {
        family, insets: { top: 24 * u, right: 15 * u, bottom: 15 * u, left: 15 * u },
        screenRadius: 38 * u, bodyRadius: 52 * u, band: 3 * u,
        screenCorners: [10, 10, 38, 38].map((radius) => radius * u),
        bodyCorners: [18, 18, 52, 52].map((radius) => radius * u),
        topSpine: 8 * u, cutout: null, homeButton: null,
      };
    }
    case 'androidFlipInner': {
      const u = short / 412;
      return {
        family, insets: uniform(15 * u), screenRadius: 40 * u, bodyRadius: 54 * u, band: 3.5 * u,
        crease: 'horizontal',
        cutout: { kind: 'punch-hole', width: 18 * u, height: 18 * u, top: 12 * u },
        homeButton: null,
      };
    }
    case 'watch':
    case 'watchWithActionButton': {
      const ultra = family === 'watchWithActionButton';
      const u = short / 208;
      return {
        family, insets: uniform((ultra ? 20 : 16) * u), screenRadius: (ultra ? 30 : 40) * u,
        bodyRadius: (ultra ? 46 : 54) * u, band: 4 * u, cutout: null, homeButton: null,
      };
    }
    default: {
      const inset = Math.max(10, short * 0.04);
      const radius = short * 0.06;
      return {
        family: 'generic', insets: uniform(inset), screenRadius: radius, bodyRadius: radius + inset,
        band: Math.max(2, inset * 0.2), cutout: null, homeButton: null,
      };
    }
  }
}

/** A model name folded for lookup: lower case, single spaces, small capitals as letters. */
export function normalizeModelName(name: string): string {
  return name.replaceAll('ʀ', 'r').replaceAll('ꜱ', 's').toLowerCase().split(/\s+/).filter(Boolean).join(' ');
}

const catalogById = new Map<string, DeviceCatalogEntry>();
const catalogByName = new Map<string, DeviceCatalogEntry>();
for (const entry of DEVICE_CATALOG) {
  for (const id of entry.ids) if (!catalogById.has(id)) catalogById.set(id, entry);
  const key = normalizeModelName(entry.name);
  if (!catalogByName.has(key)) catalogByName.set(key, entry);
}

/**
 * The catalogue's entry for an iPhone or iPad (not the foldable), as the Mac's
 * `DeviceShapeCatalog.catalogEntry`: by model identifier, then by model name, then by the
 * device's name when that is a model's name.
 */
export function catalogEntry(device: DeviceHint | null | undefined): DeviceCatalogEntry | null {
  if (!device || (device.platform !== 'ios' && device.platform !== 'ipadOs') || isAppleFoldable(device)) return null;
  const byId = device.modelIdentifier ? catalogById.get(device.modelIdentifier) : undefined;
  if (byId) return byId;
  for (const name of [device.modelName, device.name]) {
    const entry = name ? catalogByName.get(normalizeModelName(name)) : undefined;
    if (entry) return entry;
  }
  return null;
}

/** The metal colour for `entry` in the finish `code` (a colour code or `#rrggbb`), else its default. */
export function catalogMetal(entry: DeviceCatalogEntry, code?: string | null): string {
  const raw = code?.trim().toLowerCase().replace(/^#/, '');
  if (raw) {
    const known = entry.colors[raw];
    if (known) return known;
    if (/^[0-9a-f]{6}$/.test(raw)) return `#${raw}`;
  }
  return entry.defaultMetal;
}

/**
 * The model's body around a screen of `width` × `height` points, scaled from the model's own
 * screen by width, as `DeviceShape.fromCatalog` on the Mac.
 */
export function catalogShape(entry: DeviceCatalogEntry, width: number, height: number, metal = entry.defaultMetal): FrameShape {
  const nativeW = Math.min(entry.pixelWidth, entry.pixelHeight) / entry.scale;
  const nativeH = Math.max(entry.pixelWidth, entry.pixelHeight) / entry.scale;
  const actualW = Math.min(width, height);
  const actualH = Math.max(width, height);
  const u = nativeW > 0 && actualW > 0 ? actualW / nativeW : 1;
  const [top, right, bottom, left] = entry.insets;
  const insets = { top: top * u, right: right * u, bottom: bottom * u, left: left * u };
  const nativeBodyW = nativeW + left + right;
  const nativeBodyH = nativeH + top + bottom;
  const scaleX = nativeBodyW > 0 ? (actualW + insets.left + insets.right) / nativeBodyW : u;
  const scaleY = nativeBodyH > 0 ? (actualH + insets.top + insets.bottom) / nativeBodyH : u;
  const cutout: CutoutSpec | null = !entry.cutout ? null : entry.cutout.kind === 'island'
    ? { kind: 'island', width: entry.cutout.width * u, height: entry.cutout.height * u, top: entry.cutout.top * u }
    : { kind: 'notch', width: entry.cutout.width * u, height: entry.cutout.height * u, top: 0 };
  return {
    family: entry.family,
    insets,
    screenRadius: entry.screenRadius * u,
    bodyRadius: entry.bodyRadius * u,
    band: entry.band * u,
    cutout,
    homeButton: entry.homeButton === null ? null : entry.homeButton * u,
    buttons: entry.buttons.map((button) => ({
      edge: button.edge,
      center: button.center * (button.edge === 'top' ? scaleX : scaleY),
      length: button.length * u,
      control: button.control,
      holds: button.holds,
    })),
    metal,
  };
}

const channel = (hex: string, at: number): number => parseInt(hex.slice(at, at + 2), 16) / 255;
const toHex = (value: number): string =>
  Math.round(Math.min(1, Math.max(0, value)) * 255).toString(16).padStart(2, '0');

/**
 * The metal band's gradient for a colour, top and bottom, as the Mac's `DeviceFramePalette`:
 * dark finishes are lifted on a dark page and light ones held down on a light page, so the
 * body's outline always shows.
 */
export function metalGradient(metal: string, dark: boolean): { top: string; bottom: string } {
  let r = channel(metal, 1);
  let g = channel(metal, 3);
  let b = channel(metal, 5);
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  if (dark && luminance < 0.28) {
    const lift = (0.28 - luminance) * 0.75;
    [r, g, b] = [r + lift, g + lift, b + lift];
  } else if (!dark && luminance > 0.78) {
    const scale = 0.78 / luminance;
    [r, g, b] = [r * scale, g * scale, b * scale];
  }
  const mix = (target: number, amount: number) =>
    `#${[r, g, b].map((value) => toHex(value + (target - value) * amount)).join('')}`;
  return { top: mix(1, dark ? 0.14 : 0.18), bottom: mix(0, dark ? 0.30 : 0.26) };
}

/**
 * The page's `--frame-metal-*` properties for a shape in its model's colour, for an element
 * that holds the body and its buttons; empty for a shape without one, which keeps the page's
 * neutral metal. Each takes the light or the dark gradient with the page's appearance.
 */
export function metalProperties(shape: Pick<FrameShape, 'metal'> | null | undefined): Record<string, string> {
  if (!shape?.metal) return {};
  const light = metalGradient(shape.metal, false);
  const dark = metalGradient(shape.metal, true);
  return {
    '--frame-metal-top': `light-dark(${light.top}, ${dark.top})`,
    '--frame-metal-bottom': `light-dark(${light.bottom}, ${dark.bottom})`,
  };
}

/** The `--frame-metal-*` properties for a device drawn in its model's colour (see `metalProperties`). */
export function deviceMetalProperties(device: DeviceHint | null | undefined): Record<string, string> {
  const entry = catalogEntry(device);
  return entry ? metalProperties({ metal: catalogMetal(entry, device?.enclosureColor) }) : {};
}

/** The shape to draw around a device's screen of `width` × `height` points. */
export function shapeForDevice(
  device: DeviceHint | null | undefined,
  width: number,
  height: number,
  foldable = false,
): FrameShape {
  const entry = foldable ? null : catalogEntry(device);
  if (entry) return catalogShape(entry, width, height, catalogMetal(entry, device?.enclosureColor));
  const shape = frameShape(frameFamily(device, width, height, foldable), width, height);
  const model = androidModel(device);
  if (model === 'pixel 9 pro fold' && shape.family === 'androidFoldableInner') {
    const unit = width / 2076;
    shape.insets = { left: 62 * unit, top: 62 * unit, right: 66 * unit, bottom: 60 * unit };
  } else if (model === 'pixel 9 pro fold' && shape.family === 'androidFoldableCover') {
    const unit = width / 1080;
    shape.insets = { left: 94 * unit, top: 70 * unit, right: 62 * unit, bottom: 60 * unit };
    shape.screenRadius = 75 * unit;
    shape.screenCorners = undefined;
  } else if (model === 'pixel 9' && shape.family === 'androidPhone') {
    const unit = width / 1080;
    shape.insets = { left: 55 * unit, top: 58 * unit, right: 63 * unit, bottom: 49 * unit };
    shape.screenRadius = 87 * unit;
  }
  return shape;
}

/** The screen of an iPhone Duo closed, in points: its cover display (`DeviceShapeCatalog`). */
export const APPLE_FOLDABLE_COVER_SIZE: Size = { width: 466, height: 678 };

/**
 * A typical screen for the device's kind, in points, for drawing a device that is not running, as
 * `placeholderScreenSize` in the app. A foldable is drawn closed, with its cover display's shape.
 */
export function placeholderScreenSize(device: DeviceHint): Size {
  if (isAppleFoldable(device)) return APPLE_FOLDABLE_COVER_SIZE;
  if (isAndroidFlip(device)) return { width: 400, height: 420 };
  const model = androidModel(device);
  if (model === 'pixel 9 pro fold' || model === 'pixel 9') {
    const density = model === 'pixel 9' ? 420 : 390;
    return { width: 1080 * 160 / density, height: 2424 * 160 / density };
  }
  if (isAndroidBookFoldable(device)) return { width: 411, height: 923 };
  if (isAndroidTablet(device)) return { width: 800, height: 1280 };
  switch (device.platform) {
    case 'ipadOs': return { width: 820, height: 1180 };
    case 'watchOs': return { width: 205, height: 251 };
    case 'tvOs': return { width: 960, height: 540 };
    case 'visionOs': return { width: 1280, height: 720 };
    case 'android': return { width: 412, height: 915 };
    default: return { width: 402, height: 874 };
  }
}

/** The shape drawn with Show Device Frame off: the screen alone, square. */
export const BARE_SHAPE: FrameShape = {
  family: 'generic',
  insets: { top: 0, right: 0, bottom: 0, left: 0 },
  screenRadius: 0,
  bodyRadius: 0,
  band: 0,
  cutout: null,
  homeButton: null,
};

/** Space around the screen alone, with Show Device Frame off, in CSS pixels. */
export const BARE_MARGIN = 12;

export function frameMargin(device: DeviceHint | null, showsFrame: boolean, standalone: boolean, viewHeight = Infinity): number {
  if (standalone && device?.platform === 'android') return 0;
  const margin = showsFrame ? VIEW_MARGIN : BARE_MARGIN;
  // When the inspector leaves very little height, keep most of it for the
  // picture. The canvas lays out its own tiles using the original margins.
  return standalone ? Math.min(margin, viewHeight / 12) : margin;
}

/**
 * Where a device that is not running lands in a view of `viewWidth` × `viewHeight` CSS pixels:
 * upright, with its typical screen, and with or without its frame, as the mirror would place it.
 */
export function placeholderLayout(
  device: DeviceHint,
  showsFrame: boolean,
  viewWidth: number,
  viewHeight: number,
  standalone = true,
): FrameLayout | null {
  const screen = placeholderScreenSize(device);
  const shape = showsFrame ? shapeForDevice(device, screen.width, screen.height) : BARE_SHAPE;
  return frameLayout(shape, screen.width, screen.height, 0, viewWidth, viewHeight,
    frameMargin(device, showsFrame, standalone, viewHeight));
}

/**
 * Turns a rectangle inside a `width` × `height` box a quarter turn clockwise, `turns` times.
 */
function turnRect(rect: Rect, width: number, height: number, turns: number): { rect: Rect; width: number; height: number } {
  let { x, y, width: w, height: h } = rect;
  let boxWidth = width;
  let boxHeight = height;
  for (let turn = 0; turn < turns; turn += 1) {
    [x, y, w, h] = [boxHeight - y - h, x, h, w];
    [boxWidth, boxHeight] = [boxHeight, boxWidth];
  }
  return { rect: { x, y, width: w, height: h }, width: boxWidth, height: boxHeight };
}

/** Minimum, maximum and per-step zoom factor (matches Mac `ZoomLevels`). */
export const ZOOM_MIN = 0.1;
export const ZOOM_MAX = 3;
export const ZOOM_STEP = 1.25;

/** Two scales closer than this look the same, so going from one to the other is no step. */
const ZOOM_SAME = 1.01;

/**
 * The scale at which each pixel of the device is one pixel of the display: 1.5 for an iPhone with
 * three pixels to the point on a Retina display. Null while the device's pixels to the point are
 * not known.
 */
export function pixelExactScale(devicePixelsPerPoint: number | null, pixelRatio: number): number | null {
  if (devicePixelsPerPoint === null || !(devicePixelsPerPoint > 0)) return null;
  const scale = devicePixelsPerPoint / (pixelRatio > 0 ? pixelRatio : 1);
  return Math.min(Math.max(scale, ZOOM_MIN), ZOOM_MAX);
}

/** One step larger, stopping on the way at `exact`, the device's `pixelExactScale`. */
export function zoomInScale(scale: number, exact: number | null = null): number | null {
  if (!(scale > 0 && scale < ZOOM_MAX)) return null;
  const next = Math.min(scale * ZOOM_STEP, ZOOM_MAX);
  // Also when the step would end just short of it, as it would look the same and the next one would pass it.
  if (exact !== null && exact > scale * ZOOM_SAME && exact < next * ZOOM_SAME) return exact;
  return next;
}

/** One step smaller, stopping on the way at `exact`, the device's `pixelExactScale`. */
export function zoomOutScale(scale: number, exact: number | null = null): number | null {
  if (!(Number.isFinite(scale) && scale > ZOOM_MIN)) return null;
  const next = Math.max(scale / ZOOM_STEP, ZOOM_MIN);
  if (exact !== null && exact < scale / ZOOM_SAME && exact > next / ZOOM_SAME) return exact;
  return next;
}

/**
 * Where a picture of `picture` pixels is drawn when its screen is laid out at `screen`, in CSS
 * pixels. The host gives a picture even sides, so it can be a pixel or two larger or smaller than
 * the screen it was asked for. It is then drawn at its own size, on whole pixels of the display:
 * each of its pixels is one of the display's, where one pixel less would blend every row and
 * column with the next and soften small text.
 */
export function picturePlace(screen: Rect, picture: Size, pixelRatio: number): Rect {
  const ratio = pixelRatio > 0 ? pixelRatio : 1;
  const fits = (length: number, pixels: number) => pixels > 0 && Math.abs(length * ratio - pixels) <= 2;
  if (!fits(screen.width, picture.width) || !fits(screen.height, picture.height)) return screen;
  const width = picture.width / ratio;
  const height = picture.height / ratio;
  const whole = (value: number) => Math.round(value * ratio) / ratio;
  return {
    x: whole(screen.x + (screen.width - width) / 2),
    y: whole(screen.y + (screen.height - height) / 2),
    width,
    height,
  };
}

/**
 * Where the drawing lands in a view of `viewWidth` × `viewHeight` CSS pixels.
 */
export function frameLayout(
  shape: FrameShape,
  pointWidth: number,
  pointHeight: number,
  turns: number,
  viewWidth: number,
  viewHeight: number,
  margin = VIEW_MARGIN,
  zoomScale: number | null = null,
): FrameLayout | null {
  if (!(pointWidth > 0 && pointHeight > 0 && viewWidth > 0 && viewHeight > 0)) return null;
  const { insets } = shape;
  const bodyWidth = insets.left + pointWidth + insets.right;
  const bodyHeight = insets.top + pointHeight + insets.bottom;
  const screen: Rect = { x: insets.left, y: insets.top, width: pointWidth, height: pointHeight };
  let cutout: Rect | null = null;
  if (shape.cutout) {
    const { width, height, top } = shape.cutout;
    cutout = { x: insets.left + (pointWidth - width) / 2, y: insets.top + top, width, height };
  }
  let homeButton: Rect | null = null;
  if (shape.homeButton) {
    const size = shape.homeButton;
    homeButton = {
      x: insets.left + (pointWidth - size) / 2,
      y: insets.top + pointHeight + (insets.bottom - size) / 2,
      width: size,
      height: size,
    };
  }

  const quarter = ((turns % 4) + 4) % 4;
  const turnedScreen = turnRect(screen, bodyWidth, bodyHeight, quarter);
  const uprightWidth = turnedScreen.width;
  const uprightHeight = turnedScreen.height;
  const room = Math.min(margin, Math.min(viewWidth, viewHeight) / 8);
  const fitScale = Math.max(0, Math.min((viewWidth - 2 * room) / uprightWidth,
    (viewHeight - 2 * room) / uprightHeight));
  const scale = typeof zoomScale === 'number' && Number.isFinite(zoomScale) && zoomScale > 0
    ? zoomScale
    : fitScale;
  const drawnW = uprightWidth * scale;
  const drawnH = uprightHeight * scale;
  const originX = drawnW + 2 * room > viewWidth ? room : (viewWidth - drawnW) / 2;
  const originY = drawnH + 2 * room > viewHeight ? room : (viewHeight - drawnH) / 2;
  const place = (rect: Rect): Rect => ({
    x: originX + rect.x * scale,
    y: originY + rect.y * scale,
    width: rect.width * scale,
    height: rect.height * scale,
  });
  const placeUnturned = (rect: Rect | null): Rect | null => {
    if (!rect) return null;
    const turned = place(turnRect(rect, bodyWidth, bodyHeight, quarter).rect);
    const centreX = turned.x + turned.width / 2;
    const centreY = turned.y + turned.height / 2;
    const width = rect.width * scale;
    const height = rect.height * scale;
    return { x: centreX - width / 2, y: centreY - height / 2, width, height };
  };

  const turnCorners = (corners: number[] | undefined): number[] | undefined =>
    corners?.map((_, index) => corners[(index - quarter + 4) % 4] * scale);
  let hinge: Rect | null = null;
  let hingeKind: 'spine' | 'top-spine' | 'crease' | null = null;
  if (shape.spine) {
    const rect: Rect = { x: 0, y: shape.band, width: shape.spine, height: bodyHeight - 2 * shape.band };
    hinge = place(turnRect(rect, bodyWidth, bodyHeight, quarter).rect);
    hingeKind = 'spine';
  } else if (shape.topSpine) {
    const rect: Rect = { x: shape.band, y: 0, width: bodyWidth - 2 * shape.band, height: shape.topSpine };
    hinge = place(turnRect(rect, bodyWidth, bodyHeight, quarter).rect);
    hingeKind = 'top-spine';
  } else if (shape.crease) {
    const rect: Rect = shape.crease === 'vertical'
      ? { x: bodyWidth / 2 - 0.5, y: 0, width: 1, height: bodyHeight }
      : { x: 0, y: bodyHeight / 2 - 0.5, width: bodyWidth, height: 1 };
    hinge = place(turnRect(rect, bodyWidth, bodyHeight, quarter).rect);
    hingeKind = 'crease';
  }

  return {
    scale,
    fitScale,
    turns: quarter,
    body: place({ x: 0, y: 0, width: uprightWidth, height: uprightHeight }),
    screen: place(turnedScreen.rect),
    cutout: placeUnturned(cutout),
    cutoutKind: shape.cutout?.kind ?? null,
    homeButton: placeUnturned(homeButton),
    screenRadius: shape.screenRadius * scale,
    bodyRadius: shape.bodyRadius * scale,
    band: shape.band * scale,
    screenCorners: turnCorners(shape.screenCorners),
    bodyCorners: turnCorners(shape.bodyCorners),
    hinge,
    hingeKind,
    creaseAxis: shape.crease ?? null,
  };
}

// Matches the Mac's HingeBend: both halves tilt towards the viewer around the centre line.
/** The hinge angle each posture preset sets, for a device that reports its posture but not the angle. */
export const POSTURE_ANGLES: Record<'closed' | 'halfOpen' | 'open', number> = { closed: 0, halfOpen: 130, open: 180 };

/** The hinge angle to show: the reported one, else the angle of the reported posture, else undefined. */
export function postureAngle(
  state: { posture: 'closed' | 'halfOpen' | 'open' | 'unknown'; hingeAngle?: number } | null | undefined,
): number | undefined {
  if (!state) return undefined;
  if (state.hingeAngle !== undefined && Number.isFinite(state.hingeAngle)) return state.hingeAngle;
  return state.posture === 'unknown' ? undefined : POSTURE_ANGLES[state.posture];
}

export function hingeBend(
  body: Rect,
  turns: number,
  angle: number | undefined,
  nativeAxis: FoldAxis = 'horizontal',
): HingeBend | null {
  if (angle === undefined || !Number.isFinite(angle) || angle >= 180 || !body.width || !body.height) return null;
  const turned = Math.abs(turns) % 2 === 1;
  const vertical = nativeAxis === 'vertical' ? !turned : turned;
  const across = vertical ? body.width : body.height;
  const halfTurn = (180 - Math.max(20, angle)) * Math.PI / 360;
  const distance = 3.5 * across;
  const depth = Math.sin(halfTurn) / distance;
  return {
    vertical, halfTurn, distance, depth, cosine: Math.cos(halfTurn),
    scale: 1 - across / 2 * depth,
    x: body.x + body.width / 2, y: body.y + body.height / 2,
  };
}

/** Undo the perspective of the visible half before the normal upright-to-native conversion. */
export function unbendPoint(bend: HingeBend | null, x: number, y: number): Point {
  if (!bend) return { x, y };
  const across = (bend.vertical ? x - bend.x : y - bend.y) / bend.scale;
  const along = (bend.vertical ? y - bend.y : x - bend.x) / bend.scale;
  const fraction = bend.cosine + Math.abs(across) * bend.depth;
  const flatAcross = across / fraction;
  const flatAlong = along * (1 - Math.abs(flatAcross) * bend.depth);
  return bend.vertical
    ? { x: bend.x + flatAcross, y: bend.y + flatAlong }
    : { x: bend.x + flatAlong, y: bend.y + flatAcross };
}

/** The CSS transforms corresponding to unbendPoint, starting with the upper or left half. */
export function hingePanels(bend: HingeBend): HingePanelStyle[] {
  const axis = bend.vertical ? 'Y' : 'X';
  const turn = bend.vertical ? bend.halfTurn : -bend.halfTurn;
  const transforms = [turn, -turn].map((radians) =>
    `scale(${bend.scale}) perspective(${bend.distance}px) rotate${axis}(${radians}rad)`);
  const clips = bend.vertical ? ['-28px 50% -28px -28px', '-28px -28px -28px 50%']
    : ['-28px -28px 50% -28px', '50% -28px -28px -28px'];
  return transforms.map((transform, index) => ({ transform, clipPath: `inset(${clips[index]})` }));
}

export function withinScreen(x: number, y: number, screen: Size, corners: readonly number[]): boolean {
  if (x < 0 || y < 0 || x > screen.width || y > screen.height) return false;
  const fromRight = screen.width - x;
  const fromBottom = screen.height - y;
  return [[x, y], [fromRight, y], [fromRight, fromBottom], [x, fromBottom]]
    .every(([dx, dy], index) => {
      const radius = corners[index];
      return dx >= radius || dy >= radius || Math.hypot(radius - dx, radius - dy) <= radius;
    });
}
