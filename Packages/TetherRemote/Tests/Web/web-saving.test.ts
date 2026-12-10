// Checks how the browser page reads the host's answer to Stop Recording and names what it saves
// (Web/src/lib/saving.ts), under Node, without a browser or a host. Run from the repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-saving.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import * as saving from '../../Web/src/lib/saving.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

const REFERENCE = 'Ab3_-'.repeat(8) + 'xyz'; // 43 characters, as the host makes them

// MARK: Recordings

check('a recording the host offers is downloaded from the page, by its reference', () => {
  const reply = saving.parseRecordingReply(JSON.stringify({
    message: 'Saved the recording of Test iPhone.',
    download: { path: `downloads/${REFERENCE}`, name: 'Test iPhone 2026-12-10 at 10.00.00.mp4', size: 123456, type: 'video/mp4' },
  }), 'Test iPhone');
  assert.equal(reply.message, 'Saved the recording of Test iPhone.');
  assert.deepEqual(reply.download, {
    path: `downloads/${REFERENCE}`, name: 'Test iPhone 2026-12-10 at 10.00.00.mp4', size: 123456, type: 'video/mp4',
  });
  assert.equal(saving.downloadURL(reply.download!, 'https://192.0.2.4:8443/'), `https://192.0.2.4:8443/downloads/${REFERENCE}`);
  // A page mounted under a path on a development server asks under that path.
  assert.equal(saving.downloadURL(reply.download!, 'http://localhost:5173/tether/'), `http://localhost:5173/tether/downloads/${REFERENCE}`);
});

check('an offer that is not a reference the host made is not followed', () => {
  for (const path of [
    '/Users/someone/Movies/Tether/Recording.mp4',
    '../downloads/' + REFERENCE,
    'downloads/' + REFERENCE + '/..',
    'downloads/short',
    'https://example.com/downloads/' + REFERENCE,
    'file:///Users/someone/Recording.mp4',
  ]) {
    const reply = saving.parseRecordingReply(JSON.stringify({ message: 'Saved the recording of Test iPhone.', download: { path, name: 'a.mp4', size: 1 } }), 'Test iPhone');
    assert.equal(reply.download, null, path);
  }
});

check('the page never shows a path on the Mac', () => {
  const pathy = saving.parseRecordingReply(JSON.stringify({ message: 'Saved the recording of Test iPhone to /Users/someone/Movies/a.mp4.' }), 'Test iPhone');
  assert.equal(pathy.message, 'Saved the recording of Test iPhone.');
  assert.equal(pathy.download, null);
  // An older host answers with the plain sentence, path included.
  const plain = saving.parseRecordingReply('Saved the recording of Test iPhone to /Users/someone/Movies/a.mp4.', 'Test iPhone');
  assert.equal(plain.message, 'Saved the recording of Test iPhone.');
  const other = saving.parseRecordingReply(JSON.stringify({ message: 'Saved the recording on the Mac.' }), 'Test iPhone');
  assert.equal(other.message, 'Saved the recording on the Mac.');
  assert.equal(other.download, null);
});

check('names offered for saving are plain file names', () => {
  assert.equal(saving.safeFileName('../../etc/passwd'), 'passwd');
  assert.equal(saving.safeFileName('C:\\Windows\\x.mp4'), 'x.mp4');
  assert.equal(saving.safeFileName('a:b*c?"d<e>f|g.mp4'), 'a b c d e f g.mp4');
  assert.equal(saving.safeFileName('...hidden'), 'hidden');
  assert.equal(saving.safeFileName('  \u0000 ', 'Fallback'), 'Fallback');
  const offer = saving.parseRecordingReply(JSON.stringify({ download: { path: `downloads/${REFERENCE}`, name: '/Users/someone/x.mp4', size: -4 } }), 'Test iPhone');
  assert.equal(offer.download?.name, 'x.mp4');
  assert.equal(offer.download?.size, 0);
});

check('captures are named as the Mac names them', () => {
  const at = new Date(2026, 11, 5, 14, 3, 27);
  assert.equal(saving.captureName('Test iPhone', at), 'Test iPhone 2026-12-05 at 14.03.27');
  assert.equal(saving.captureName('A/B Phone', at), 'A B Phone 2026-12-05 at 14.03.27');
});

let failures = 0;
for (const { name, body: run } of checks) {
  try {
    await run();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.log(`FAIL ${name}\n     ${(error as Error).stack?.split('\n').join('\n     ')}`);
  }
}
console.log(`${checks.length - failures} of ${checks.length} checks passed`);
process.exit(failures ? 1 : 0);
