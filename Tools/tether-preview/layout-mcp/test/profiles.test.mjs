import assert from 'node:assert/strict';
import test from 'node:test';
import { display } from '../../../../Packages/TetherRemote/Web/src/preview/screen.ts';
import { displayFor } from '../../../../Packages/TetherRemote/Web/src/demo/duoShells.ts';
import { POSTURE_ANGLES } from '../../../../Packages/TetherRemote/Web/src/demo/hinge.ts';
import { viewports } from '../layout.mjs';

test('the tool and the preview agree on every screen size and orientation', () => {
  const duo = viewports({ device: 'iphone-duo' });
  assert.deepEqual(duo.postures, POSTURE_ANGLES);
  const expected = (id, model, inner, rotation) => {
    const { size, orientation } = display(model, inner, rotation);
    return { id, ...size, orientation };
  };
  assert.deepEqual(duo.viewports, [
    expected('duo-inner', 'duo', true, 'portrait'),
    expected('duo-cover', 'duo', false, 'landscapeRight'),
  ]);
  for (const [device, model] of [
    ['iphone', 'phone'],
    ['ipad', 'tablet'],
  ]) {
    assert.deepEqual(viewports({ device }).viewports, [
      expected(device + '-portrait', model, true, 'portrait'),
      expected(device + '-landscape', model, true, 'landscapeRight'),
    ]);
  }
});

test('folding at any whole angle selects the same display as Tether', () => {
  for (const startDisplay of ['inner', 'cover']) {
    for (let angle = 0; angle <= 180; angle++) {
      const expected = displayFor(angle, startDisplay);
      const { steps } = viewports({ device: 'iphone-duo', startDisplay, angles: [angle] });
      assert.deepEqual(steps, [{ angle, display: expected, changed: startDisplay !== expected }]);
    }
  }
});
