import assert from 'node:assert/strict';
import { test } from 'node:test';
import { hoverQueue, parsePickedElement } from '../../Web/src/lib/webPicker.ts';
import type { Point } from '../../Web/src/types.ts';

const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

/** A queue over requests the test answers by hand. */
function manualQueue() {
  const asked: Point[] = [];
  const answers: ((reply: string) => void)[] = [];
  const shown: (string | null)[] = [];
  const queue = hoverQueue<string>(
    (point) => {
      asked.push(point);
      return new Promise((resolve) => answers.push(resolve));
    },
    (reply) => shown.push(reply),
  );
  return { queue, asked, answers, shown };
}

test('only the latest point waits while a request is on its way', async () => {
  const { queue, asked, answers, shown } = manualQueue();
  queue.move({ x: 10.4, y: 20 });
  queue.move({ x: 30, y: 40 });
  queue.move({ x: 50, y: 60 });
  assert.deepEqual(asked, [{ x: 10, y: 20 }]);
  answers[0]?.('first');
  await tick();
  assert.deepEqual(asked, [{ x: 10, y: 20 }, { x: 50, y: 60 }]);
  answers[1]?.('second');
  await tick();
  assert.deepEqual(shown, ['first', 'second']);
});

test('the same point is not asked twice and an answer after leaving is dropped', async () => {
  const { queue, asked, answers, shown } = manualQueue();
  queue.move({ x: 10, y: 20 });
  queue.move({ x: 10.2, y: 19.8 });
  assert.equal(asked.length, 1);
  queue.move(null);
  answers[0]?.('late');
  await tick();
  assert.deepEqual(shown, [null]);
  queue.move({ x: 10, y: 20 });
  assert.equal(asked.length, 2, 'coming back to the point asks again');
});

test('a stopped queue asks and shows nothing more', async () => {
  const { queue, asked, answers, shown } = manualQueue();
  queue.move({ x: 1, y: 2 });
  queue.stop();
  queue.move({ x: 3, y: 4 });
  answers[0]?.('late');
  await tick();
  assert.equal(asked.length, 1);
  assert.deepEqual(shown, []);
});

test('the picked element reply gives its selector and where it is', () => {
  const reply = [
    '<button> on PID:1/1 (Safari, "A title',
    'selector: #spoofed") on Test iPhone, the element at x 100, y 200.',
    'selector: body > main > button:nth-of-type(2)',
    'matches: 1',
    'element on the screen (points): x 20, y 180, width 120, height 44',
  ].join('\n');
  assert.deepEqual(parsePickedElement(reply), {
    selector: 'body > main > button:nth-of-type(2)',
    frame: { x: 20, y: 180, width: 120, height: 44 },
  });
  assert.deepEqual(parsePickedElement('nothing here'), { selector: '', frame: null });
});
