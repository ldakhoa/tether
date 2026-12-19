import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { ledger, recovery, soft, sustained, sustainedSeconds } from './fleet-sustained.mjs'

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
