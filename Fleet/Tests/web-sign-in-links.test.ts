import assert from 'node:assert/strict';
import { test } from 'node:test';
import { changeLink, reviewLink, signInRoute } from '../Web/src/signInLinks.ts';

const member = 'member@example.com';
const owner = 'owner@example.com';
const issuer = 'https://id.example.com';
const data = { issuer, version: 'previous', links: [{ email: member, subject: 'one', issuer, linked: 123, role: 'qa' }],
  removed_people: 0, removed_people_full: false };

test('changing sign-in links needs a configured issuer, a different account and an exact subject', () => {
  assert.throws(() => reviewLink({ ...data, issuer: null }, owner, member, 'person'));
  assert.throws(() => reviewLink(data, owner, owner.toUpperCase(), 'person'));
  assert.throws(() => reviewLink(data, owner, member, ' someone'));
  assert.throws(() => reviewLink(data, owner, 'unknown@example.com'));
});

test('the decision uses the reviewed version even after a new read, and a conflict is never retried', async t => {
  const plan = reviewLink(data, owner, member, 'two');
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, init) => {
    calls.push([url, init.method, JSON.parse(init.body)]);
    return init.method === 'POST' ? Response.json({ error: 'Read again.' }, { status: 409 }) : Response.json(data);
  });
  await assert.rejects(changeLink(plan), /Read again/);
  await changeLink(reviewLink({ ...data, version: 'next' }, owner, member));
  assert.deepEqual(calls, [
    [signInRoute, 'POST', { version: 'previous', email: member, subject: 'two' }],
    [signInRoute, 'DELETE', { version: 'next', email: member }],
  ]);
});
