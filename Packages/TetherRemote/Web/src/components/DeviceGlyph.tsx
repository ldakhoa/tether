import { DeviceGlyphShape, type DeviceShape } from '../../../../TetherWebShared/DeviceGlyph.tsx';
import { frameFamily, isAndroidFlip } from '../lib/frame.ts';
import type { Device } from '../types.ts';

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

function shape(device: Device | null): DeviceShape {
  if (!device) return 'empty';
  if (isAndroidFlip(device)) return 'flip';
  if (isBookFoldable(device)) return 'foldable';
  if (frameFamily(device) === 'phoneWithHomeButton') return 'home';
  if (isTablet(device)) return 'tablet';
  if (device.platform === 'android') return 'android';
  if (device.platform === 'ios') return 'phone';
  if (device.platform === 'watchOs') return 'watch';
  if (device.platform === 'tvOs') return 'tv';
  return 'headset';
}

export function DeviceGlyph({ device }: { device: Device | null }) {
  return <DeviceGlyphShape kind={shape(device)} />;
}
