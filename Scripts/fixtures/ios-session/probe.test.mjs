import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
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
            error.message === 'worker check: ios ' + fail.replaceAll('_', '-') + ' seed exit 7')
        const expected = ['simctl bootstatus ' + id]
        if (fail !== 'bootstatus') expected.push('simctl install ' + id + ' SessionProbe.app')
        if (fail === 'get_app_container') expected.push('simctl get_app_container ' + id + ' dev.tether.sessionprobe data')
        assert.deepEqual(readFileSync(log, 'utf8').trim().split('\n'), expected)
    }
})

test('an ambiguous launch timeout identifies the phase and never dispatches again', async t => {
    const dataPath = mkdtempSync(join(tmpdir(), 'launch-'))
    t.after(() => rmSync(dataPath, { recursive: true, force: true }))
    const data = join(dataPath, 'Containers', 'Data', 'Application', 'sandbox')
    mkdirSync(join(data, 'Documents'), { recursive: true })
    const calls = []
    function execute(binary, [tool, command, target, ...args], options) {
        calls.push([binary, tool, command, target, ...args, options.timeout])
        if (command === 'get_app_container') return data
        if (command === 'launch') throw Object.assign(new Error('private-data'), { code: 'ETIMEDOUT' })
        return ''
    }
    await assert.rejects(checkLogin(id, name, list({ ...row, dataPath }), execute),
        { message: 'worker check: ios launch seed timeout' })
    assert.deepEqual(calls.map(call => call[2]), ['bootstatus', 'install', 'get_app_container', 'launch'])
    assert.deepEqual(calls.at(-1), ['xcrun', 'simctl', 'launch', id, 'dev.tether.sessionprobe', 'seed', 240000])
})

test('only the first launch can borrow time and the total deadline still applies', async t => {
    const dataPath = mkdtempSync(join(tmpdir(), 'slow-launch-'))
    t.after(() => rmSync(dataPath, { recursive: true, force: true }))
    const data = join(dataPath, 'Containers', 'Data', 'Application', 'sandbox')
    mkdirSync(join(data, 'Documents'), { recursive: true })
    const launches = []
    let elapsed = 0
    function execute(binary, [, command, , , mode, ...extra], options) {
        assert.equal(binary, 'xcrun', 'shared probes must not inspect Mac preferences')
        if (command === 'get_app_container') return data
        if (command === 'launch') {
            assert.deepEqual(extra, [], 'shared probes must never request private pasteboard or network checks')
            launches.push([mode, options.timeout])
            elapsed += mode === 'seed' ? 180_000 : 90_000
            writeFileSync(join(data, 'Documents', mode), mode === 'seed' ? 'seeded-v2-cookie' : 'resumed-v2-cookie')
        }
        return ''
    }
    await checkLogin(id, name, list({ ...row, dataPath }), execute, () => elapsed)
    assert.deepEqual(launches, [['seed', 240_000], ['resume', 120_000], ['reinstall', 120_000]])
    assert.equal(elapsed, 360_000)
})

test('slow commands share one deadline and never start another operation after expiry', async () => {
    let elapsed = 0
    const calls = []
    const execute = (_, [, command], options) => {
        calls.push([command, options.timeout])
        elapsed += 480_000
        return ''
    }
    await assert.rejects(checkLogin(id, name, list(row), execute, () => elapsed),
        { message: 'worker check: ios install seed deadline' })
    assert.deepEqual(calls, [['bootstatus', 120_000]])
})

test('a missing terminate reply after seed prevents grant, relaunch and reinstall', async t => {
    const dataPath = mkdtempSync(join(tmpdir(), 'terminate-'))
    t.after(() => rmSync(dataPath, { recursive: true, force: true }))
    const data = join(dataPath, 'Containers', 'Data', 'Application', 'sandbox')
    mkdirSync(join(data, 'Documents'), { recursive: true })
    const calls = []
    let elapsed = 0
    function execute(_, [, command], options) {
        calls.push([command, options.timeout])
        elapsed += 100_000
        if (command === 'get_app_container') return data
        if (command === 'launch') writeFileSync(join(data, 'Documents', 'seed'), 'seeded-v2-cookie')
        if (command === 'terminate') throw Object.assign(new Error('private-data'), { code: 'ETIMEDOUT' })
        return ''
    }
    await assert.rejects(checkLogin(id, name, list({ ...row, dataPath }), execute, () => elapsed),
        { message: 'worker check: ios terminate seed timeout' })
    assert.deepEqual(calls.map(([command]) => command), ['bootstatus', 'install', 'get_app_container', 'launch', 'terminate'])
    assert.deepEqual(calls.at(-2), ['launch', 180_000])
    assert.deepEqual(calls.at(-1), ['terminate', 80_000])
})

for (const service of ['camera', 'microphone', 'location']) {
    test('ambiguous ' + service + ' change stops permission checks before resume', async t => {
        const dataPath = mkdtempSync(join(tmpdir(), 'privacy-'))
        t.after(() => rmSync(dataPath, { recursive: true, force: true }))
        const data = join(dataPath, 'Containers', 'Data', 'Application', 'sandbox')
        mkdirSync(join(data, 'Documents'), { recursive: true })
        const changes = []
        const launches = []
        function execute(_, [, command, target, ...args]) {
            assert.equal(target, id)
            if (command === 'get_app_container') return data
            if (command === 'launch') {
                launches.push(args[1])
                writeFileSync(join(data, 'Documents', args[1]), 'seeded-v2-cookie')
            }
            if (command === 'privacy') {
                changes.push(args)
                if (args[1] === service) throw Object.assign(new Error('private-data'), { code: 'ETIMEDOUT' })
            }
            return ''
        }
        await assert.rejects(checkLogin(id, name, list({ ...row, dataPath }), execute),
            { message: 'worker check: ios privacy resume timeout' })
        assert.deepEqual(launches, ['seed'])
        const expected = [['grant', 'camera'], ['revoke', 'microphone'], ['grant', 'location']]
        assert.deepEqual(changes, expected.slice(0, expected.findIndex(row => row[1] === service) + 1)
            .map(row => [...row, 'dev.tether.sessionprobe']))
    })
}
