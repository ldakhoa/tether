import { isAppleFoldable, shapeForDevice } from '../../../Packages/TetherRemote/Web/src/lib/frame.ts';
import { placeSideButtons, sideButtons } from '../../../Packages/TetherRemote/Web/src/lib/frameButtons.ts';
import { drawFramedScreenshot, framedPicture } from '../../../Packages/TetherRemote/Web/src/lib/framedScreenshot.ts';

function previewPlatform(os: string) {
  switch (os.toLowerCase()) {
    case 'ios': return 'ios';
    case 'ipados': return 'ipadOs';
    case 'watchos': return 'watchOs';
    case 'android': return 'android';
    default: return null;
  }
}

export function gridFrame(name: string, os: string, imageWidth: number, imageHeight: number) {
  const platform = previewPlatform(os);
  if (!platform || imageWidth <= 0 || imageHeight <= 0) return null;
  const device = { platform, modelName: name } as const;

  // Previews arrive upright and may be downscaled. Use a representative point size
  // for the aspect ratio so resolution changes don't turn phones into tablets.
  const turns = imageWidth > imageHeight ? 1 : 0;
  const aspect = Math.max(imageWidth, imageHeight) / Math.min(imageWidth, imageHeight);
  // Duo's inner screen is 951 × 669, its cover 466 × 678.
  const duo = isAppleFoldable(device);
  const width = platform === 'watchOs' ? 208 : duo ? (aspect < 1.44 ? 669 : 466)
    : platform === 'ipadOs' || (platform === 'android' && aspect < 1.65) ? 768 : 402;
  const height = width * aspect;
  const shape = shapeForDevice(device, width, height);
  const picture = framedPicture({ shape, pointWidth: width, pointHeight: height, turns }, imageWidth, imageHeight);
  if (!picture) return null;
  const buttons = placeSideButtons(sideButtons(shape, width, height), shape, width, height, picture.layout);
  const watch = platform === 'watchOs';
  const pad = Math.ceil((watch ? 14 : 6) * picture.layout.scale);
  // Preserve the bitmap's exact pixel dimensions after the point-to-pixel round trip.
  const { screen } = picture.layout;
  screen.width = imageWidth;
  screen.height = imageHeight;
  return { picture, buttons, watch, pad, screen: { ...screen, x: screen.x + pad, y: screen.y + pad } };
}

export function paintGridFrame(ctx: CanvasRenderingContext2D, image: ImageBitmap, name: string, os: string) {
  const frame = gridFrame(name, os, image.width, image.height);
  const canvas = ctx.canvas;
  const width = frame ? frame.picture.width + 2 * frame.pad : image.width;
  const height = frame ? frame.picture.height + 2 * frame.pad : image.height;
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
  }
  ctx.clearRect(0, 0, width, height);
  if (!frame) {
    ctx.drawImage(image, 0, 0);
    return { x: 0, y: 0, width, height };
  }
  const { picture, buttons, watch, pad, screen } = frame;
  ctx.save();
  ctx.translate(pad, pad);
  ctx.fillStyle = '#606067';
  for (const { rect } of buttons) {
    ctx.beginPath();
    ctx.roundRect(rect.x, rect.y, rect.width, rect.height, picture.layout.scale * 2);
    ctx.fill();
  }
  if (watch) {
    const { body, scale } = picture.layout;
    ctx.beginPath();
    ctx.roundRect(body.x + body.width - scale, body.y + body.height * .23, 12 * scale, 38 * scale, 4 * scale);
    ctx.roundRect(body.x + body.width - scale, body.y + body.height * .59, 4 * scale, 54 * scale, 2 * scale);
    ctx.fill();
  }
  drawFramedScreenshot(ctx, image, picture);
  ctx.restore();
  return screen;
}
