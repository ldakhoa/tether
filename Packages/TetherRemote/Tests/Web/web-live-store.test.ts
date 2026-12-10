import assert from 'node:assert/strict';
import { test } from 'node:test';
import { LiveStore, TouchStore, createStatisticsStore } from '../../Web/src/lib/liveStore.ts';

function listening(store) {
  let told = 0;
  const stop = store.subscribe(() => { told += 1; });
  return { told: () => told, stop };
}

test('a store tells its subscribers of a new value, until they leave', () => {
  const store = new LiveStore(1);
  const first = listening(store);
  const second = listening(store);
  assert.equal(store.getSnapshot(), 1);
  store.set(1);
  assert.equal(first.told(), 0);
  store.set(2);
  assert.equal(store.getSnapshot(), 2);
  first.stop();
  store.set(3);
  assert.deepEqual([first.told(), second.told()], [1, 2]);
});

test('touches keep one snapshot while the fingers stay where they are', () => {
  const store = new TouchStore(true);
  const subscriber = listening(store);
  const empty = store.getSnapshot();
  store.set([]);
  assert.equal(store.getSnapshot(), empty);
  assert.equal(subscriber.told(), 0);

  store.set([{ id: 2, x: 10, y: 20 }]);
  const down = store.getSnapshot();
  store.set([{ id: 2, x: 10, y: 20 }]);
  assert.equal(store.getSnapshot(), down);
  assert.equal(subscriber.told(), 1);

  for (const touches of [
    [{ id: 2, x: 11, y: 20 }],
    [{ id: 2, x: 11, y: 21 }],
    [{ id: 4, x: 11, y: 21 }],
    [{ id: 4, x: 11, y: 21 }, { id: 5, x: 1, y: 1 }],
    [],
  ]) {
    store.set(touches);
    assert.deepEqual(store.getSnapshot(), touches);
  }
  assert.equal(subscriber.told(), 6);
});

test('touches that are off say nothing, and turning them off clears the rings', () => {
  const store = new TouchStore(false);
  const subscriber = listening(store);
  const empty = store.getSnapshot();
  assert.equal(store.enabled, false);
  store.set([{ id: 2, x: 10, y: 20 }]);
  store.setEnabled(false);
  assert.equal(store.getSnapshot(), empty);
  assert.equal(subscriber.told(), 0);

  store.setEnabled(true);
  assert.equal(subscriber.told(), 0);
  store.set([{ id: 2, x: 10, y: 20 }]);
  store.setEnabled(false);
  assert.deepEqual(store.getSnapshot(), []);
  assert.equal(subscriber.told(), 2);
  store.set([{ id: 2, x: 30, y: 40 }]);
  assert.deepEqual(store.getSnapshot(), []);
  assert.equal(subscriber.told(), 2);
});

test('statistics are told only when a number the page shows has changed', () => {
  const view = (fields = {}) => ({
    text: '60 fps · 20 ms', details: '60 frames a second; 20 ms; 4.0 Mb/s', fps: 60,
    latencyMedianMs: 20.1, bitrateMbps: 4.01, ...fields,
  });
  const store = createStatisticsStore();
  const subscriber = listening(store);
  store.set(null);
  assert.equal(subscriber.told(), 0);

  const first = view();
  store.set(first);
  // The same readout again, with a difference too small to be shown.
  store.set(view({ latencyMedianMs: 20.2, bitrateMbps: 4.02 }));
  assert.equal(store.getSnapshot(), first);
  assert.equal(subscriber.told(), 1);

  store.set(view({ details: '60 frames a second; 20 ms; 4.1 Mb/s', bitrateMbps: 4.1 }));
  store.set(view({ text: '59 fps · 20 ms', details: '59 frames a second; 20 ms; 4.1 Mb/s', fps: 59 }));
  store.set(null);
  assert.equal(store.getSnapshot(), null);
  assert.equal(subscriber.told(), 4);
});
