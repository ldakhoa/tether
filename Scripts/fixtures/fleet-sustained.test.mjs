import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { ledger, recovery, requestUsage, soft, sustained, sustainedSeconds } from './fleet-sustained.mjs'

function folder(context) {
    const directory = mkdtempSync(join(tmpdir(), 'tf-sustained-test-'))
    context.after(() => rmSync(directory, { recursive: true, force: true }))
    return directory
}

test('the sustained length is a whole number of seconds within bounds, or absent', () => {
    assert.equal(sustainedSeconds({}), 0)
    assert.equal(sustainedSeconds({ TETHER_SUSTAINED_SECONDS: '1800' }), 1800)
    for (const bad of ['', 'abc', '10', '1.5', '-60', '20000']) {
        assert.throws(() => sustainedSeconds({ TETHER_SUSTAINED_SECONDS: bad }), bad)
    }
})

test('the ledger replaces whole files, skips unusable process ids and appends one line per event', context => {
    const directory = folder(context)
    const book = ledger(directory)
    book.pids({ hub: 11, daemon: 22, emulator: NaN, agent: undefined })
    book.pids({ hub: 33, daemon: 22 })
    assert.equal(readFileSync(join(directory, 'pids.txt'), 'utf8'), 'hub 33\ndaemon 22\n')
    book.phase('sustained')
    book.clients({ waiting: 2, holding: 1 })
    book.hubView({ rows: 1, busy: 1 })
    assert.equal(readFileSync(join(directory, 'phase.txt'), 'utf8'), 'sustained\n')
    assert.equal(readFileSync(join(directory, 'clients.txt'), 'utf8'), 'waiting=2 holding=1\n')
    assert.equal(readFileSync(join(directory, 'hub-view.txt'), 'utf8'), 'rows=1 busy=1\n')
    book.event('turn_error', { message: 'one,two\nthree' })
    book.event('sustained_done', { turns: 3 })
    const lines = readFileSync(join(directory, 'events.csv'), 'utf8').trim().split('\n')
    assert.equal(lines.length, 2)
    assert.match(lines[0], /^\d{4}-.*Z,turn_error,message=one two three$/)
    assert.deepEqual(readdirSync(directory).filter(name => name.endsWith('.new')), [])
})

test('recovery reports when the hub shows the device free and keeps trying until a take succeeds', async () => {
    let time = 0
    const rows = [[], [{ name: 'phone', busy: true, state: 'booted' }], [{ name: 'phone', busy: false, state: 'booted' }],
        [{ name: 'phone', busy: false, state: 'booted' }]]
    let attempts = 0
    const result = await recovery({
        name: 'phone', pause: 0, now: () => (time += 100),
        rows: async () => rows.shift() ?? rows.at(-1) ?? [{ name: 'phone', busy: false, state: 'booted' }],
        take: async () => (++attempts === 2 ? { watchUrl: 'x' } : undefined),
    })
    assert.equal(attempts, 2)
    assert.ok(result.freeMs > 0 && result.takenMs > result.freeMs)
    await assert.rejects(recovery({ name: 'phone', pause: 0, timeoutMs: 500, now: () => (time += 400),
        rows: async () => [{ name: 'phone', busy: true, state: 'booted' }], take: async () => undefined }), /did not come back/)
})

test('clients take turns, a refused wait is counted, and nobody holds the device when time is up', async context => {
    const directory = folder(context)
    const book = ledger(directory)
    let holder
    const log = []
    const client = name => ({
        name,
        call: async (sessionId, tool) => {
            log.push(name + ':' + tool)
            if (tool === 'connect_device') {
                if (holder) return { error: 'queue wait expired' }
                holder = name
                return { watchUrl: 'http://hub/watch#' + name }
            }
            if (tool === 'disconnect_device') {
                assert.equal(holder, name)
                holder = undefined
            }
            return {}
        },
    })
    // The fake clock steps 400 ms whenever the time is read, so each client gets a few turns.
    let time = 0
    const now = () => (time += 400)
    const summary = await sustained({
        seconds: 60, clients: [client('a'), client('b')], target: { sessionId: 's', revision: 'r' }, ledger: book, now, sleep: async () => {},
        watch: async (url, sample, during) => {
            let steps = 0
            await during(() => steps++)
            sample.additionalFrames = 2
            return 100
        },
    })
    assert.ok(summary.turns >= 2 && summary.errors === 0)
    assert.equal(holder, undefined)
    assert.ok(log.includes('a:tap') && log.some(entry => entry.endsWith(':swipe')) && log.some(entry => entry.endsWith(':query_ui_tree')))
    assert.equal(readFileSync(join(directory, 'clients.txt'), 'utf8'), 'waiting=0 holding=0\n')
    assert.match(readFileSync(join(directory, 'events.csv'), 'utf8'), /sustained_done/)
})

test('a refused or lost reply becomes an error value instead of ending the run', async () => {
    const reply = soft(async (sessionId, name, fields, failure, timeout) => {
        assert.deepEqual([sessionId, name, fields, failure, timeout], ['s', 'tap', { x: 1 }, false, 50])
        return { ok: true }
    })
    assert.deepEqual(await reply('s', 'tap', { x: 1 }, 50), { ok: true })
    const refused = await soft(async () => { throw new Error('connect_device: already in use' + 'x'.repeat(500)) })('s', 'connect_device')
    assert.match(refused.error, /^connect_device: already in use/)
    assert.ok(refused.error.length <= 200)
})

test('ten requests agree with booking usage by pool, platform and outcome', () => {
    // The same counts as the hub fixture. Its extra historical refusal carries no request ID.
    const mobile = { client: 'one', pool: 'mobile', platform: 'ios' }
    const lab = { client: 'one', pool: 'lab', platform: 'android' }
    const rows = [
        { ...mobile, request: 0, outcome: 'declined' },
        { ...mobile, request: 0, stage: 'worker-report' },
        { ...mobile, request: 0, stage: 'pending' },
        ...Array.from({ length: 5 }, (_, n) => ({ ...mobile, platform: n === 1 ? 'iPadOS' : 'iOS',
            request: n, outcome: 'ended', granted: true,
            first_reply_failed: n === 0, request_success_ms: (n + 1) * 500 + (n === 0 ? 25 : 0),
            cleanup: 'confirmed', cleanup_ms: (n + 1) * 25,
            device_ms: 60_000, grant_ms: n * 100, request_reply_ms: (n + 1) * 500, first_frame_ms: (n + 1) * 100 })),
        { ...mobile, request: 0, outcome: 'expired', granted: true, device_ms: 100 },
        { ...lab, platform: 'Android', request: 5, outcome: 'expired', granted: true, device_ms: 15_000, cleanup: 'observed' },
        { ...lab, request: 6, outcome: 'cancelled', granted: true, device_ms: 5_000, cleanup: 'unconfirmed' },
        { ...lab, request: 7, outcome: 'declined' },
        { ...lab, request: 7, outcome: 'declined' },
        { ...lab, request: 8, outcome: 'declined' },
        { ...lab, request: 8, outcome: 'queue-expired', queued: true },
        { ...lab, request: 9, outcome: 'cancelled-before-grant', queued: true },
    ]
    for (const [by, name] of [['pool', 'mobile'], ['platform', 'ios'], ['outcome', 'ended']]) {
        const { total, groups } = requestUsage(rows, by)
        assert.deepEqual([total.requests, total.bookings, total.refusals, total.expired, total.missing_frames, total.device_ms],
            [10, 7, 2, 2, 2, 320_000])
        assert.deepEqual([total.failed_first_replies, total.unknown_first_replies, total.cleanup_confirmed,
            total.release_observed, total.cleanup_pending, total.cleanup_unconfirmed], [1, 0, 5, 1, 0, 1])
        const group = groups.find(group => group.key === name)
        assert.equal(group.requests, 5)
        assert.equal(group.grant_ms.samples, 5) // The zero observation counts.
        assert.deepEqual([group.request_reply_ms.samples, group.request_reply_ms.p50, group.request_reply_ms.p90], [5, 1500, 2500])
        assert.deepEqual([group.request_success_ms.samples, group.request_success_ms.p50, group.request_success_ms.p90], [5, 1500, 2500])
        assert.deepEqual([group.cleanup_ms.samples, group.cleanup_ms.p50, group.cleanup_ms.p90], [5, 75, 125])
        assert.deepEqual([group.first_frame_ms.samples, group.first_frame_ms.p50, group.first_frame_ms.p90], [5, 300, 500])
        assert.equal(groups.reduce((sum, group) => sum + group.requests, 0), 10)
        if (by === 'platform') assert.equal(groups.find(row => row.key === 'android').requests, 5)
    }
    const sparse = requestUsage(rows.filter(row => row.request !== 4)).total.request_reply_ms
    assert.deepEqual([sparse.samples, sparse.p50, sparse.p90], [4, null, null])
    const unknown = requestUsage([{ ...mobile, request: 11, granted: true, outcome: 'ended',
        device_ms: 10, request_reply_ms: 0, cleanup: 'observed', cleanup_ms: 1 }]).total
    assert.deepEqual([unknown.unknown_first_replies, unknown.request_success_ms.samples, unknown.cleanup_ms.samples], [1, 0, 0])
})

test('the ten worker grants and the separate retirement notices agree with the hub', () => {
    const rows = ['cold_started', 'cold', 'cold', 'warm_avd', 'warm_avd', 'warm_container',
        'warm_x86sim', 'warm_x86sim', undefined, 'future'].map((worker_start, request) => ({
        worker_start, request, client: 'one', pool: 'mobile', platform: request < 6 ? 'android' : 'ios',
        outcome: 'ended', granted: true, device_ms: 60_000,
    }))
    rows.push(rows[0], { ...rows[1], worker_start: 'cold_started' }, { ...rows[0], request: 10, outcome: undefined })
    const notices = [0, 20, 60, 80, 120, undefined, undefined].map((unused_warm_ms, n) => ({
        generation: 'worker-' + n, worker_claimed: Number(n === 5), unused_warm_ms,
    }))
    notices.push(notices[2], { worker_claimed: 0, unused_warm_ms: 900 })
    for (const by of ['pool', 'platform', 'outcome']) {
        const { total, groups } = requestUsage(rows, by, notices)
        assert.deepEqual([total.bookings, total.cold_grants, total.cold_starts, total.warm_avd_hits,
            total.warm_container_hits, total.warm_x86sim_hits, total.unknown_worker_starts], [10, 3, 1, 2, 1, 2, 2])
        assert.deepEqual(total.idle, { retirements: 8, unclassified: 1, unused_ms: 280,
            duration_ms: { samples: 5, p50: 60, p90: 120, p95: 120, max: 120 } })
        assert.ok(groups.every(row => !('idle' in row)))
    }
    const sparse = requestUsage([], 'pool', notices.slice(0, 4)).total.idle
    assert.deepEqual([sparse.duration_ms.samples, sparse.duration_ms.p90, sparse.unused_ms], [4, null, 160])
    assert.equal(requestUsage([]).total.idle.unused_ms, null)
})

test('a failed watch retains its grant and a client timeout has no zero-time sample', async context => {
    const directory = folder(context)
    let now = 0, calls = 0, releases = 0
    const call = async (_session, tool) => {
        if (tool === 'connect_device') {
            if (++calls === 7) {
                now = 100_000
                return { timedOut: true }
            }
            now += [0, 100, 200, 300, 400, 600][calls - 1]
            return { watchUrl: 'synthetic' }
        }
        if (tool === 'disconnect_device') releases++
        return {}
    }
    const summary = await sustained({ seconds: 90, clients: [{ name: 'one', call }], target: {}, ledger: ledger(directory),
        now: () => now, sleep: async ms => { now += ms },
        watch: async (_, sample, during) => {
            if (calls === 6) return undefined
            now += 50
            sample.received = now
            await during(() => {})
            return 1
        },
    })
    assert.deepEqual([summary.requests, summary.bookings, summary.turns, summary.errors, summary.expired, releases], [7, 6, 5, 1, 1, 6])
    assert.deepEqual([summary.grantSamples, summary.grantMedianMs, summary.grantP90Ms], [6, 200, 600])
    assert.deepEqual([summary.replySamples, summary.requestReplyMedianMs, summary.requestReplyP90Ms], [5, 250, 450])
    assert.deepEqual([summary.missingFrames, summary.frameSamples, summary.firstFrameP90Ms], [1, 5, 50])
    const events = readFileSync(join(directory, 'events.csv'), 'utf8').split('\n').filter(line => line.includes(',request_finished,'))
    assert.equal(events.length, 7)
    assert.match(events[5], /outcome=failed,grant_ms=600,first_frame_ms=,request_reply_ms=,/)
    assert.match(events[6], /outcome=connection-timeout,grant_ms=,/)
})
