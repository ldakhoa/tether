import assert from 'node:assert/strict';
import { test } from 'node:test';
import { rereadTree, sameElements, screenChanged } from '../../Web/src/lib/screenCheck.ts';

const frame = (y: number) => ({ x: 20, y, width: 200, height: 40 });

function screen(labels: string[], size = { width: 402, height: 874 }) {
  const children = labels.map((label, index) => ({
    path: `0.${index}`, role: 'button', label, frame: frame(100 + index * 50), children: [],
  }));
  return { screen: size, omitted: 0, root: { path: '0', role: 'application', frame: { x: 0, y: 0, ...size }, children } };
}

test('the same screen stays the same when values move on and frames drift a point', () => {
  const then = screen(['Search', 'Directions', 'Saved']);
  const now = screen(['Search', 'Directions', 'Saved']);
  now.root.children[0].frame = { ...frame(101) };
  (now.root.children[1] as any).value = '12:00';
  assert.equal(screenChanged(then, now, [frame(100)]), false);
});

test('another screen is told apart', () => {
  const then = screen(['Search', 'Directions', 'Saved']);
  assert.equal(screenChanged(then, screen(['Allow Once', 'Don’t Allow']), [frame(100)]), true);
  assert.equal(screenChanged(then, screen(['Search', 'Directions', 'Saved'], { width: 874, height: 402 }), []), true);
});

test('losing what is outlined counts, even when the rest of the screen stays', () => {
  const then = screen(['Search', 'Directions', 'Saved', 'Recent', 'More']);
  const now = screen(['Cancel', 'Directions', 'Saved', 'Recent', 'More']);
  assert.equal(screenChanged(then, now, [frame(100)]), true);
  assert.equal(screenChanged(then, now, [frame(100), frame(150)]), false);
  // Outlines taken at another text size have no element here to lose.
  assert.equal(screenChanged(then, now, [frame(700)]), false);
});

test('the Elements tab keeps its tree and selection while the screen stays the same', () => {
  const then = screen(['Search', 'Directions', 'Saved']);
  const now = screen(['Search', 'Directions', 'Saved']);
  (now.root.children[1] as any).value = '12:00';
  assert.equal(sameElements(then, now), true);
  assert.equal(rereadTree(then, now, '0.1'), null);
});

test('the Elements tab drops an outline whose element went with the screen', () => {
  const then = screen(['General', 'Accessibility', 'Privacy']);
  const now = screen(['Wi-Fi', 'Bluetooth']);
  assert.deepEqual(rereadTree(then, now, '0.1'), { tree: now, selectedPath: null });
});

test('the Elements tab takes the new read when something covers the list, keeping a selection still there', () => {
  // Suggestions under a search field come in front of the rows they cover: the new read has them.
  const then = screen(['Search', 'General', 'Accessibility']);
  const now = screen(['Search', 'General', 'Accessibility', 'Suggestion']);
  const reread = rereadTree(then, now, '0.0');
  assert.equal(reread?.tree, now);
  assert.equal(reread?.selectedPath, '0.0');
  assert.equal(rereadTree(then, now, null)?.selectedPath, null);
});
