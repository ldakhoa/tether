import assert from 'node:assert/strict'
import test from 'node:test'
import { bootFrameSimulator, simulatorSet } from './fleet-simulator.mjs'

const id = '12345678-1234-1234-1234-123456789ABC'
const name = 'TetherTest-Flow-12345678-ABC'
const ios = 'com.apple.CoreSimulator.SimRuntime.iOS-26-3'
const target = { id, name, firstBoot: true }
const row = { udid: id, name, state: 'Shutdown', dataPath: '/tmp/set/' + id + '/data' }
const inventory = (...rows) => ({ devices: { [ios]: rows } })

test('first boot requires a stopped device and the frame fixture still requires booted', () => {
    const booted = { ...row, state: 'Booted' }
    const frame = { ...target, firstBoot: false }
    assert.equal(simulatorSet(inventory(row), target), '/tmp/set')
    assert.equal(simulatorSet(inventory(booted), frame), '/tmp/set')
    assert.throws(() => simulatorSet(inventory(booted), target))
    assert.throws(() => simulatorSet(inventory(row), frame))
    assert.throws(() => simulatorSet(inventory({ ...row, state: 'Booting' }), target))
})

test('reject missing, substituted and ambiguous targets across all runtimes', () => {
    const renamed = { ...row, name: 'Private Simulator' }
    const unrelated = { ...renamed, udid: 'other' }
    assert.equal(simulatorSet(inventory(row, unrelated), target), '/tmp/set')
    for (const listing of [
        inventory(), inventory(renamed), inventory({ ...row, udid: 'other' }),
        inventory(row, { ...row, udid: 'other' }),
        { devices: { [ios]: [row], other: [{ ...renamed, udid: id.toLowerCase() }] } },
        { devices: { other: [row] } },
        inventory({ ...row, dataPath: '/private/other/data' }),
        inventory({ ...row, dataPath: id + '/data' }),
    ]) assert.throws(() => simulatorSet(listing, target))
})

test('frame boot brackets exactly one bounded helper invocation with inventory checks', () => {
    const calls = []
    const elapsed = bootFrameSimulator(target, '/tmp/set', (file, args, options) => {
        calls.push(file)
        if (file === '/usr/bin/python3') {
            assert.equal(args[0], '-I')
            assert.match(args[1], /\/flow_simulator\.py$/)
            assert.deepEqual(args.slice(2), ['boot', name, id])
            return
        }
        assert.equal(options.timeout, calls.length === 1 ? 30_000 : 120_000)
        return JSON.stringify(inventory(calls.length === 1 ? row : { ...row, state: 'Booted' }))
    })
    assert.ok(elapsed >= 0)
    assert.deepEqual(calls, ['/usr/bin/xcrun', '/usr/bin/python3', '/usr/bin/xcrun'])
})

test('frame boot stops on substitution, failed boot, or stale post-boot inventory', () => {
    for (const fault of ['renamed', 'timeout', 'stopped', 'moved']) {
        let attempts = 0
        assert.throws(() => bootFrameSimulator(target, '/tmp/set', file => {
            if (file === '/usr/bin/python3') {
                attempts++
                if (fault === 'timeout') throw new Error('boot timed out')
                return
            }
            const current = { ...row }
            if (fault === 'renamed') current.name = 'Other'
            if (attempts && fault === 'moved') {
                current.state = 'Booted'
                current.dataPath = '/different/' + id + '/data'
            }
            return JSON.stringify(inventory(current))
        }))
        assert.equal(attempts, fault === 'renamed' ? 0 : 1)
    }
})

test('a slow post-boot list can finish without restarting simctl or excluding its time from the frame budget', () => {
    let ms = 0
    const calls = []
    const elapsed = bootFrameSimulator(target, '/tmp/set', (file, args, options) => {
        if (file === '/usr/bin/python3') {
            calls.push('boot')
            ms += 115_000
            return
        }
        assert.deepEqual(args, ['simctl', 'list', 'devices', '-j'])
        assert.equal(options.killSignal, 'SIGKILL')
        assert.equal(options.stdio, 'pipe')
        const before = calls.length === 0
        calls.push('list')
        const duration = before ? 200 : 75_000
        if (duration >= options.timeout) throw Object.assign(new Error(), { code: 'ETIMEDOUT' })
        ms += duration
        return JSON.stringify(inventory(before ? row : { ...row, state: 'Booted' }))
    }, () => ms)
    assert.deepEqual(calls, ['list', 'boot', 'list'])
    assert.equal(elapsed, 115_000)
    assert.equal(ms - elapsed, 75_200)
})

test('inventory errors and late replies stop before dispatch with no stale fallback, replay or output leak', () => {
    for (const fault of ['pre-timeout', 'pre-late', 'timeout', 'late', 'replaced', 'malformed', 'failed']) {
        let reads = 0
        let boots = 0
        let ms = 0
        const run = (file, args, options) => {
            if (file === '/usr/bin/python3') {
                boots++
                return
            }
            reads++
            if (reads === 1 && !fault.startsWith('pre-')) return JSON.stringify(inventory(row))
            if (fault === 'malformed') return 'private-response'
            if (fault === 'failed') throw new Error('private-response')
            if (fault.endsWith('timeout')) throw Object.assign(new Error('private-response'), { code: 'ETIMEDOUT' })
            if (fault.endsWith('late')) ms += options.timeout
            return JSON.stringify(inventory(reads === 1 ? row :
                { ...row, name: fault === 'replaced' ? 'private-response' : name, state: 'Booted' }))
        }
        assert.throws(() => bootFrameSimulator(target, '/tmp/set', run, () => ms), error => {
            assert.doesNotMatch(error.message, /private-response/)
            if (fault.endsWith('timeout') || fault.endsWith('late')) assert.match(error.message, /inventory timed out/)
            return true
        })
        assert.equal(boots, fault.startsWith('pre-') ? 0 : 1)
        assert.equal(reads, boots + 1)
    }
})

test('a guest that starts during the slot wait prevents iOS host discovery', async () => {
    const { launchSimulatorHost } = await import('./fleet-simulator.mjs')
    const rows = ['  /sbin/launchd', '  /sdk/qemu-system-aarch64-headless']
    let count = 0
    const launch = () => ++count
    const read = (file, args) => {
        assert.equal(file, '/bin/ps')
        assert.deepEqual(args, ['-axww', '-o', 'comm='])
        return rows.shift()
    }
    assert.equal(launchSimulatorHost(launch, read), 1)
    assert.throws(() => launchSimulatorHost(launch, read), /Android emulator/)
    assert.equal(count, 1)
})

test('the iOS fixture refuses other emulator programs and unreadable process lists', async () => {
    const { launchSimulatorHost } = await import('./fleet-simulator.mjs')
    let launched = false
    const start = () => { launched = true }
    for (const program of ['emulator', 'emulator64-arm', 'qemu-system-aarch64', 'qemu-system-x86_64-headless']) {
        assert.throws(() => launchSimulatorHost(start, () => '/sbin/launchd\n /private/example/' + program + '  \n'),
            { message: 'An Android emulator is running. Wait for it to exit before starting the iOS host.' })
    }
    for (const read of [() => '  \n', () => { throw new Error('private process list') }]) {
        assert.throws(() => launchSimulatorHost(start, read), { message: 'Cannot check for running Android emulators.' })
    }
    assert.equal(launched, false)
    assert.equal(launchSimulatorHost(() => 'started', () => '/Applications/Simulator\n/tmp/emulator-helper\n'), 'started')
})

test('after a process inventory timeout only one new complete check can admit the host', async () => {
    const { launchSimulatorHost } = await import('./fleet-simulator.mjs')
    const expired = () => { throw Object.assign(new Error('private output'), { code: 'ETIMEDOUT', stdout: '/sbin/launchd' }) }
    let launches = 0
    for (const [second, expected] of [
        [() => '/sbin/launchd\n/sdk/emulator', /Android emulator is running/],
        [expired, /Cannot check for running Android emulators/],
        [() => '', /Cannot check for running Android emulators/],
        [() => '/sbin/launchd', null],
    ]) {
        let reads = 0
        const check = () => launchSimulatorHost(() => ++launches, (file, args, options) => {
            assert.equal(file, '/bin/ps')
            assert.deepEqual(args, ['-axww', '-o', 'comm='])
            assert.equal(options.timeout, reads === 0 ? 3000 : 30000)
            return ++reads === 1 ? expired() : second()
        })
        if (expected) assert.throws(check, expected)
        else assert.equal(check(), 1)
        assert.equal(reads, 2)
    }
    assert.equal(launches, 1)
})
