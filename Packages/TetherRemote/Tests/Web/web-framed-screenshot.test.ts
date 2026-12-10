// Checks Screenshot with Frame (Web/src/lib/framedScreenshot.ts) under Node, without a browser or
// a host: where the screenshot and the device go in the picture, and what is drawn. Run from the
// repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-framed-screenshot.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import { shapeForDevice } from '../../Web/src/lib/frame.ts';
import * as framed from '../../Web/src/lib/framedScreenshot.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

// MARK: Screenshot with Frame

/** Records the drawing so the checks can see where things went. */
function recorder() {
  const calls: Array<{ name: string; args: unknown[]; fill?: unknown }> = [];
  const context: framed.FrameContext & { calls: typeof calls } = {
    calls,
    fillStyle: '',
    strokeStyle: '',
    lineWidth: 1,
    save: () => calls.push({ name: 'save', args: [] }),
    restore: () => calls.push({ name: 'restore', args: [] }),
    translate: (...args) => calls.push({ name: 'translate', args }),
    rotate: (...args) => calls.push({ name: 'rotate', args }),
    beginPath: () => {},
    roundRect: (...args) => calls.push({ name: 'roundRect', args }),
    ellipse: (...args) => calls.push({ name: 'ellipse', args }),
    fill: () => calls.push({ name: 'fill', args: [], fill: context.fillStyle }),
    stroke: () => calls.push({ name: 'stroke', args: [] }),
    clip: () => calls.push({ name: 'clip', args: [] }),
    fillRect: (...args) => calls.push({ name: 'fillRect', args, fill: context.fillStyle }),
    drawImage: (...args) => calls.push({ name: 'drawImage', args: args.slice(1) }),
    createLinearGradient: () => ({ addColorStop: () => {} }) as unknown as CanvasGradient,
  };
  return context;
}

const phone = { name: 'Test iPhone', model: 'iPhone 17 Pro', platform: 'ios', kind: 'simulator' };

check('a framed screenshot keeps the screenshot at its own pixel size, inside the body', () => {
  const shape = shapeForDevice(phone as never, 402, 874, false);
  const picture = framed.framedPicture({ shape, pointWidth: 402, pointHeight: 874, turns: 0 }, 1206, 2622);
  assert.ok(picture);
  const { layout } = picture;
  assert.equal(layout.scale, 3);
  assert.ok(Math.abs(layout.screen.width - 1206) < 0.5 && Math.abs(layout.screen.height - 2622) < 0.5);
  assert.ok(Math.abs(layout.body.x) < 0.5 && Math.abs(layout.body.y) < 0.5);
  assert.ok(picture.width > 1206 && picture.height > 2622);
  assert.ok(layout.screen.x > 0 && layout.screen.x + layout.screen.width < picture.width);

  const context = recorder();
  framed.drawFramedScreenshot(context, {} as CanvasImageSource, picture);
  const image = context.calls.find((call) => call.name === 'drawImage');
  assert.deepEqual(image?.args, [layout.screen.x, layout.screen.y, layout.screen.width, layout.screen.height]);
  // The screen is clipped to its corners, and nothing is drawn outside the body (no shadow, no background).
  assert.ok(context.calls.some((call) => call.name === 'clip'));
  // (The cutout is drawn around its own centre, after a translate, so only what comes before counts.)
  const placed = context.calls.slice(0, context.calls.findIndex((call) => call.name === 'translate') >>> 0);
  assert.ok(placed.some((call) => call.name === 'roundRect'));
  for (const call of placed.filter((entry) => entry.name === 'roundRect' || entry.name === 'fillRect')) {
    const [x, y, width, height] = call.args as number[];
    assert.ok(x >= -0.5 && y >= -0.5 && x + width <= picture.width + 0.5 && y + height <= picture.height + 0.5, call.name);
  }
});

check('a turned screenshot gets a turned frame', () => {
  const shape = shapeForDevice(phone as never, 402, 874, false);
  const upright = framed.framedPicture({ shape, pointWidth: 402, pointHeight: 874, turns: 0 }, 1206, 2622)!;
  const turned = framed.framedPicture({ shape, pointWidth: 402, pointHeight: 874, turns: 1 }, 2622, 1206);
  assert.ok(turned);
  assert.equal(turned.width, upright.height);
  assert.equal(turned.height, upright.width);
  assert.ok(Math.abs(turned.layout.screen.width - 2622) < 0.5);
  const context = recorder();
  framed.drawFramedScreenshot(context, {} as CanvasImageSource, turned);
  if (turned.layout.cutout) assert.ok(context.calls.some((call) => call.name === 'rotate'));
});

check('a screenshot that does not fit the display is saved without a frame', () => {
  const shape = shapeForDevice(phone as never, 402, 874, false);
  assert.equal(framed.framedPicture({ shape, pointWidth: 402, pointHeight: 874, turns: 0 }, 2622, 1206), null);
  assert.equal(framed.framedPicture({ shape, pointWidth: 0, pointHeight: 874, turns: 0 }, 1206, 2622), null);
  assert.equal(framed.framedPicture({ shape, pointWidth: 402, pointHeight: 874, turns: 0 }, 0, 0), null);
});

let failures = 0;
for (const { name, body: run } of checks) {
  try {
    await run();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.log(`FAIL ${name}\n     ${(error as Error).stack?.split('\n').join('\n     ')}`);
  }
}
console.log(`${checks.length - failures} of ${checks.length} checks passed`);
process.exit(failures ? 1 : 0);
