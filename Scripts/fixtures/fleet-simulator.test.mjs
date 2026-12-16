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
        assert.equal(options.timeout, 30_000)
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
