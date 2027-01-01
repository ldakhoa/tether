import assert from 'node:assert/strict';
import test from 'node:test';

import { MemoryStorage } from '../../Web/src/demo/storage.ts';
import { forgetStopped, readStoppedMirrors, rememberStopped } from '../../Web/src/lib/stoppedMirrors.ts';

const phone = { id: '00000000-0000-0000-0000-00000000A001', kind: 'physical' };
const tablet = { id: '00000000-0000-0000-0000-00000000A002', kind: 'physical' };

test('each real device stays stopped after the page is loaded again, until it is started', () => {
  const store = new MemoryStorage();
  rememberStopped(phone, store);
  rememberStopped(tablet, store);
  assert.deepEqual([...readStoppedMirrors(store)], [phone.id, tablet.id]);
  forgetStopped(phone.id, store);
  assert.deepEqual([...readStoppedMirrors(store)], [tablet.id]);
});

test('a simulator or emulator is mirrored again when the page is loaded again', () => {
  const store = new MemoryStorage();
  rememberStopped({ id: 'SIM', kind: 'simulator' }, store);
  rememberStopped({ id: 'EMU', kind: 'emulator' }, store);
  assert.equal(readStoppedMirrors(store).size, 0);
});

test('storage that is blocked or holds something else stops nothing', () => {
  const blocked = {
    getItem(): string | null { throw new Error('blocked'); },
    setItem(): void { throw new Error('blocked'); },
  };
  rememberStopped(phone, blocked);
  forgetStopped(phone.id, blocked);
  for (const store of [null, blocked]) assert.equal(readStoppedMirrors(store).size, 0);
  for (const value of ['not JSON', '{"a":1}', 'null', '[1, null]']) {
    const store = new MemoryStorage();
    store.setItem('tether.remote.stoppedMirrors', value);
    assert.equal(readStoppedMirrors(store).size, 0, value);
  }
});
