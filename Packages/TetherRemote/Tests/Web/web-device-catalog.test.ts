// Each iPhone and iPad drawn as its own model, as the Mac window draws it: the catalogue the page
// shares with the app (`DeviceCatalog.generated.swift`), how a device finds its entry, the body
// and buttons scaled to the screen shown, and the metal in the model's colour.
//
//   /opt/homebrew/bin/node --test Packages/TetherRemote/Tests/Web/web-device-catalog.test.ts

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { DEVICE_CATALOG } from '../../Web/src/lib/deviceCatalog.generated.ts';
import {
  catalogEntry,
  catalogMetal,
  catalogShape,
  deviceMetalProperties,
  frameLayout,
  metalGradient,
  metalProperties,
  normalizeModelName,
  shapeForDevice,
} from '../../Web/src/lib/frame.ts';
import { placeSideButtons, sideButtons } from '../../Web/src/lib/frameButtons.ts';
import { framedPicture } from '../../Web/src/lib/framedScreenshot.ts';

const swift = readFileSync(
  new URL('../../../../App/Sources/DeviceFrame/DeviceCatalog.generated.swift', import.meta.url),
  'utf8',
);

const phone = (modelName: string, extra: Record<string, string> = {}) =>
  ({ platform: 'ios' as const, name: 'Test iPhone', modelName, ...extra });

test('the page has the same models as the Mac app', () => {
  const swiftIds = [...swift.matchAll(/primaryIdentifier: "([^"]+)"/g)].map((match) => match[1]);
  assert.ok(swiftIds.length > 60, `the catalogue lists the models (${swiftIds.length})`);
  assert.deepEqual(DEVICE_CATALOG.map((entry) => entry.id), swiftIds);
  for (const entry of DEVICE_CATALOG) {
    assert.ok(entry.pixelWidth > 0 && entry.pixelHeight > entry.pixelWidth, `${entry.name} is upright`);
    assert.ok(entry.bodyRadius >= entry.screenRadius, `${entry.name}'s body is rounder than its screen`);
    assert.ok(entry.insets.every((inset) => inset > 0), `${entry.name} has a bezel on every side`);
    assert.match(entry.defaultMetal, /^#[0-9a-f]{6}$/);
  }
});

test('a device finds its model by identifier, model name or name, and the foldable and Android do not', () => {
  assert.equal(catalogEntry(phone('iPhone 17 Pro Max'))?.id, 'iPhone18,2');
  assert.equal(catalogEntry(phone('Unknown', { modelIdentifier: 'iPhone18,2' }))?.id, 'iPhone18,2');
  assert.equal(catalogEntry({ platform: 'ios', name: 'iPhone  17 PRO max' })?.id, 'iPhone18,2');
  assert.equal(normalizeModelName('  iPhone\t17  Pro '), 'iphone 17 pro');
  assert.equal(catalogEntry({ platform: 'ipadOs', name: 'Test iPad', modelName: 'iPad Pro 13-inch (M5)' })?.platform, 'ipadOs');
  assert.equal(catalogEntry(phone('iPhone Duo')), null);
  assert.equal(catalogEntry({ platform: 'android', name: 'Pixel 9', modelName: 'iPhone 17 Pro' }), null);
  assert.equal(catalogEntry(phone('Some future phone')), null);
  // A model the catalogue does not know keeps its family's drawing.
  assert.equal(shapeForDevice(phone('Some future phone'), 402, 874).buttons, undefined);
});

test('a model is drawn with its own measurements, scaled to the screen shown', () => {
  const native = shapeForDevice(phone('iPhone 17 Pro Max'), 440, 956);
  assert.equal(native.family, 'phoneWithIsland');
  assert.deepEqual(native.insets, { top: 15.3, right: 15.3, bottom: 15.3, left: 15.3 });
  assert.equal(native.screenRadius, 62);
  assert.equal(native.bodyRadius, 77.3);
  assert.deepEqual(native.cutout, { kind: 'island', width: 125, height: 36.7, top: 14 });

  // The Dynamic Island of iPhone 18 Pro is narrower than that of the models before it.
  for (const [model, width, height] of [['iPhone 18 Pro', 402, 874], ['iPhone 18 Pro Max', 440, 956]] as const) {
    assert.deepEqual(shapeForDevice(phone(model), width, height).cutout, { kind: 'island', width: 94.7, height: 36.7, top: 14 });
  }

  // Half the size (a smaller stream): everything halves, so the drawing keeps its shape.
  const half = shapeForDevice(phone('iPhone 17 Pro Max'), 220, 478);
  assert.ok(Math.abs(half.insets.left - 15.3 / 2) < 1e-9);
  assert.ok(Math.abs(half.bodyRadius - 77.3 / 2) < 1e-9);
  assert.ok(Math.abs((half.buttons?.[3].center ?? 0) - 340.8 / 2) < 1e-9);

  // A foldable's posture keeps the family drawing even for a named model.
  assert.equal(shapeForDevice(phone('iPhone 17 Pro Max'), 440, 956, true).buttons, undefined);
});

test('Home-button and notch models keep their home button and notch', () => {
  const se = DEVICE_CATALOG.find((entry) => entry.family === 'phoneWithHomeButton');
  assert.ok(se);
  const shape = catalogShape(se, se.pixelWidth / se.scale, se.pixelHeight / se.scale);
  assert.ok((shape.homeButton ?? 0) > 0);
  assert.equal(shape.cutout, null);
  const layout = frameLayout(shape, se.pixelWidth / se.scale, se.pixelHeight / se.scale, 0, 800, 1000);
  assert.ok(layout?.homeButton);

  const notched = DEVICE_CATALOG.find((entry) => entry.cutout?.kind === 'notch');
  assert.ok(notched);
  const notch = catalogShape(notched, notched.pixelWidth / notched.scale, notched.pixelHeight / notched.scale).cutout;
  assert.equal(notch?.kind, 'notch');
  assert.equal(notch?.top, 0);
});

test('the side buttons are the model’s own, and turn with the device', () => {
  const shape = shapeForDevice(phone('iPhone 17 Pro Max'), 440, 956);
  const specs = sideButtons(shape, 440, 956);
  assert.deepEqual(specs.map((button) => `${button.edge}:${button.control}`),
    ['left:mute', 'left:volumeUp', 'left:volumeDown', 'right:lock']);
  assert.ok(specs.find((button) => button.control === 'lock')?.holds);

  const layout = frameLayout(shape, 440, 956, 1, 1200, 800);
  assert.ok(layout);
  const placed = placeSideButtons(specs, shape, 440, 956, layout);
  assert.equal(placed.find((button) => button.control === 'lock')?.edge, 'bottom');

  const ipad = shapeForDevice({ platform: 'ipadOs', name: 'Test iPad', modelName: 'iPad Pro 13-inch (M5)' }, 1032, 1376);
  assert.ok(sideButtons(ipad, 1032, 1376).some((button) => button.edge === 'top' && button.control === 'lock'));
});

test('the metal takes the device’s colour, a hex colour, or the model’s default', () => {
  const entry = catalogEntry(phone('iPhone 17 Pro Max'));
  assert.ok(entry);
  assert.equal(catalogMetal(entry, '8'), '#e8844d');
  assert.equal(catalogMetal(entry, ' #336699 '), '#336699');
  assert.equal(catalogMetal(entry, '999'), entry.defaultMetal);
  assert.equal(catalogMetal(entry, null), entry.defaultMetal);
  assert.equal(shapeForDevice(phone('iPhone 17 Pro Max', { enclosureColor: '9' }), 440, 956).metal, '#4a5167');
});

test('the gradient keeps the body’s outline visible in either appearance', () => {
  const luminance = (hex: string) => {
    const [r, g, b] = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16) / 255);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const black = metalGradient('#0a0b0d', true);
  assert.ok(luminance(black.top) > 0.2, `a black finish is lifted on a dark page (${black.top})`);
  const white = metalGradient('#f5f5f0', false);
  assert.ok(luminance(white.top) < 0.95, `a white finish is held down on a light page (${white.top})`);
  const grey = metalGradient('#808080', false);
  assert.ok(luminance(grey.top) > luminance(grey.bottom), 'lit from the top');

  const properties = metalProperties({ metal: '#e8844d' });
  assert.match(properties['--frame-metal-top'], /^light-dark\(#[0-9a-f]{6}, #[0-9a-f]{6}\)$/);
  assert.match(properties['--frame-metal-bottom'], /^light-dark\(#[0-9a-f]{6}, #[0-9a-f]{6}\)$/);
  assert.deepEqual(metalProperties({}), {});
  assert.deepEqual(deviceMetalProperties({ platform: 'android', name: 'Pixel 9' }), {});
  assert.ok(deviceMetalProperties(phone('iPhone 17 Pro Max'))['--frame-metal-top']);
});

test('a framed screenshot carries the model’s metal', () => {
  const shape = shapeForDevice(phone('iPhone 17 Pro Max', { enclosureColor: '8' }), 440, 956);
  const picture = framedPicture({ shape, pointWidth: 440, pointHeight: 956, turns: 0 }, 1320, 2868);
  assert.equal(picture?.metal, '#e8844d');
});
