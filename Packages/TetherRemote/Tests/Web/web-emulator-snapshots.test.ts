import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import test from 'node:test';
import {
  formatSnapshotSize,
  MAX_SNAPSHOT_NAME,
  parseSnapshots,
  saveArgs,
  snapshotDetail,
  snapshotNameProblem,
  suggestedSnapshotName,
} from '../../Web/src/lib/emulatorSnapshots.ts';
import type { EmulatorSnapshot } from '../../Web/src/lib/emulatorSnapshots.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const reply = (value: unknown): RemoteResult => ({ type: 'tool', text: JSON.stringify(value), isError: false, truncated: false });

const saved: EmulatorSnapshot[] = [
  { id: 'Signed_in', name: 'Signed in', createdAt: 1_765_000_000, sizeBytes: 2_040_109_465, status: 'loaded' },
  { id: 'Fresh', name: 'Fresh', createdAt: 1_764_000_000, sizeBytes: 786_432_000, status: 'compatible' },
];

test('the list is read from the json answer, newest first, without Quick Boot', () => {
  const snapshots = parseSnapshots(reply({
    snapshots: [
      { id: 'Fresh', name: 'Fresh', created_at: 1_764_000_000, size_bytes: 786_432_000, status: 'compatible' },
      { id: 'default_boot', name: 'default_boot', status: 'compatible' },
      { id: 'Signed_in', name: 'Signed in', created_at: 1_765_000_000, size_bytes: 2_040_109_465, status: 'loaded' },
      { id: 'old', status: 'incompatible' },
      { name: 'no id' },
      'junk',
    ],
  }));
  assert.deepEqual(snapshots, [...saved, { id: 'old', name: 'old', createdAt: null, sizeBytes: null, status: 'incompatible' }]);
  assert.deepEqual(parseSnapshots(reply({ snapshots: [] })), []);
});

test('a refusal or an answer the page cannot read is said plainly', () => {
  assert.throws(
    () => parseSnapshots({ type: 'tool', text: 'Only Android emulators have snapshots, and Test iPhone is a simulator.', isError: true, truncated: false }),
    /Only Android emulators have snapshots/,
  );
  assert.throws(() => parseSnapshots(reply({ items: [] })), /cannot read/);
});

test('sizes and details read as they do on the Mac', () => {
  assert.equal(formatSnapshotSize(2_040_109_465), '1.9 GB');
  assert.equal(formatSnapshotSize(786_432_000), '750 MB');
  assert.equal(formatSnapshotSize(10), '1 MB');
  assert.match(snapshotDetail(saved[0], 'en-US'), /^.+ · 1\.9 GB · Loaded$/);
  assert.equal(snapshotDetail({ ...saved[1], createdAt: null }), '750 MB');
  assert.equal(snapshotDetail({ id: 'x', name: 'x', createdAt: null, sizeBytes: null, status: 'incompatible' }),
    'Cannot be loaded by this emulator');
});

test('a new name follows the rules for names made from a browser', () => {
  assert.equal(snapshotNameProblem('Before checkout (2)', saved), null);
  assert.equal(snapshotNameProblem('日本 état', saved), null);
  assert.ok(snapshotNameProblem('a'.repeat(MAX_SNAPSHOT_NAME), saved) === null);
  const refused: [string, RegExp][] = [
    ['', /needs a name/],
    ['   ', /needs a name/],
    ['a'.repeat(MAX_SNAPSHOT_NAME + 1), /at most 64/],
    [' Fresh 2', /start or end with a space/],
    ['Fresh  2', /two spaces/],
    ['../etc', /not "\/"/],
    ['a;rm', /not ";"/],
    ['a\nb', /not U\+000A/],
    ['.hidden', /start with a dot/],
    ['default_boot', /Quick Boot/],
    ['signed IN', /already has a snapshot named/],
  ];
  for (const [name, reason] of refused) {
    assert.match(snapshotNameProblem(name, saved) ?? '', reason, JSON.stringify(name));
    assert.ok('error' in saveArgs(name, saved));
  }
  assert.deepEqual(saveArgs('Checkout', saved), { args: { name: 'Checkout' } });
});

test('the suggested name is one no snapshot has', () => {
  assert.equal(suggestedSnapshotName([]), 'Snapshot 1');
  assert.equal(suggestedSnapshotName([{ ...saved[1], name: 'snapshot 1' }, { ...saved[1], name: 'Snapshot 2' }]), 'Snapshot 3');
});

test('the page never loads or deletes a snapshot', () => {
  const root = new URL('../../Web/src/', import.meta.url);
  const files = readdirSync(root, { recursive: true, encoding: 'utf8' }).filter((file) => /\.tsx?$/.test(file));
  const sources = files.map((file) => readFileSync(new URL(file, root), 'utf8')).join('\n');
  assert.ok(sources.includes("'save_emulator_snapshot'"));
  assert.ok(sources.includes("'list_emulator_snapshots'"));
  for (const tool of ['load_emulator_snapshot', 'delete_emulator_snapshot']) {
    assert.ok(!sources.includes(tool), `${tool} must not appear in the page`);
  }
});
