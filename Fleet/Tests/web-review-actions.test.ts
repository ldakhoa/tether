import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readComments, deleteComment } from '../../Packages/TetherWebShared/fleetReview.ts';

const signal = new AbortController().signal;
const comment = { id: 19, created_at: 1800000000, author: 'Sam', body: 'Small button', attachments: [] };

test('only a permitted comment has a delete action, and a picture must belong to the hub', async t => {
  const picture = '/api/v1/people/sam/picture/a';
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json([
    { ...comment, can_delete: true, authorPicture: picture },
    { ...comment, id: 20, can_delete: 'true', authorPicture: 'https://other.example.com' + picture },
  ]));
  const [mine, other] = await readComments(42, signal);
  assert.equal(mine.picture, picture);
  assert.equal(mine.canDelete, true);
  assert.equal(other.picture, undefined);
  assert.equal(other.canDelete, undefined);
  await assert.rejects(deleteComment(other, signal));
  await assert.rejects(deleteComment({ ...mine, id: -1 }, signal));
  assert.equal(fetch.mock.callCount(), 1);
  fetch.mock.mockImplementation(async (url, init) => {
    assert.equal(url, '/api/v1/comments/19');
    assert.equal(init.method, 'DELETE');
    assert.equal(init.mode, 'same-origin');
    assert.equal(init.redirect, 'error');
    assert.equal(init.body, undefined);
    return Response.json({ ok: true });
  });
  await deleteComment(mine, signal);
  assert.equal(fetch.mock.callCount(), 2);
});

test('stale permissions and missing confirmation do not replay a comment deletion', async t => {
  const row = { ...comment, canDelete: true, image: null, createdAt: comment.created_at };
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({ error: 'Cannot delete this comment.' }, { status: 403 }));
  await assert.rejects(deleteComment(row, signal), /Cannot delete/);
  fetch.mock.mockImplementation(async () => Response.json({}));
  await assert.rejects(deleteComment(row, signal), /not confirmed/);
  assert.equal(fetch.mock.callCount(), 2);
});
