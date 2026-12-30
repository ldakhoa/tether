import assert from 'node:assert/strict';
import test from 'node:test';
import { displaySearch } from '../../../Packages/TetherRemote/Web/src/preview/preview.ts';
import { choose, fitScale, isBare, readLayout, screenSize, toggleFold, writeLayout } from './viewer.js';

test('a layout survives the reload that Tether performs', () => {
  for (const layout of [
    { device: 'phone', landscape: false, folded: false },
    { device: 'tablet', landscape: true, folded: false },
    { device: 'foldable', landscape: true, folded: true },
  ]) assert.deepEqual(readLayout(displaySearch(writeLayout(layout))), layout);
  assert.equal(readLayout('?device=toaster').device, 'phone');
});

test('rotation and folding change the size of the screen', () => {
  assert.deepEqual(screenSize(readLayout('?orientation=landscapeLeft')), { width: 874, height: 402 });
  assert.deepEqual(screenSize(readLayout('?device=foldable&orientation=landscapeLeft&fold=open')),
    { width: 951, height: 669 });
  assert.deepEqual(screenSize(readLayout('?device=foldable&orientation=portrait&fold=folded')),
    { width: 466, height: 678 });
});

test('the foldable uses the layouts that Tether starts and names', () => {
  const open = choose('foldable');
  assert.equal(writeLayout(open), '?device=foldable&orientation=landscapeLeft&fold=open');
  assert.equal(writeLayout(toggleFold(open)), '?device=foldable&orientation=portrait&fold=folded');
  assert.deepEqual(toggleFold(toggleFold(open)), open);
  assert.equal(writeLayout(choose('tablet')), '?device=tablet&orientation=portrait');
});

test('a phone gets the whole page unless a device was chosen', () => {
  assert.equal(writeLayout(readLayout('', 390)), '?device=window');
  assert.equal(readLayout('', 1200).device, 'phone');
  assert.equal(readLayout('?device=foldable', 390).device, 'foldable');
  assert.equal(readLayout(displaySearch('?device=window'), 1200).device, 'window');
});

test('only a page that Tether draws the device around is bare', () => {
  assert.equal(isBare('?bare'), true);
  assert.equal(isBare(displaySearch('?device=phone&bare=1')), false);
});

test('a device fits its space without growing past its real size', () => {
  assert.equal(fitScale({ width: 400, height: 800 }, { width: 2000, height: 2000 }), 1);
  assert.equal(fitScale({ width: 400, height: 800 }, { width: 400, height: 400 }), 0.5);
});
