import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keepRoutes, playingRoute, routeStatus, setPlayingRoute } from '../../Web/src/lib/routes.ts';

const route = { name: 'walk.gpx', points: 1200, speed: 10.8 };

test('each device keeps its own route until a place is set or the device stops', () => {
  setPlayingRoute('a', route);
  setPlayingRoute('b', { ...route, name: 'drive.gpx' });
  assert.equal(playingRoute('a'), route);
  assert.equal(playingRoute('c'), null);
  setPlayingRoute('a', null);
  assert.equal(playingRoute('a'), null);
  keepRoutes(new Set(['b', 'c']));
  assert.equal(playingRoute('b')?.name, 'drive.gpx');
  keepRoutes(new Set());
  assert.equal(playingRoute('b'), null);
});

test('the status names the route, its points and its speed', () => {
  assert.equal(routeStatus(route), 'Playing walk.gpx: 1,200 points at 10.8 km/h');
  assert.equal(routeStatus({ name: 'r.gpx', points: 3, speed: 500 }), 'Playing r.gpx: 3 points at 500 km/h');
});
