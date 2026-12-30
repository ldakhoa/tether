import assert from 'node:assert/strict'
import test from 'node:test'
import { monitorRunner, PS_TIMEOUT_MS, readProcesses, sampleWindow } from './fleet-resources.mjs'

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

function observe(initial, final) {
    let tick
    let time = 0
    const end = monitorRunner({
        read: () => time ? final() : initial,
        now: () => time,
        schedule: (fn, interval) => {
            assert.equal(interval, 1000)
            tick = fn
            return { unref() {} }
        },
    })
    time = 1000
    tick()
    time = 6000
    tick()
    time = 11600
    return end()
}

test('runner context includes the final stall and aggregate busy CPU across cores', () => {
    const core = (user, idle) => ({ model: 'private', times: { user, sys: 0, irq: 0, nice: 0, idle } })
    assert.deepEqual(observe([core(10, 20), core(20, 10)], () => [core(60, 70), core(120, 10)]), {
        elapsedMs: 11600, samples: 2, maxGapMs: 5600, maxGapEndMs: 11600, gapsOver5s: 1,
        cores: 2, hostBusyPercent: 75,
    })
})

test('missing, reset or changing CPU counters never mask the suite outcome', () => {
    const core = { times: { user: 100, sys: 0, irq: 0, nice: 0, idle: 20 } }
    for (const read of [() => [], () => [core], () => [core, core], () => [{}],
        () => [{ times: { ...core.times, user: 1, idle: 150 } }], () => { throw Error('private') }]) {
        assert.deepEqual(observe([core], read), {
            elapsedMs: 11600, samples: 2, maxGapMs: 5600, maxGapEndMs: 11600, gapsOver5s: 1,
        })
    }
})

test('only a Mac can sample a real process table', { skip: process.platform === 'darwin' }, async () => {
    await assert.rejects(sampleWindow({ hub }), /Darwin ps is required/)
})

const fakeTable = (cpu, rss) => `21 1 0:0${cpu}.00 ${rss}\n`

test('a window waits for a slow process table without blocking the event loop', async () => {
    let ticks = 0
    const timer = setInterval(() => ticks++, 5)
    let calls = 0
    const read = async pids => {
        assert.equal(pids, '21')
        await new Promise(resolve => setTimeout(resolve, 30))
        return fakeTable(calls++ ? 1 : 0, 4096 + calls)
    }
    try {
        const result = await sampleWindow({ hub }, undefined, { read, interval: 0 })
        assert.equal(calls, 11)
        assert.equal(result.hub.cpuMs, 1000)
        assert.equal(result.hub.rssKiB.length, 11)
        assert.ok(ticks > 10, 'timers kept running while ps was pending')
    } finally {
        clearInterval(timer)
    }
})

test('a window still fails when a process disappears or the table cannot be read', async () => {
    const lost = async () => ''
    await assert.rejects(sampleWindow({ hub }, undefined, { read: lost, interval: 0 }), /unexpected|missing/)
    const broken = async () => { throw new Error('ps timed out') }
    await assert.rejects(sampleWindow({ hub }, undefined, { read: broken, interval: 0 }), /ps timed out/)
    let polled = 0
    const stopping = () => { if (++polled === 3) throw new Error('watch closed') }
    await assert.rejects(sampleWindow({ hub }, stopping, { read: async () => fakeTable(0, 4096), interval: 0 }), /watch closed/)
})

test('ps may take far longer than two seconds on a loaded Mac before a window gives up', () => {
    assert.ok(PS_TIMEOUT_MS >= 20000)
})
