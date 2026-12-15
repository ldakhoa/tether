import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { checkLogin } from './probe.mjs'

const id = '00000000-0000-0000-0000-000000000001'
const name = 'TetherTest-Flow-aabbccdd-123'
const row = { name, udid: id, state: 'Booted' }
const list = (...rows) => ({ devices: { ios: rows } })

test('rejects non-test targets before installation', async () => {
    for (const invalid of ['iPhone 17', '', name + '-another']) {
        await assert.rejects(checkLogin(id, invalid, list({ ...row, name: invalid })), assert.AssertionError)
    }
    await assert.rejects(checkLogin('booted', name, list(row)), assert.AssertionError)
})

test('rejects a missing, duplicate, stopped or replaced simulator', async () => {
    for (const listing of [list(), list(row, row), list({ ...row, state: 'Shutdown' }),
        list({ ...row, udid: '00000000-0000-0000-0000-000000000002' })]) {
        await assert.rejects(checkLogin(id, name, listing), assert.AssertionError)
    }
})

test('waits on the pinned ID and stops at the first failing operation without logging private paths', async t => {
    const folder = mkdtempSync(join(tmpdir(), 'probe-'))
    const path = process.env.PATH
    t.after(() => {
        process.env.PATH = path
        rmSync(folder, { recursive: true, force: true })
    })
    process.env.PATH = folder
    for (const fail of ['bootstatus', 'install', 'get_app_container']) {
        const log = join(folder, 'xcrun.calls')
        writeFileSync(log, '')
        writeFileSync(join(folder, 'xcrun'), `#!/bin/sh
echo "$@" >> "$0.calls"
if [ "$2" = "${fail}" ]; then
    echo 'private-data' >&2
    exit 7
fi
exit 0
`, { mode: 0o700 })
        await assert.rejects(checkLogin(id, name, list(row)), error =>
            error.message === 'worker check: ios ' + fail.replaceAll('_', '-') + ' exit 7')
        const expected = ['simctl bootstatus ' + id]
        if (fail !== 'bootstatus') expected.push('simctl install ' + id + ' SessionProbe.app')
        if (fail === 'get_app_container') expected.push('simctl get_app_container ' + id + ' dev.tether.sessionprobe data')
        assert.deepEqual(readFileSync(log, 'utf8').trim().split('\n'), expected)
    }
})
