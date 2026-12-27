import assert from 'node:assert/strict'
import test from 'node:test'
import { Screen } from './screen.mjs'

test('a late drag needs both a stable Android picture and a quiet stream', async () => {
    const screen = new Screen()
    const device = [2, 2, 2]
    const incoming = [0, 1, 0]
    const position = await screen.settled(Buffer.of(1), () => Buffer.of(device.shift()), { wait(ms) {
        assert.equal(ms, 1500)
        assert.ok(incoming.length)
        screen.pictures.length += incoming.shift()
    } })
    assert.deepEqual(position, Buffer.of(2))
    assert.deepEqual([device, incoming], [[], []])
})

test('stop on the first stable Android picture even if the stream missed it', async () => {
    const screen = new Screen()
    let waits = 0
    const result = await screen.settled(Buffer.of(1), () => Buffer.of(2), { wait() { waits++ } })
    assert.deepEqual(result, Buffer.of(2))
    assert.equal(waits, 2)
    assert.equal(screen.pictures.length, 0)
})

test('a lost connection or a device still moving after 15 seconds fails the drag', async t => {
    const screen = new Screen()
    let now = 0
    let capture = 1
    t.mock.method(performance, 'now', () => now)
    await assert.rejects(screen.settled(Buffer.of(0), () => Buffer.of(capture++), { wait(ms) { now += ms } }), /did not settle/)
    assert.equal(now, 15_000)
    await assert.rejects(screen.settled(Buffer.of(0), () => Buffer.of(0), { wait() { screen.closed = true } }), /socket ended/)
})

test('wait for Android to leave the launcher even if no frame arrived during the first quiet interval', async t => {
    const screen = new Screen()
    let time = 0
    t.mock.method(performance, 'now', () => time)
    const home = Buffer.of(1)
    const options = { changed: shot => !shot.equals(home), wait(ms) { time += ms } }
    const images = [1, 1, 3, 4, 4, 9]
    const drawer = await screen.settled(home, () => Buffer.of(images.shift()), options)
    assert.deepEqual(drawer, Buffer.of(4))
    assert.deepEqual(images, [9])
    const began = time
    await assert.rejects(screen.settled(home, () => home, options), /did not settle/)
    assert.equal(time - began, 15_000)
})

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
