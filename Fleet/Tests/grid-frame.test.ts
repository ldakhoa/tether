import assert from 'node:assert/strict';
import test from 'node:test';
import { gridFrame } from '../Web/src/gridFrame.ts';

test('Live Grid keeps the screen inside the frame at different stream resolutions', () => {
  for (const scale of [0.5, 1, 2, 3]) {
    for (const [model, platform, cutout] of [
      ['iPhone 16', 'iOS', 'island'], ['Pixel 10', 'Android', 'punch-hole'],
    ]) {
      const width = 400 * scale, height = 870 * scale;
      const { screen, picture, pad, buttons } = gridFrame(model, platform, width, height)!;
      assert.equal(picture.layout.cutoutKind, cutout);
      assert.ok(buttons.length > 0);
      assert.equal(screen.width, width);
      assert.equal(screen.height, height);
      assert.ok(screen.x > pad && screen.y > pad);
      assert.ok(screen.x + width < picture.width + pad);
      assert.ok(screen.y + height < picture.height + pad);
    }
  }
});

test('Duo uses a vertical hinge when opened in landscape and a spine when closed', () => {
  const inner = gridFrame('iPhone Duo', 'ios', 951, 669)!;
  const hinge = inner.picture.layout.hinge!;
  assert.ok(hinge.width < hinge.height);
  assert.equal(inner.picture.layout.hingeKind, 'crease');
  assert.equal(inner.screen.width, 951);
  assert.equal(inner.screen.height, 669);
  assert.equal(gridFrame('iPhone Duo', 'iOS', 466, 678)!.picture.layout.hingeKind, 'spine');
});

test('Watch and tablet previews use their own frames and unsupported platforms stay unframed', () => {
  assert.ok(gridFrame('Apple Watch', 'watchOS', 416, 496)!.watch);
  assert.equal(gridFrame('iPad', 'iPadOS', 820, 1180)!.picture.layout.cutout, null);
  assert.equal(gridFrame('TV', 'tvOS', 1280, 720), null);
  assert.equal(gridFrame('Pixel', 'android', 0, 1), null);
});
