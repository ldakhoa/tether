// The drawn device body and its shadow stay on a layer of their own. Safari paints a rounded
// shadow wrongly when it repaints only a part of it, so a body that shared a layer with the video
// showed grey square corners past its rounded ones once the picture moved.
//
//   /opt/homebrew/bin/node --test Packages/TetherRemote/Tests/Web/web-device-body.test.ts

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const css = readFileSync(new URL('../../Web/src/style.css', import.meta.url), 'utf8')
  .replaceAll(/\/\*[\s\S]*?\*\//g, '');

test('the device body keeps its shadow out of the video’s repaints', () => {
  const rule = css.match(/\n\s*\.device-body\s*\{([^}]*)\}/)?.[1];
  assert.ok(rule, 'style.css has a .device-body rule');
  assert.match(rule, /box-shadow:/);
  assert.match(rule, /will-change:\s*transform;/);
});
