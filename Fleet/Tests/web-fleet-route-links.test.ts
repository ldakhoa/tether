// A build or run written as a path in the address bar opens that build or run, so the page can say
// when it no longer exists, instead of opening the Devices list without a word.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { pathLink } from '../Web/src/routeLinks.ts';

test('a build or run in the path form maps to the link the dashboard itself uses', () => {
  assert.equal(pathLink('#builds/999999'), '/?build=999999#builds');
  assert.equal(pathLink('#builds/12/'), '/?build=12#builds');
  assert.equal(pathLink('#runs/0e1f-aa'), '/?run=0e1f-aa#runs');
  assert.equal(pathLink('#runs/999999'), '/?run=999999#runs');
});

test('ids are passed on as one value, whatever they contain', () => {
  assert.equal(pathLink('#builds/1%262'), '/?build=1%262#builds');
  assert.equal(pathLink('#runs/a%20b'), '/?run=a+b#runs');
  assert.equal(pathLink('#builds/%E0%A4%A'), null);
});

test('addresses the dashboard already handles are left alone', () => {
  for (const hash of ['', '#builds', '#runs', '#sessions/ZZZ', '#sessions', '#builds/', '#builds/1/2', '#builds/1?x=1', '#comment-4', '#macs']) {
    assert.equal(pathLink(hash), null, hash);
  }
});
