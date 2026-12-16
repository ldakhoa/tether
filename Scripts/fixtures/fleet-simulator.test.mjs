import assert from 'node:assert/strict'
import test from 'node:test'
import { simulatorSet } from './fleet-simulator.mjs'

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
