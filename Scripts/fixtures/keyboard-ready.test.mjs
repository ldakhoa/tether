import assert from 'node:assert/strict'
import test from 'node:test'
import { spareCores, waitForKeyboardGuest, waitForKeyboardHost } from './keyboard-ready.mjs'

const id = '12345678-1234-1234-1234-123456789ABC'
const name = 'TetherTest-Flow-12345678-ABC'
const env = {
    GITHUB_ACTIONS: 'true', RUNNER_ENVIRONMENT: 'github-hosted', TETHER_ISOLATED_TEST_DEVICES: '1',
    TETHER_SIM_HELD: '1', TETHER_HEAVY_HELD: '1', TETHER_SIM_KEYBOARD_TESTS: '1',
    TETHER_SIM_UDID: id, TETHER_SIM_UDIDS: id,
}
const target = { name, udid: id, dataPath: `/tmp/set/${id}/data`, state: 'Booted' }

function fixture(times, row = () => target) {
    let elapsed = 0
    const probes = []
    function run(program, args, options) {
        assert.equal(program, '/usr/bin/xcrun')
        if (args[1] === 'list') {
            assert.deepEqual(args, ['simctl', 'list', 'devices', '-j'])
            return JSON.stringify({ devices: { 'com.apple.CoreSimulator.SimRuntime.iOS-26-5': [row(probes.length)] } })
        }
        assert.deepEqual(args, ['simctl', 'spawn', id, 'defaults', 'domains'])
        assert.equal(options.stdio, 'ignore')
        probes.push(options.timeout)
        const value = times.shift()
        if (value instanceof Error) throw value
        assert.ok(Number.isFinite(value))
        elapsed += value
    }
    return {
        probes,
        start: () => waitForKeyboardGuest(name, env, {
            run, now: () => elapsed, wait: ms => { elapsed += ms },
            sample: () => ({ count: 3, idle: elapsed, total: elapsed * 3 }),
        }),
    }
}

test('a slow guest or a probe timeout resets the three consecutive responses', async () => {
    const timeout = Object.assign(new Error(), { code: 'ETIMEDOUT' })
    const guest = fixture([200, 300, 1000, 600, timeout, 500, 700, 800])
    assert.deepEqual(await guest.start(), { guestMs: 7 * 4000 + 4100, hostMs: 25_000 })
    assert.equal(guest.probes.length, 8)
})

test('no probes without one selected test device under both locks on a hosted runner', async () => {
    for (const key of Object.keys(env)) {
        let called = false
        await assert.rejects(waitForKeyboardGuest(name, { ...env, [key]: '' }, { run: () => { called = true } }), /both locks/)
        assert.equal(called, false)
    }
})

test('recheck the iPhone and its device set before every guest command', async () => {
    for (const change of [{ name: 'other' }, { state: 'Shutdown' }, { dataPath: `/tmp/other/${id}/data` }]) {
        const guest = fixture([100], index => index ? { ...target, ...change } : target)
        await assert.rejects(guest.start(), /identity changed|Booted|set changed/)
        assert.equal(guest.probes.length, 1)
    }
})

test('a device set change during the CPU wait stops the suite', async () => {
    const other = { ...target, dataPath: `/tmp/other/${id}/data` }
    const guest = fixture([100, 100, 100], probes => probes === 3 ? other : target)
    await assert.rejects(guest.start(), /set changed/)
    assert.equal(guest.probes.length, 3)
})

test('fail on an unrelated command error and reject a late third response', async () => {
    await assert.rejects(fixture([new Error('private details')]).start(), /^Error: Cannot check keyboard simulator responsiveness$/)
    const guest = fixture([...Array(41).fill(6000), 800, 800, 400])
    await assert.rejects(guest.start(), /readiness timed out/)
    assert.equal(guest.probes.at(-1), 400)
})

test('do not treat a missing CPU sample or a changing CPU count as a spare core', () => {
    const start = { count: 3, idle: 500, total: 1500 }
    assert.equal(spareCores(start, start), 0)
    assert.equal(spareCores(start, { count: 3, total: 1800 }), 0)
    assert.equal(spareCores(start, { count: 3, idle: 200, total: 1800 }), 0)
    assert.equal(spareCores(start, { count: 4, idle: 700, total: 1800 }), 0)
    assert.equal(spareCores(start, { count: 3, idle: 1000, total: 1800 }), 0)
    assert.equal(spareCores(start, { count: 3, idle: 600, total: 1800 }), 1)
})

test('wait for five samples after the last busy interval and stop at the ceiling', async () => {
    let time = 0
    const wait = async ms => { time += ms }
    let idle = 0
    const sample = () => {
        if (time && time !== 15_000) idle += 5000
        return { count: 3, total: time * 3, idle }
    }
    assert.equal(await waitForKeyboardHost(sample, () => time, wait), 40_000)
    time = 0
    await assert.rejects(waitForKeyboardHost(() => ({ count: 3, total: time * 3, idle: time / 2 }),
        () => time, wait), /No spare CPU/)
    assert.equal(time, 1_200_000)
})

test('a late fifth sample cannot start the keyboard tests', async () => {
    let time = 0
    const sample = () => ({ count: 3, idle: time, total: 3 * time })
    const wait = async ms => { time = time === 20_000 ? 1_200_000 : time + ms }
    await assert.rejects(waitForKeyboardHost(sample, () => time, wait), /No spare CPU/)
})
