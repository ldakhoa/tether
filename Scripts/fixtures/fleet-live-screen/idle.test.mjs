import assert from 'node:assert/strict'
import test from 'node:test'
import { Screen } from './screen.mjs'

test('only counts idle frames when Android itself stayed still for the sample', async () => {
    const screen = new Screen()
    const device = [1, 2, 2, 2]
    const incoming = [2, 0, 3, 0, 1]
    const result = await screen.checkIdle(() => Buffer.of(device.shift()), ms => {
        assert.equal(ms, 3000)
        assert.ok(incoming.length)
        screen.pictures.length += incoming.shift()
    })
    assert.deepEqual(result, { count: 1, moved: 1 })
    assert.deepEqual([device, incoming], [[], []])
})

test('duplicate pictures of an unchanged screen fail on the first measurement', async () => {
    const screen = new Screen()
    let waits = 0
    await assert.rejects(screen.checkIdle(() => Buffer.of(1), () => {
        if (++waits === 2) screen.pictures.length += 3
    }), /3 pictures of a still screen/)
    assert.equal(waits, 2)
})

test('a closed or ended screen cannot pass as idle', async () => {
    for (const flag of ['closed', 'ended']) {
        const screen = new Screen()
        await assert.rejects(screen.checkIdle(() => Buffer.of(1), () => { screen[flag] = true }), /socket ended/)
    }
})

test('a continually changing guest cannot pass the idle check', async t => {
    const screen = new Screen()
    let now = 0
    let capture = 0
    t.mock.method(performance, 'now', () => now)
    await assert.rejects(screen.checkIdle(() => Buffer.of(capture++), ms => { now += ms }), /did not settle/)
    assert.equal(now, 30_000)
})
