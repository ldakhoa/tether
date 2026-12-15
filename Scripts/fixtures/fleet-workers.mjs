// Two real disposable workers on one physical Mac. The test stops at
// two, with an independent private home and host credential for each.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, statfsSync } from 'node:fs'
import { join } from 'node:path'
import { gone, guestPID } from './fleet-host-loss.mjs'
import { sampleWindow } from './fleet-resources.mjs'

function pressure() {
    return Number(execFileSync('/usr/sbin/sysctl', ['-n', 'kern.memorystatus_vm_pressure_level'],
        { encoding: 'utf8', timeout: 2000 }))
}

export function checkRoom(directory, warm) {
    if (warm) assert.equal(pressure(), 1, 'two-worker test requires normal host memory pressure before each start')
    else assert.ok([1, 2].includes(pressure()), 'cannot safely create a stopped AVD')
    const { bavail, bsize } = statfsSync(directory)
    assert.ok(bavail * bsize >= 12 * 2 ** 30, 'two-worker test requires 12 GiB free')
}

export async function parallelWorkers({ directory, warm, account, startDaemon, captureAgent, left, devices,
    hub, daemon, until, watchFrame, confirmLocalRetirement, progress }) {
    const one = await captureAgent()
    const first = await one.call(left.sessionId, 'connect_device', { revision: left.revision })
    const neighbor = await account({ action: 'token', name: 'Neighbor', host: true, write: false })
    checkRoom(directory, warm)
    const secondHost = startDaemon(neighbor, 'neighbor', join(directory, 'neighbor.sock'))
    const state = warm ? 'booted' : 'shutdown'
    const right = await until('neighbor worker', async () => {
        assert.equal(secondHost.exitCode, null)
        assert.ok([1, 2].includes(pressure()))
        return (await devices()).find(row => row.host === 'Neighbor' && row.state === state)
    }, 900)
    assert.notEqual(left.sessionId, right.sessionId)
    assert.notEqual(left.name, right.name)
    assert.ok(right.capabilities.includes('single_use'))
    const home = join(directory, 'neighbor', 'FleetAVDs')
    assert.ok(existsSync(join(home, right.name + '.ini')))
    const two = await captureAgent({ newToken: true })
    assert.match(await two.call(left.sessionId, 'connect_device', { revision: left.revision }, true), /already in use/)
    const second = await two.call(left.sessionId, 'connect_device', {
        revision: left.revision, waitSeconds: 5,
        alternatives: [{ sessionId: right.sessionId, revision: right.revision }],
    })
    assert.equal(second.sessionId, right.sessionId)
    assert.notEqual(first.watchUrl, second.watchUrl)
    const leftGuest = warm ? guestPID(daemon.pid, left.name) : undefined
    const rightGuest = warm ? guestPID(secondHost.pid, right.name) : undefined
    if (warm) {
        assert.notEqual(leftGuest, rightGuest)
        const result = await watchPair(first, second, watchFrame, {
            hub, left: daemon, right: secondHost, one: one.agent, two: two.agent,
            leftGuest: { pid: leftGuest, expectedParent: daemon.pid },
            rightGuest: { pid: rightGuest, expectedParent: secondHost.pid },
        }, sampleWindow, pressure, process.env.TETHER_TEST_TWO_WORKER_WINDOWS)
        progress('Two-worker resources ' + JSON.stringify(result))
    }
    const rows = await devices()
    assert.equal(rows.length, 2)
    for (const target of [left, right]) {
        assert.ok(rows.some(row => row.sessionId === target.sessionId && row.revision === target.revision && row.state === state && row.busy))
    }
    await one.call(left.sessionId, 'disconnect_device')
    await confirmLocalRetirement()
    if (warm) {
        assert.ok(gone(leftGuest))
        assert.equal(guestPID(secondHost.pid, right.name), rightGuest)
    }
    const remaining = await devices()
    assert.ok(remaining.some(row => row.sessionId === right.sessionId && row.revision === right.revision
        && row.state === state && row.busy))
    if (warm) assert.ok(await watchFrame(second.watchUrl))
    await two.call(right.sessionId, 'disconnect_device')
    await until('neighbor retirement', () => secondHost.exitCode !== null, 900)
    await secondHost.done
    assert.equal(secondHost.exitCode, 0)
    if (warm) assert.ok(gone(rightGuest))
    assert.match(secondHost.output, /"event"\s*:\s*"retired"/)
    assert.ok(!existsSync(home))
    await until('both workers gone', async () => (await devices()).length === 0)
    one.agent.stdin.end()
    two.agent.stdin.end()
    progress('Pinned refusal, alternate grant and independent retirement verified for two ' + state + ' devices')
}

export async function watchPair(first, second, watchFrame, processes, sample = sampleWindow, readPressure = pressure, windows = '1') {
    assert.match(windows, /^[1-6]$/, 'use 1 to 6 consecutive two-worker windows')
    const samples = [{}, {}]
    const levels = []
    // Begin only after both first PNGs. Preserve separate CPU deltas for
    // early boot activity and the quieter windows that may follow.
    const measure = async () => {
        const results = []
        const verify = () => {
            for (const check of checks) check()
            levels.push(readPressure())
            assert.ok([1, 2].includes(levels.at(-1)), 'memory pressure unsafe')
        }
        for (let i = 0; i < Number(windows); i++) results.push(await sample(processes, verify))
        const [first, ...later] = results
        return later.length ? { ...first, later } : first
    }
    const both = Promise.withResolvers()
    const checks = []
    const observe = check => {
        checks.push(check)
        if (checks.length === 2) both.resolve(measure())
        return both.promise
    }
    try {
        await Promise.all([watchFrame(first.watchUrl, samples[0], observe), watchFrame(second.watchUrl, samples[1], observe)])
    } finally {
        // Release an already connected viewer if its sibling never got a frame.
        both.resolve()
    }
    const frames = samples.map(({ width, height, additionalFrames }) => ({ width, height, additionalFrames }))
    return { levels, frames, ...await both.promise }
}
