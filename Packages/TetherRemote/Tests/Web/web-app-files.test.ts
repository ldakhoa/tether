import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  childPath,
  fileSize,
  MAX_PREVIEW_CHARACTERS,
  parentPath,
  parseAppFile,
  parseFolder,
  previewText,
} from '../../Web/src/lib/appFiles.ts';

const reply = (value: unknown, data?: Uint8Array, mimeType = 'application/octet-stream') => ({
  type: 'tool' as const,
  text: JSON.stringify(value),
  images: data ? [{ mimeType, data }] : [],
  isError: false,
  truncated: false,
});

test('a folder lists what the tool says, and says how much it holds', () => {
  const folder = parseFolder(reply({
    path: 'Documents',
    total: 3,
    entries: [
      { name: 'Drafts', kind: 'folder', size: 0, modified: 1_796_292_000 },
      { name: 'note.txt', kind: 'file', size: 9, modified: null },
      { name: '' },
    ],
  }));
  assert.equal(folder.total, 3);
  assert.deepEqual(folder.entries.map((entry) => entry.name), ['Drafts', 'note.txt']);
  assert.equal(folder.entries[1].modified, null);
  assert.throws(() => parseFolder(reply({ entries: [] })), /cannot read/);
});

test('a file’s bytes come from the attachment', () => {
  const data = new TextEncoder().encode('Buy milk\n');
  const file = parseAppFile(reply({ path: 'a', size: 9, kind: 'text' }, data));
  assert.equal(file.kind, 'text');
  assert.deepEqual(previewText(file.data), { text: 'Buy milk\n', cut: false });
  assert.equal(parseAppFile(reply({ path: 'a', size: 0, kind: 'empty' })).data.length, 0);
  assert.throws(() => parseAppFile(reply({ path: 'a', size: 9, kind: 'binary' })), /no content/);
  assert.throws(
    () => parseAppFile({ type: 'tool', text: 'a is 5.0 MB, more than the 4.0 MB a browser can be sent.', isError: true, truncated: false }),
    /more than the 4\.0 MB/,
  );
});

test('a long text file shows only its start', () => {
  const shown = previewText(new TextEncoder().encode('x'.repeat(MAX_PREVIEW_CHARACTERS + 1)));
  assert.equal(shown.cut, true);
  assert.equal(shown.text.length, MAX_PREVIEW_CHARACTERS);
});

test('paths and sizes', () => {
  assert.equal(childPath('', 'Documents'), 'Documents');
  assert.equal(childPath('Documents', 'note.txt'), 'Documents/note.txt');
  assert.equal(parentPath('Library/Preferences'), 'Library');
  assert.equal(parentPath('Library'), '');
  assert.equal(fileSize(1), '1 byte');
  assert.equal(fileSize(512), '512 bytes');
  assert.equal(fileSize(1536), '1.5 KB');
  assert.equal(fileSize(4 * 1024 * 1024), '4.0 MB');
});
