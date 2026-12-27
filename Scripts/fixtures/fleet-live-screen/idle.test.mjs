import assert from 'node:assert/strict'
import test from 'node:test'
import { Screen } from './screen.mjs'

test('a late drag needs both a stable Android picture and a quiet stream', async () => {
    const screen = new Screen()
    const device = [2, 2, 2]
    const incoming = [0, 1, 0]
    const position = await screen.afterDrag(Buffer.of(1), () => Buffer.of(device.shift()), ms => {
        assert.equal(ms, 1500)
        assert.ok(incoming.length)
        screen.pictures.length += incoming.shift()
    })
    assert.deepEqual(position, Buffer.of(2))
    assert.deepEqual([device, incoming], [[], []])
})

test('stop on the first stable Android picture even if the stream missed it', async () => {
    const screen = new Screen()
    let waits = 0
    const result = await screen.afterDrag(Buffer.of(1), () => Buffer.of(2), () => { waits++ })
    assert.deepEqual(result, Buffer.of(2))
    assert.equal(waits, 2)
    assert.equal(screen.pictures.length, 0)
})

test('a lost connection or a device still moving after 15 seconds fails the drag', async t => {
    const screen = new Screen()
    let now = 0
    let capture = 1
    t.mock.method(performance, 'now', () => now)
    await assert.rejects(screen.afterDrag(Buffer.of(0), () => Buffer.of(capture++), ms => { now += ms }), /did not settle/)
    assert.equal(now, 15_000)
    await assert.rejects(screen.afterDrag(Buffer.of(0), () => Buffer.of(0), () => { screen.closed = true }), /socket ended/)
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

test('the launcher and drawer must match Android twice despite a moving clock or late swipe', async t => {
    const screen = new Screen()
    let now = 0
    t.mock.method(performance, 'now', () => now)
    const wait = ms => { now += ms; screen.pictures.length++ }
    const home = Buffer.from([0, 0, 80, 80])
    const clock = Buffer.from([1, 0, 80, 80])
    const drawer = Buffer.from([60, 60, 10, 10])
    const android = [home, clock, clock, drawer, drawer, drawer]
    const stream = [home, home, home, home, drawer, drawer]
    const sample = before => screen.dashboardPicture(() => android.shift(), () => stream.shift(), before, wait)
    const first = await sample()
    assert.deepEqual(first, { device: clock, shown: home })
    assert.deepEqual(await sample(first), { device: drawer, shown: drawer })
    assert.equal(now, 4000)
    assert.deepEqual([android, stream], [[], []])
})

test('one moving display, blank pictures, a transient match and a closed dashboard fail', async t => {
    const screen = new Screen()
    let now = 0
    t.mock.method(performance, 'now', () => now)
    const home = Buffer.from([10, 10, 80, 80])
    const drawer = Buffer.from([40, 40, 10, 10])
    const before = { device: home, shown: home }
    const blank = Buffer.alloc(4)
    for (const [device, shown] of [[home, home], [drawer, home], [home, drawer], [blank, blank], [drawer, null]]) {
        now = 0
        const attempt = screen.dashboardPicture(() => device, () => shown ?? (now % 2000 === 0 ? drawer : home),
            before, ms => { now += ms })
        await assert.rejects(attempt, /No matching drawer/)
        assert.equal(now, 15_000)
    }
    screen.closed = true
    await assert.rejects(screen.dashboardPicture(() => home, () => home), /socket ended/)
})
