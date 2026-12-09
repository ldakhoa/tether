// The device glyph inside a sidebar row's round tile, in a 36 × 36 box: phones, tablets,
// foldables (asymmetric hinge/outer corners like Mac's DeviceSidebar), watches, TVs and headsets.

import { frameFamily, isAndroidFlip } from '../lib/frame.ts';
import type { Device } from '../types.ts';

function ScreenRects({ x, y, width, height, radius }: {
  x: number; y: number; width: number; height: number; radius: number;
}) {
  return (
    <>
      <rect x={x} y={y} width={width} height={height} rx={radius} className="glyph-screen" />
      <rect x={x} y={y} width={width} height={height} rx={radius} className="glyph-light" />
      <rect
        x={x + 0.5}
        y={y + 0.5}
        width={width - 1}
        height={height - 1}
        rx={Math.max(0, radius - 0.5)}
        className="glyph-outline"
      />
    </>
  );
}

/** Asymmetric rounded rectangle matching Mac's foldable silhouette (tight hinge left, rounded right). */
function unevenRectPath(x: number, y: number, w: number, h: number, rLeft: number, rRight: number): string {
  const x2 = x + w;
  const y2 = y + h;
  return [
    `M ${x + rLeft} ${y}`,
    `H ${x2 - rRight}`,
    `A ${rRight} ${rRight} 0 0 1 ${x2} ${y + rRight}`,
    `V ${y2 - rRight}`,
    `A ${rRight} ${rRight} 0 0 1 ${x2 - rRight} ${y2}`,
    `H ${x + rLeft}`,
    `A ${rLeft} ${rLeft} 0 0 1 ${x} ${y2 - rLeft}`,
    `V ${y + rLeft}`,
    `A ${rLeft} ${rLeft} 0 0 1 ${x + rLeft} ${y}`,
    'Z',
  ].join(' ');
}

/** Asymmetric rounded rectangle matching Mac's clamshell flip silhouette (tight top hinge, rounded bottom). */
function flipRectPath(x: number, y: number, w: number, h: number, rTop: number, rBottom: number): string {
  const x2 = x + w;
  const y2 = y + h;
  return [
    `M ${x + rTop} ${y}`,
    `H ${x2 - rTop}`,
    `A ${rTop} ${rTop} 0 0 1 ${x2} ${y + rTop}`,
    `V ${y2 - rBottom}`,
    `A ${rBottom} ${rBottom} 0 0 1 ${x2 - rBottom} ${y2}`,
    `H ${x + rBottom}`,
    `A ${rBottom} ${rBottom} 0 0 1 ${x} ${y2 - rBottom}`,
    `V ${y + rTop}`,
    `A ${rTop} ${rTop} 0 0 1 ${x + rTop} ${y}`,
    'Z',
  ].join(' ');
}

function isBookFoldable(device: Device): boolean {
  const family = frameFamily(device);
  if (
    family === 'foldableCover'
    || family === 'foldableInner'
    || family === 'androidFoldableCover'
    || family === 'androidFoldableInner'
  ) {
    return true;
  }
  const label = `${device.modelName ?? ''} ${device.name}`;
  return /\b(fold|duo)\b/i.test(label) && !isAndroidFlip(device);
}

function isTablet(device: Device): boolean {
  const family = frameFamily(device);
  return family === 'tablet' || family === 'tabletWithHomeButton' || family === 'androidTablet';
}

export function DeviceGlyph({ device }: { device: Device | null }) {
  const family = device ? frameFamily(device) : null;
  const platform = device?.platform;

  let content;
  if (!device) {
    // A cable's connector, for the row that says no device is connected.
    content = (
      <>
        <rect x={15} y={9} width={6} height={10} rx={1.5} className="glyph-mark" />
        <path d="M18 19v8" className="glyph-line" />
      </>
    );
  } else if (isAndroidFlip(device)) {
    // Clamshell flip phone (Galaxy Z Flip / Razr / 6.7" Flip): compact cover with top hinge.
    const fillPath = flipRectPath(10, 10, 16, 16, 1.75, 4.5);
    const strokePath = flipRectPath(10.5, 10.5, 15, 15, 1.35, 4);
    content = (
      <>
        <path d={fillPath} className="glyph-screen" />
        <path d={fillPath} className="glyph-light" />
        <path d={strokePath} className="glyph-outline" />
        <circle cx={14.5} cy={14} r={1.1} className="glyph-mark" />
        <circle cx={18} cy={14} r={1.1} className="glyph-mark" />
      </>
    );
  } else if (isBookFoldable(device)) {
    // Folding phone (iPhone Duo / Pixel Fold): square-ish hinge on left, rounded outer edge right.
    const fillPath = unevenRectPath(10, 7, 16, 22, 1.5, 4.75);
    const strokePath = unevenRectPath(10.5, 7.5, 15, 21, 1.1, 4.25);
    content = (
      <>
        <path d={fillPath} className="glyph-screen" />
        <path d={fillPath} className="glyph-light" />
        <path d={strokePath} className="glyph-outline" />
        <circle cx={21.75} cy={10.75} r={1.1} className="glyph-mark" />
        <rect x={15.5} y={25.5} width={5} height={1.25} rx={0.625} className="glyph-mark" />
      </>
    );
  } else if (family === 'phoneWithHomeButton') {
    content = (
      <>
        <ScreenRects x={11.75} y={7} width={12.5} height={22} radius={2.5} />
        <path d="M12.25 10.25h11.5M12.25 25.75h11.5" className="glyph-line" />
        <circle cx={18} cy={27.4} r={0.9} className="glyph-mark" />
      </>
    );
  } else if (isTablet(device)) {
    content = (
      <>
        <ScreenRects x={10} y={7} width={16} height={22} radius={2.75} />
        <rect x={15} y={25.5} width={6} height={1.25} rx={0.625} className="glyph-mark" />
      </>
    );
  } else if (platform === 'android') {
    // Modern Android phone: clean silhouette with centered circular punch-hole camera.
    content = (
      <>
        <ScreenRects x={12} y={7} width={12} height={22} radius={2.75} />
        <circle cx={18} cy={9.6} r={0.95} className="glyph-mark" />
        <rect x={15.5} y={25.5} width={5} height={1.25} rx={0.625} className="glyph-mark" />
      </>
    );
  } else if (platform === 'ios') {
    content = (
      <>
        <ScreenRects x={12} y={7} width={12} height={22} radius={3.25} />
        <rect x={16.25} y={9.25} width={3.5} height={1.25} rx={0.625} className="glyph-mark" />
        <rect x={15.5} y={25.5} width={5} height={1.25} rx={0.625} className="glyph-mark" />
      </>
    );
  } else if (platform === 'watchOs') {
    content = (
      <>
        <path d="M14.5 11.5V8.5h7v3M14.5 24.5v3h7v-3" className="glyph-line" />
        <ScreenRects x={12.5} y={11.5} width={11} height={13} radius={3.5} />
      </>
    );
  } else if (platform === 'tvOs') {
    content = (
      <>
        <ScreenRects x={8} y={10} width={20} height={13.5} radius={1.75} />
        <path d="M14 27h8" className="glyph-line" />
      </>
    );
  } else {
    // visionOS and anything else: a headset's visor.
    content = (
      <path
        d="M8.5 16.5c0-2 1.5-3.5 3.5-3.5h12c2 0 3.5 1.5 3.5 3.5v1c0 2.5-2 4.5-4.5 4.5-1.6 0-2.4-1.5-5-1.5s-3.4 1.5-5 1.5c-2.5 0-4.5-2-4.5-4.5z"
        className="glyph-line"
      />
    );
  }

  return (
    <svg viewBox="0 0 36 36" aria-hidden="true" className="device-glyph">
      {content}
    </svg>
  );
}
