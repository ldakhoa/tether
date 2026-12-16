import assert from 'node:assert/strict';
import test from 'node:test';
import {
  commentPath, dayLabel, imageProblem, postComment, readComments, readRecordings, recordingExpiry,
} from '../../Web/src/lib/fleetReview.ts';

const note = { id: 12, body: '<script>test</script>\nsecond line', author: 'Viewer', created_at: 100, attachments: [] };
const attachment = { id: 13, file_path: '/api/v1/comments/13/image', mime: 'image/webp' };
const photo = { ...note, id: 13, body: '', attachments: [attachment] };
const recording = { id: 22, buildId: 17, author: 'Viewer', createdAt: 100, expiresAt: 259300,
  fileSize: 2048, mime: 'video/webm', url: '/api/v1/recordings/22' };
const signal = new AbortController().signal;

test('review reads are build scoped, cookie only, and retain chronological text and image-only comments', async context => {
  const recordings = [recording, { ...recording, id: 23, author: '', url: '/api/v1/recordings/23' }];
  const request = context.mock.method(globalThis, 'fetch', async (path, options) => {
    assert.equal(options.method, 'GET');
    assert.equal(options.cache, 'no-store');
    assert.equal(options.credentials, 'same-origin');
    assert.equal(options.mode, 'same-origin');
    assert.equal(options.redirect, 'error');
    assert.equal(options.headers, undefined);
    assert.equal(options.signal, signal);
    if (path === '/api/v1/comments?build_id=17') return Response.json([note, photo]);
    assert.equal(path, '/api/v1/recordings?buildId=17');
    return Response.json(recordings);
  });
  assert.deepEqual(await readComments(17, signal), [
    { id: 12, author: 'Viewer', body: note.body, createdAt: 100, image: null },
    { id: 13, author: 'Viewer', body: '', createdAt: 100, image: attachment.file_path },
  ]);
  assert.deepEqual(await readRecordings(17, signal), recordings);
  assert.equal(commentPath(17, 12), '/?build=17#comment-12');
  assert.equal(request.mock.callCount(), 2);
});

test('unrelated builds, untrusted paths, extra images and broken dates never reach the review', async context => {
  const request = context.mock.method(globalThis, 'fetch');
  for (const attachments of [[attachment, attachment], [null], [{ ...attachment, mime: 'image/svg+xml' }],
    [{ ...attachment, file_path: 'https://example.com/image' }], [{ ...attachment, file_path: '/api/v1/comments/14/image' }]]) {
    request.mock.mockImplementation(async () => Response.json([{ ...photo, attachments }]));
    await assert.rejects(readComments(17, signal), /invalid comments/);
  }
  for (const change of [{ url: '//example.com/video' }, { url: '/api/v1/recordings/23' }, { buildId: 18 }, { author: null },
    { createdAt: Number.MAX_SAFE_INTEGER }, { expiresAt: 99 }, { fileSize: -1 }, { mime: 'text/html' }]) {
    request.mock.mockImplementation(async () => Response.json([{ ...recording, ...change }]));
    await assert.rejects(readRecordings(17, signal), /invalid recordings/);
  }
});

test('text and a single replacement image use the comment form without sharing the local filename', async context => {
  const image = new File(['test image'], 'private-name.jpg', { type: 'image/jpeg' });
  const request = context.mock.method(globalThis, 'fetch', async (path, options) => {
    assert.equal(path, '/api/v1/comments');
    assert.equal(options.method, 'POST');
    assert.equal(options.credentials, 'same-origin');
    assert.equal(options.signal, signal);
    assert.equal(options.body.get('build_id'), '17');
    return Response.json({ id: 14 }, { status: 201 });
  });
  assert.equal(await postComment(17, '  First\nSecond ', null, signal), 14);
  assert.equal(await postComment(17, ' ', image, signal), 14);
  const text = request.mock.calls[0].arguments[1].body;
  assert.deepEqual([...text.keys()], ['build_id', 'body']);
  assert.equal(text.get('body'), 'First\nSecond');
  const form = request.mock.calls[1].arguments[1].body;
  assert.deepEqual([...form.keys()], ['build_id', 'body', 'attachment']);
  assert.equal(form.get('body'), '');
  assert.equal(form.get('attachment').name, 'image.jpeg');
  assert.equal(await form.get('attachment').text(), 'test image');
});

test('review validates identifiers, comment length and image limits before making requests', async context => {
  const request = context.mock.method(globalThis, 'fetch');
  for (const id of [-1, 0, 1.5, NaN, Number.MAX_SAFE_INTEGER + 1]) {
    assert.throws(() => commentPath(17, id));
    await assert.rejects(readComments(id, signal));
    await assert.rejects(readRecordings(id, signal));
    await assert.rejects(postComment(id, 'test', null, signal));
  }
  for (const body of ['  \n', 'test\0', 'a'.repeat(10001)]) await assert.rejects(postComment(17, body, null, signal));
  const limit = 5 * 1024 * 1024;
  const image = (type: string, size: number) => new File([new Uint8Array(size)], 'test.png', { type });
  for (const type of ['image/png', 'image/jpeg', 'image/webp']) assert.equal(imageProblem(image(type, limit)), null);
  for (const file of [image('image/png', limit + 1), image('image/jpeg', 0), image('image/gif', 2), image('text/html', 1)]) {
    await assert.rejects(postComment(17, 'test', file, signal));
  }
  assert.equal(request.mock.callCount(), 0);
});

test('a failed post reports the hub reason once; late responses cannot revive an ended review', async context => {
  const request = context.mock.method(globalThis, 'fetch', async () => Response.json({ error: 'Sign in again.' }, { status: 401 }));
  await assert.rejects(postComment(17, 'test', null, signal), { status: 401, message: 'Sign in again.' });
  assert.equal(request.mock.callCount(), 1);
  for (const operation of [readComments, readRecordings, (id: number, abort: AbortSignal) => postComment(id, 'note', null, abort)]) {
    const controller = new AbortController();
    request.mock.mockImplementation(async () => {
      controller.abort();
      return Response.json({ id: 14 });
    });
    await assert.rejects(operation(17, controller.signal), { name: 'AbortError' });
    await assert.rejects(operation(17, controller.signal), { name: 'AbortError' });
  }
  assert.equal(request.mock.callCount(), 4);
});

test('review days use local calendar boundaries and recordings count down until expiry', () => {
  const today = new Date(2026, 0, 1, 0, 1);
  const older = new Date(2025, 11, 30, 23, 59);
  assert.equal(dayLabel(new Date(2026, 0, 1), today), 'Today');
  assert.equal(dayLabel(new Date(2025, 11, 31, 23, 59), today), 'Yesterday');
  assert.equal(dayLabel(older, today), older.toLocaleDateString());
  assert.equal(recordingExpiry(recording.expiresAt, 101), 'Expires in 2d');
  assert.equal(recordingExpiry(8200, 1000), 'Expires in 2h');
  assert.equal(recordingExpiry(1001, 1000), 'Expires in 1m');
  assert.equal(recordingExpiry(1000, 1000), null);
});
