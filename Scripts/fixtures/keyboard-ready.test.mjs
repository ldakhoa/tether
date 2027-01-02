import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import test from 'node:test'
import { fileURLToPath } from 'node:url'
import { spareCores, waitForKeyboardGuest, waitForKeyboardHost } from './keyboard-ready.mjs'

const id = '12345678-1234-1234-1234-123456789ABC'
const name = 'TetherTest-Flow-12345678-ABC'
const env = {
    GITHUB_ACTIONS: 'true', RUNNER_ENVIRONMENT: 'github-hosted', TETHER_ISOLATED_TEST_DEVICES: '1',
    TETHER_SIM_HELD: '1', TETHER_HEAVY_HELD: '1', TETHER_SIM_KEYBOARD_TESTS: '1',
    TETHER_SIM_UDID: id, TETHER_SIM_UDIDS: id,
}
const target = { name, udid: id, dataPath: `/tmp/set/${id}/data`, state: 'Booted' }
const localEnv = { ...env, GITHUB_ACTIONS: undefined, RUNNER_ENVIRONMENT: undefined }

function fixture(times, row = () => target, listings = []) {
    let elapsed = 0
    const probes = []
    const budgets = []
    const listedAt = []
    function run(program, args, options) {
        assert.equal(program, '/usr/bin/xcrun')
        if (args[1] === 'list') {
            assert.deepEqual(args, ['simctl', 'list', 'devices', '-j'])
            budgets.push(options.timeout)
            listedAt.push(elapsed)
            const next = listings.shift() ?? 0
            const delay = typeof next === 'function' ? next(elapsed) : next
            if (delay instanceof Error) {
                elapsed += options.timeout
                throw delay
            }
            if (typeof delay === 'string') return delay
            elapsed += delay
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
        probes, budgets, listedAt,
        start: ({ settleBeforeProbes, idle = ms => ms, local = false } = {}) => waitForKeyboardGuest(name, local ? localEnv : env, {
            run, local, settleBeforeProbes, now: () => elapsed, wait: ms => { elapsed += ms },
            sample: () => ({ count: 3, idle: idle(elapsed), total: elapsed * 3 }),
        }),
    }
}

const stalled = Object.assign(new Error('private details'), {
    code: 'ETIMEDOUT',
    stdout: JSON.stringify({ devices: { 'com.apple.CoreSimulator.SimRuntime.iOS-26-5': [target] } }),
})

test('the local command refuses to start without the simulator and build locks', () => {
    const script = fileURLToPath(new URL('./keyboard-ready.mjs', import.meta.url))
    const result = spawnSync(process.execPath, [script, name, 'local'], { env: {}, encoding: 'utf8' })
    assert.equal(result.status, 1)
    assert.match(result.stderr, /both locks/)
    assert.equal(result.stdout, '')
})

test('a local keyboard run waits for three quick guest reads and skips hosted CPU sampling', async () => {
    const guest = fixture([200, 300, 3500, 200, 300, 400])
    const result = await guest.start({ local: true, idle: () => assert.fail('unexpected host sample') })
    assert.deepEqual(result, { guestMs: 24_900 })
    assert.equal(guest.probes.length, 6)
    assert.equal(guest.listedAt.at(-1), 24_900)
})

test('the final local identity check must match and finish within the guest budget', async () => {
    const changed = fixture([100, 100, 100], n => n === 3 ? { ...target, name: 'other' } : target)
    await assert.rejects(changed.start({ local: true }), /identity changed/)
    const late = fixture([100, 100, 100], undefined, [119_000, 119_000, 119_000, 54_700])
    await assert.rejects(late.start({ local: true }), /readiness timed out/)
    assert.equal(late.budgets.at(-1), 54_700)
})

test('local probes require both locks and one isolated guest and cannot replace hosted checks', async () => {
    const unexpected = () => assert.fail('unexpected probe')
    const options = { local: true, run: unexpected, sample: unexpected, wait: unexpected }
    for (const key of Object.keys(localEnv).filter(key => key.startsWith('TETHER_'))) {
        await assert.rejects(waitForKeyboardGuest(name, { ...localEnv, [key]: '' }, options), /both locks/)
    }
    await assert.rejects(waitForKeyboardGuest(name, env, options), /both locks/)
    await assert.rejects(waitForKeyboardGuest(name, localEnv, { ...options, settleBeforeProbes: true }), /both locks/)
})

test('a staged build waits for spare CPU before listing a busy guest and checks again after the probes', async () => {
    const busy = ms => ms < 600_000 ? stalled : 0
    const guest = fixture([100, 100, 100], undefined, [busy, busy])
    const result = await guest.start({ settleBeforeProbes: true, idle: ms => Math.max(0, ms - 600_000) })
    assert.deepEqual(result, { guestMs: 8300, hostMs: 25_000 })
    assert.deepEqual(guest.listedAt, [625_000, 629_100, 633_200, 658_300])
    assert.deepEqual(guest.probes, [15_000, 15_000, 15_000])
})

test('the staged host must leave time for five new CPU samples before any guest command', async () => {
    const guest = fixture([100, 100, 100])
    await assert.rejects(guest.start({
        settleBeforeProbes: true, idle: ms => Math.max(0, ms - 1_150_000),
    }), /No spare CPU/)
    assert.deepEqual(guest.listedAt, [])
    assert.deepEqual(guest.probes, [])
})

test('both staged CPU checks share twenty minutes independently of the guest clock', async () => {
    const idle = ms => Math.max(0, ms - 1_145_000)
    const ready = fixture([100, 100, 100])
    assert.deepEqual(await ready.start({ settleBeforeProbes: true, idle }), { guestMs: 8300, hostMs: 25_000 })
    assert.equal(ready.listedAt.at(-1), 1_203_300)

    // One busy interval after the probes puts the fifth spare sample exactly at the deadline.
    const late = fixture([100, 100, 100])
    await assert.rejects(late.start({
        settleBeforeProbes: true,
        idle: ms => idle(Math.min(ms, 1_178_300)) + Math.max(0, ms - 1_183_300),
    }), /No spare CPU/)
    assert.equal(late.probes.length, 3)
    assert.equal(late.listedAt.length, 3)
})

test('staged CPU checks never grant a third listing after two inventory timeouts', async () => {
    const guest = fixture([], undefined, [stalled, stalled])
    await assert.rejects(guest.start({ settleBeforeProbes: true }), /^Error: Simulator inventory timed out$/)
    assert.deepEqual(guest.listedAt, [25_000, 149_000])
    assert.deepEqual(guest.budgets, [120_000, 120_000])
    assert.deepEqual(guest.probes, [])
})

test('a timed-out listing must be replaced before the first probe, within the original budget', async () => {
    const guest = fixture([100, 100, 100], undefined, [stalled])
    assert.deepEqual(await guest.start(), { guestMs: 132_300, hostMs: 25_000 })
    assert.deepEqual(guest.budgets, Array(5).fill(120_000))
    assert.deepEqual(guest.probes, [15_000, 15_000, 15_000])
})

test('an inventory timeout breaks a run of quick responses', async () => {
    const guest = fixture(Array(5).fill(100), undefined, [0, 0, stalled])
    assert.deepEqual(await guest.start(), { guestMs: 140_500, hostMs: 25_000 })
    assert.equal(guest.probes.length, 5)
    assert.equal(guest.budgets.length, 7)
})

test('only one fresh listing after a timeout, even across successful probes', async () => {
    const guest = fixture([100], undefined, [stalled, 0, stalled])
    await assert.rejects(guest.start(), error => {
        assert.equal(error.code, 'ETIMEDOUT')
        assert.equal(error.message, 'Simulator inventory timed out')
        assert.equal(error.stdout, undefined)
        assert.equal(error.cause, undefined)
        return true
    })
    assert.equal(guest.budgets.length, 3)
    assert.equal(guest.probes.length, 1)
})

test('a stalled listing cannot authorize a probe or replace the original device set', async () => {
    for (const change of [{ name: 'other' }, { state: 'Shutdown' }, { dataPath: `/tmp/other/${id}/data` }]) {
        const guest = fixture([100], n => n ? { ...target, ...change } : target, [0, stalled])
        await assert.rejects(guest.start(), /identity changed|Booted|set changed/)
        assert.equal(guest.budgets.length, 3)
        assert.equal(guest.probes.length, 1)
    }
})

test('a fresh read cannot restart the guest clock or dispatch at its deadline', async () => {
    const guest = fixture([100, 100], undefined, [119_000, 119_000, stalled, 49_800])
    await assert.rejects(guest.start(), /readiness timed out/)
    assert.deepEqual(guest.budgets, [120_000, 120_000, 120_000, 49_800])
    assert.equal(guest.probes.length, 2)
})

test('a timeout on the last short read cannot start another inventory', async () => {
    const guest = fixture([100, 100, 1000], undefined, [119_000, 119_000, 119_000, stalled])
    await assert.rejects(guest.start(), /readiness timed out/)
    assert.deepEqual(guest.budgets, [120_000, 120_000, 120_000, 49_800])
    assert.equal(guest.probes.length, 3)
})

test('an unrelated error, malformed JSON or a late listing stops without another read', async () => {
    for (const fault of [new Error('private details'), 'private details', 120_000]) {
        const guest = fixture([], undefined, [fault])
        await assert.rejects(guest.start(), /^Error: (Cannot read simulator inventory|Simulator inventory timed out)$/)
        assert.equal(guest.budgets.length, 1)
        assert.equal(guest.probes.length, 0)
    }
})

test('a timeout on the final identity check after the CPU wait is terminal', async () => {
    const guest = fixture([100, 100, 100], undefined, [0, 0, 0, stalled])
    await assert.rejects(guest.start(), /^Error: Simulator inventory timed out$/)
    assert.equal(guest.budgets.length, 4)
    assert.equal(guest.probes.length, 3)
})

test('a slow guest or a probe timeout resets the three consecutive responses', async () => {
    const timeout = Object.assign(new Error(), { code: 'ETIMEDOUT' })
    const guest = fixture([200, 300, 1000, 600, timeout, 500, 700, 800])
    assert.deepEqual(await guest.start(), { guestMs: 7 * 4000 + 4100, hostMs: 25_000 })
    assert.equal(guest.probes.length, 8)
})

test('no probes without one selected test device under both locks on a hosted runner', async () => {
    for (const key of Object.keys(env)) {
        for (const settleBeforeProbes of [false, true]) {
            const unexpected = () => assert.fail('no host or guest checks before validating the locks')
            await assert.rejects(waitForKeyboardGuest(name, { ...env, [key]: '' }, {
                settleBeforeProbes, run: unexpected, sample: unexpected, wait: unexpected,
            }), /both locks/)
        }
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

test('a fractional host budget cannot shorten the fifth spare interval', async () => {
    let time = 0
    const sample = () => ({ count: 3, idle: Math.max(0, time - 5000), total: 3 * time })
    const wait = ms => { time += Math.trunc(ms) }
    await assert.rejects(waitForKeyboardHost(sample, () => time, wait, 25_999.25), /No spare CPU/)
    assert.equal(time, 25_000)
})
