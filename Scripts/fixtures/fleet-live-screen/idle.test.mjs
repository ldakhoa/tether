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

test('an incoming frame during Android capture starts a new quiet interval', async t => {
    const screen = new Screen()
    let now = 0
    const budgets = []
    t.mock.method(performance, 'now', () => now)
    const position = await screen.afterDrag(Buffer.of(2), async remaining => {
        budgets.push(remaining())
        now += 200
        if (budgets.length === 1) screen.pictures.push({})
        return Buffer.of(2)
    }, ms => {
        assert.equal(ms, 1500)
        now += ms
    })
    assert.deepEqual(position, Buffer.of(2))
    assert.deepEqual(budgets, [13_500, 11_800])
})

test('a socket that ends during the independent drag capture never settles', async () => {
    for (const flag of ['closed', 'ended']) {
        const screen = new Screen()
        await assert.rejects(screen.afterDrag(Buffer.of(2), async () => {
            screen[flag] = true
            return Buffer.of(2)
        }, () => {}), /socket ended/)
    }
})

test('a late or incomplete drag capture cannot pass or extend the comparison', async t => {
    let now = 0
    t.mock.method(performance, 'now', () => now)
    for (const mode of ['late', 'expired', 'killed']) {
        now = 0
        const screen = new Screen()
        let calls = 0
        await assert.rejects(screen.afterDrag(Buffer.of(1), async remaining => {
            calls++
            now = 15_001
            if (mode === 'expired') remaining()
            if (mode === 'killed') throw Object.assign(new Error('timeout'), { killed: true })
            return Buffer.of(1)
        }, ms => { now += ms }), /did not settle after a drag within 15 s .*0 complete/)
        assert.equal(calls, 1)
    }
    const failure = new Error('capture failed')
    await assert.rejects(new Screen().afterDrag(Buffer.of(1), async () => { throw failure }, () => {}), failure)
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

test('dashboard reads let a pending JPEG arrive before the display sample, inside one shared budget', async t => {
    const screen = new Screen()
    let now = 0
    t.mock.method(performance, 'now', () => now)
    const before = Buffer.from([0, 80])
    const drawer = Buffer.from([80, 0])
    const budgets = []
    screen.pictures.push(before)
    const capture = async remaining => {
        budgets.push(remaining?.())
        now += 2800
        await new Promise(resolve => setImmediate(() => {
            screen.pictures.push(drawer)
            resolve()
        }))
        budgets.push(remaining?.())
        now += 900
        return drawer
    }
    const display = async remaining => {
        budgets.push(remaining?.())
        now += 500
        return screen.pictures.at(-1)
    }
    const result = await screen.dashboardPicture(capture, display, { device: before, shown: before }, ms => {
        assert.equal(ms, 1000)
        now += ms
    })
    assert.deepEqual(result, { device: drawer, shown: drawer })
    assert.deepEqual(budgets, [15_000, 12_200, 11_300, 9800, 7000, 6100])
    assert.equal(now, 9400)
})

test('one in-time launcher match and a late second decode cannot pass', async t => {
    const screen = new Screen()
    let now = 0
    t.mock.method(performance, 'now', () => now)
    const launcher = Buffer.from([0, 80])
    const capture = () => { now += 6000; return launcher }
    const display = () => { now += 1001; return launcher }
    await assert.rejects(screen.dashboardPicture(capture, display, undefined, ms => { now += ms }), error => {
        assert.match(error.message, /No matching launcher within 15 s/)
        assert.match(error.message, /1 complete, 1 matching/)
        assert.match(error.message, /dashboard decode/)
        return true
    })
})

test('a changing launcher fails despite a perfect match in every individual sample', async t => {
    const screen = new Screen()
    let now = 0
    t.mock.method(performance, 'now', () => now)
    const frame = () => now % 2000 ? Buffer.from([0, 80]) : Buffer.from([1, 81])
    await assert.rejects(screen.dashboardPicture(frame, frame, undefined, ms => { now += ms }), error => {
        assert.match(error.message, /15 complete, 15 matching/)
        assert.match(error.message, /previous 1\.0, 1\.0/)
        assert.match(error.message, /movement n\/a/)
        return true
    })
    assert.equal(now, 15_000)
})

test('dashboard closure during either read cannot certify a stable pair', async () => {
    for (const read of ['device', 'dashboard']) {
        const screen = new Screen()
        let pair = 0
        const frame = source => {
            if (pair === 1 && read === source) screen.closed = true
            return Buffer.from([0, 80])
        }
        await assert.rejects(screen.dashboardPicture(() => frame('device'), () => frame('dashboard'), undefined,
            () => { pair++ }), /dashboard socket ended/)
    }
})

test('a slow capture cannot spend the dashboard budget twice and read errors are final', async t => {
    const screen = new Screen()
    let now = 0
    t.mock.method(performance, 'now', () => now)
    const noMore = () => assert.fail('unexpected read or wait')
    await assert.rejects(screen.dashboardPicture(remaining => {
        now += remaining()
        remaining()
    }, noMore, undefined, noMore), /0 complete, 0 matching, 0 new pictures, ended during Android capture/)
    assert.equal(now, 15_000)
    await assert.rejects(screen.dashboardPicture(() => { throw new Error('unreadable screenshot') },
        noMore, undefined, noMore), /unreadable screenshot/)
})

test('the exact spread, gap and movement boundaries still fail', async t => {
    const screen = new Screen()
    let now = 0
    t.mock.method(performance, 'now', () => now)
    const grey = (...numbers) => Buffer.from(numbers)
    const home = { device: grey(0, 80), shown: grey(0, 80) }
    for (const [device, shown, before] of [
        [grey(0, 6), grey(0, 6)],
        [grey(0, 80), grey(6, 86)],
        [grey(5, 85), grey(6, 86), home],
        [grey(6, 86), grey(5, 85), home],
    ]) {
        now = 0
        await assert.rejects(screen.dashboardPicture(() => device, () => shown, before, ms => { now += ms }),
            /15 complete, 0 matching/)
        assert.equal(now, 15_000)
    }
})
