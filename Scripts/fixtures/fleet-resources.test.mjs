import assert from 'node:assert/strict'
import test from 'node:test'
import { readProcesses } from './fleet-resources.mjs'

const hub = { pid: 21, exitCode: null, signalCode: null }

test('Darwin CPU samples preserve centiseconds and map RSS by child PID', () => {
    const sample = readProcesses('  42  1 120:00.03  8192\n 21  1 0:01.20  2936\n', { hub, daemon: { ...hub, pid: 42 } })
    assert.deepEqual(sample, { hub: { cpuMs: 1200, rssKiB: 2936 }, daemon: { cpuMs: 7200030, rssKiB: 8192 } })
})

test('missing, duplicate, exited or malformed processes invalidate a window', () => {
    const row = '21 1 0:00.00 8192'
    for (const invalid of ['', row + '\n' + row, '22 1 0:00.01 12', '21 1 0:61.20 12', '21 1 0:01.09 0', '21 1 0:01 12']) {
        assert.throws(() => readProcesses(invalid, { hub }))
    }
    for (const stopped of [{ exitCode: 0 }, { signalCode: 'SIGTERM' }]) {
        assert.throws(() => readProcesses(row, { hub: { ...hub, ...stopped } }))
    }
})

test('emulator samples must belong to the original worker throughout the window', () => {
    const guest = { pid: 42, expectedParent: 21 }
    assert.deepEqual(readProcesses('42 21 0:00.01 8192', { guest }), { guest: { cpuMs: 10, rssKiB: 8192 } })
    assert.throws(() => readProcesses('42 1 0:00.01 8192', { guest }), /no longer belongs/)
})
