import assert from 'node:assert/strict';
import test from 'node:test';

import { TITLE_BAR_FULL_WIDTH, titleBarIsCompact } from '../../Web/src/lib/titleBar.ts';

test('the title bar is compact in a narrow window and whole in a wide one', () => {
  for (const width of [390, 396, 430, TITLE_BAR_FULL_WIDTH - 1]) {
    assert.equal(titleBarIsCompact(width), true, `${width}`);
  }
  for (const width of [TITLE_BAR_FULL_WIDTH, 960, 1440]) {
    assert.equal(titleBarIsCompact(width), false, `${width}`);
  }
});

test('a bar that has not been measured keeps every control', () => {
  assert.equal(titleBarIsCompact(0), false);
});
