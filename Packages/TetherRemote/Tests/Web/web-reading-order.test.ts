// Checks the browser's screen-reader navigator (Web/src/lib/readingOrder.ts) under Node: reading
// `describe_ui` with `reading_order`, and moving through the stops as the Mac's
// AccessibilityModel does.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keptIndex, movedIndex, parseReadingOrder, readingKey } from '../../Web/src/lib/readingOrder.ts';

const reply = (text: string, extra = {}) => ({ type: 'tool', text, images: [], isError: false, truncated: false, ...extra }) as any;

const stop = (label: string, y: number, heading = false) => ({
  announcement: heading ? `${label}, Heading` : `${label}, Button`,
  label, traits: [heading ? 'Heading' : 'Button'], heading,
  frame: { x: 16, y, width: 370, height: 40 }, activation_point: { x: 201, y: y + 20 },
});

const ORDER = {
  screen: { width: 402, height: 874 },
  reader: 'VoiceOver',
  omitted: 0,
  stops: [stop('Back', 60), stop('Settings', 120, true), stop('General', 200), stop('Privacy', 300, true), stop('Reset', 400)],
};

test('the reading order is read with what each stop says and where it is', () => {
  const order = parseReadingOrder(reply(JSON.stringify(ORDER)));
  assert.equal(order.reader, 'VoiceOver');
  assert.equal(order.stops.length, 5);
  assert.deepEqual(order.stops[2], {
    announcement: 'General, Button', label: 'General', value: null, traits: ['Button'], hint: null, heading: false,
    frame: { x: 16, y: 200, width: 370, height: 40 }, activationPoint: { x: 201, y: 220 },
  });
  assert.throws(() => parseReadingOrder(reply('{"root":{}}')), /cannot read/);
  assert.throws(() => parseReadingOrder(reply('The device is not booted.', { isError: true })), /not booted/);
});

test('stepping stops at the ends and jumps between headings, as on the Mac', () => {
  const { stops } = parseReadingOrder(reply(JSON.stringify(ORDER)));
  assert.equal(movedIndex(stops, 0, 'previous'), 0);
  assert.equal(movedIndex(stops, 0, 'next'), 1);
  assert.equal(movedIndex(stops, 4, 'next'), 4);
  assert.equal(movedIndex(stops, null, 'next'), 0);
  assert.equal(movedIndex(stops, null, 'previous'), 4);
  assert.equal(movedIndex(stops, 2, 'first'), 0);
  assert.equal(movedIndex(stops, 2, 'last'), 4);
  assert.equal(movedIndex(stops, 1, 'nextHeading'), 3);
  assert.equal(movedIndex(stops, 3, 'nextHeading'), 3, 'no heading after the last one');
  assert.equal(movedIndex(stops, 3, 'previousHeading'), 1);
  assert.equal(movedIndex(stops, 1, 'previousHeading'), 1);
  assert.equal(movedIndex(stops, null, 'previousHeading'), 3);
  assert.equal(movedIndex([], null, 'next'), null);
});

test('reading again stays on the same element, else starts over', () => {
  const { stops } = parseReadingOrder(reply(JSON.stringify(ORDER)));
  assert.deepEqual(keptIndex(stops.slice(1), stops[2]), { index: 1, same: true });
  assert.deepEqual(keptIndex(stops.slice(3), stops[2]), { index: 0, same: false });
  assert.deepEqual(keptIndex(stops, null), { index: 0, same: false });
  assert.deepEqual(keptIndex([], stops[0]), { index: null, same: false });
});

test('the keys are the Mac tab’s, and chords are left alone', () => {
  const keys = ['ArrowRight', 'ArrowLeft', 'ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter', ' ', 'r', 'a', 'Tab'];
  assert.deepEqual(keys.map((key) => readingKey({ key })), [
    'next', 'previous', 'nextHeading', 'previousHeading', 'first', 'last', 'activate', 'activate', 'refresh', null, null,
  ]);
  assert.equal(readingKey({ key: 'r', metaKey: true }), null);
  assert.equal(readingKey({ key: 'ArrowLeft', altKey: true }), null);
});
