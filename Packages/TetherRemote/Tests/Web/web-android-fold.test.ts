import assert from 'node:assert/strict';
import test from 'node:test';

import { androidFoldFrame, androidFoldPose, interpolateFold } from '../../Web/src/lib/androidFold3d.ts';
import { buildScreenGeometry, Foldable3DCanvas, nativeToView3D, viewToNative3D } from '../../Web/src/lib/foldable3d.ts';
import { frameLayout, frameMargin, placeholderLayout, shapeForDevice } from '../../Web/src/lib/frame.ts';

const fold = { platform: 'android' as const, modelName: 'Pixel 9 Pro Fold' };
const stages = [[240, 420], [360, 800], [844, 390], [900, 768], [1280, 720], [720, 1024]];
const density = 390 / 160;

function near(actual: number, expected: number) {
  assert.ok(Math.abs(actual - expected) < 1e-6, `${actual} should equal ${expected}`);
}

function pose(width: number, height: number, angle: number, turns = 0, viewWidth = 900, viewHeight = 768) {
  const shape = shapeForDevice(fold, width / density, height / density, true);
  const layout = frameLayout(shape, width / density, height / density, turns, viewWidth, viewHeight,
    frameMargin(fold, true, true));
  assert.ok(layout);
  return androidFoldPose(shape, layout, angle);
}

test('Pixel display and bezel geometry match the Android Studio skin at native scale', () => {
  const inner = pose(2076, 2152, 180, 0, 2204, 2274);
  const cover = pose(1080, 2424, 0, 0, 1236, 2554);
  for (const [layout, left, top, width, height] of [
    [inner.layout, 62, 62, 2076, 2152],
    [cover.layout, 94, 70, 1080, 2424],
    [placeholderLayout({ ...fold, modelName: 'Pixel 9' }, true, 1198, 2531), 55, 58, 1080, 2424],
  ] as const) {
    assert.ok(layout);
    near(layout.screen.x, left);
    near(layout.screen.y, top);
    near(layout.screen.width, width);
    near(layout.screen.height, height);
  }
  near(cover.layout.screenRadius, 75);
  assert.deepEqual(placeholderLayout(fold, true, 1236, 2554), cover.layout);
  assert.equal(shapeForDevice(fold, 1080, 2424).family, 'androidFoldableCover');
  assert.equal(frameMargin(fold, false, true), 0);
  assert.ok(frameMargin(fold, true, false) > 0);
});

test('flat WebGL displays fit and map taps like the 2D screen at every rotation and viewport', () => {
  for (const [width, height] of [[2076, 2152], [1080, 2424], [1038, 2152]]) {
    for (const [viewWidth, viewHeight] of stages) {
      for (const turns of [0, 1, 2, 3]) {
        const frame = androidFoldFrame(pose(width, height, 180, turns, viewWidth, viewHeight));
        const { body, screen } = frame.layout;
        near(frame.viewWidth, viewWidth);
        near(frame.viewHeight, viewHeight);
        near(Math.max(body.width / viewWidth, body.height / viewHeight), 1);
        near(screen.width / screen.height, turns % 2 ? height / width : width / height);
        assert.equal(frame.activeDisplay, width === 2076 ? 'inner' : 'cover');
        for (const [horizontal, vertical] of [[0.1, 0.15], [0.5, 0.5], [0.85, 0.7]]) {
          const [uprightX, uprightY] = [[horizontal, vertical], [1 - vertical, horizontal],
            [1 - horizontal, 1 - vertical], [vertical, 1 - horizontal]][turns];
          const point = nativeToView3D(frame.screen, horizontal, vertical);
          near(point.x, screen.x + screen.width * uprightX);
          near(point.y, screen.y + screen.height * uprightY);
          const hit = viewToNative3D(frame.screen, point.x, point.y);
          assert.ok(hit);
          near(hit.x, horizontal);
          near(hit.y, vertical);
        }
      }
    }
  }
});

test('the inner hinge bends both panels, while the cover and zero-angle fallback stay flat', () => {
  const cover = pose(1080, 2424, 0);
  const opened = pose(2076, 2152, 180);
  assert.equal(pose(1080, 2424, 90).tilt, 0);
  assert.equal(pose(2076, 2152, 0).tilt, 0);
  assert.equal(interpolateFold(opened, cover, 0.25).activeDisplay, 'inner');
  assert.equal(interpolateFold(opened, cover, 0.75).activeDisplay, 'cover');
  near(interpolateFold(opened, cover, 1).tilt, 0);
  for (const turns of [0, 1, 2, 3]) {
    const { screen, tilt } = androidFoldFrame(pose(2076, 2152, 90, turns));
    near(tilt, Math.PI / 4);
    for (const horizontal of [0.12, 0.49, 0.5, 0.51, 0.89]) {
      const point = nativeToView3D(screen, horizontal, 0.65);
      const hit = viewToNative3D(screen, point.x, point.y);
      assert.ok(hit);
      near(hit.x, horizontal);
      near(hit.y, 0.65);
    }
    const corner = nativeToView3D(screen, 0.001, 0.001);
    assert.equal(viewToNative3D(screen, corner.x, corner.y), undefined);
    const { vertices } = buildScreenGeometry(screen, true);
    assert.ok(vertices[2] < 0 && vertices[3] < 0);
    assert.ok(vertices.at(-2)! > 1 && vertices.at(-1)! > 1);
    const start = (screen.screenRowStart * screen.xs.length + screen.screenColStart) * 4;
    assert.deepEqual([...vertices.slice(start + 2, start + 4)], [0, 0]);
  }
});

test('a quick reversal or resize cannot leave the previous display live or stuck at the wrong size', () => {
  const context = new Proxy({}, { get: () => () => true });
  const canvas = { style: {}, getContext: () => context } as unknown as HTMLCanvasElement;
  const globals = { requestAnimationFrame: globalThis.requestAnimationFrame, cancelAnimationFrame: globalThis.cancelAnimationFrame };
  const pending = new Map<number, FrameRequestCallback>();
  let nextId = 0;
  globalThis.requestAnimationFrame = (callback) => { pending.set(++nextId, callback); return nextId; };
  globalThis.cancelAnimationFrame = (id) => { pending.delete(id); };
  let settled = 0;
  const renderer = new Foldable3DCanvas(canvas, null, null, () => { settled++; });
  try {
    const inner = pose(2076, 2152, 180);
    const cover = pose(1080, 2424, 0);
    renderer.setAndroidPose(inner);
    renderer.setVisible(true);
    renderer.presentVideo(canvas);
    assert.equal(renderer.hasLiveVideo, true);
    renderer.setAndroidPose(cover);
    assert.equal(renderer.hasLiveVideo, false);
    assert.equal(renderer.currentFrame?.activeDisplay, 'inner');
    assert.equal(pending.size, 0);
    renderer.setAndroidPose(pose(2076, 2152, 180, 1, 360, 800));
    near(renderer.currentFrame!.viewWidth, 360);
    renderer.presentVideo(canvas);
    assert.equal(renderer.hasLiveVideo, true);
    renderer.setAndroidPose(cover);
    renderer.presentVideo(canvas);
    assert.equal(pending.size, 1);
    renderer.setAndroidPose(pose(1080, 2424, 0, 0, 320, 700));
    assert.equal(pending.size, 1);
    for (const callback of pending.values()) callback(performance.now() + 500);
    assert.equal(renderer.currentFrame?.activeDisplay, 'cover');
    near(renderer.currentFrame!.viewWidth, 320);
    assert.equal(renderer.hasLiveVideo, true);
    assert.equal(settled, 1);
    renderer.clear();
    assert.equal(renderer.hasFrame, false);
  } finally {
    renderer.destroy();
    Object.assign(globalThis, globals);
  }
});
