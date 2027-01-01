import assert from 'node:assert/strict'
import test from 'node:test'
import { setImmediate as nextTurn } from 'node:timers/promises'
import { dashboard, pinEmulator } from './browser.mjs'
import { rawAndroid, readAndroid } from './screen.mjs'

// Exercise the actual WebDriver sequence with independent Android and browser pictures.
// A six-level change clears the drawer threshold but still fits the cross-display tolerance.
const home = Buffer.of(20, 80), drawer = Buffer.of(26, 86), boot = Buffer.of(45, 105)
const pair = (device, shown = device) => ({ device, shown })
const element = name => ({ 'element-6066-11e4-a52e-4f735466cecf': name })

function browser(t, {
    start = [pair(home)], open = [pair(drawer)], end = [pair(home)], delay = 0, refused, activity = 'launcher',
    beforeSwipe = () => 0, afterBack = () => 0, guest = () => {}, close = () => {},
} = {}) {
    const actions = [], reports = []
    let now = 0, device = 0, shown = 0
    const frame = index => {
        const samples = [start, open, end][actions.length]
        return samples[Math.min(index, samples.length - 1)]
    }
    // Concurrent reads share the same start time on this clock.
    const read = async (stage, index, budget = Infinity) => {
        if (actions.length === 1) return
        const started = now
        const elapsed = await (actions.length ? afterBack : beforeSwipe)(stage, index)
        now = Math.max(now, started + Math.min(elapsed ?? 0, budget))
        if (elapsed >= budget) throw Error('read timed out')
    }
    t.mock.method(performance, 'now', () => now)
    t.mock.method(globalThis, 'setTimeout', (done, ms) => { now += ms; done() })
    if (process.env.CHECK_WINDOWS_BROWSER === '1') {
        delete process.env.CHECK_WINDOWS_BROWSER
        t.after(() => { process.env.CHECK_WINDOWS_BROWSER = '1' })
    }
    t.mock.method(AbortSignal, 'timeout', budget => ({ budget }))
    t.mock.method(globalThis, 'fetch', async (url, { body, signal, method }) => {
        let value
        if (method === 'DELETE') close()
        const command = body && JSON.parse(body)
        if (url.endsWith('/session')) value = { sessionId: 'test' }
        if (url.endsWith('/execute/sync')) {
            const { script } = command
            if (script.includes('Last booking')) value = '1234567890-00000000-0000-4000-8000-000000000001'
            else if (script.includes('Back')) value = refused === 'button' ? null : element('back')
            else value = element('control')
        }
        if (url.endsWith('/rect')) value = { height: 640 }
        if (url.endsWith('/screenshot')) {
            const index = shown++
            await read('browser', index, signal.budget)
            value = frame(index).shown.toString('base64')
        }
        if (url.endsWith('/actions') || url.endsWith('/back/click')) {
            if (command.actions) {
                assert.equal(command.actions.length, 1)
                const [pointer] = command.actions
                assert.deepEqual(pointer.actions.map(a => a.type), ['pointerMove', 'pointerDown', 'pointerMove', 'pointerUp'])
                assert.ok(pointer.actions[0].y > pointer.actions[2].y)
                actions.push('swipe')
            } else actions.push('back')
            if (actions.at(-1) === refused) throw Error('no reply')
            device = shown = 0
        }
        return { ok: true, json: () => ({ value }) }
    })
    const until = async (label, seconds, read) => {
        const limit = now + seconds * 1000
        for (;;) {
            try {
                const answer = await read()
                if (answer) return answer
            } catch { /* The fixture retries observations within the original deadline. */ }
            if (now > limit) throw Error(label)
            now += 500
        }
    }
    const readDevice = async remaining => {
        const index = device++
        await read('android', index, remaining())
        return { pixels: frame(index).device, input: { format: 'rgba', size: '1x2' } }
    }
    const decode = async (data, input, remaining) => {
        if (input !== 'png') {
            assert.deepEqual(input, { format: 'rgba', size: '1x2' })
            await read('Android decode', device - 1, remaining())
            return data
        }
        await read('decode', shown - 1)
        if (actions.length === 2 && shown === 2) now += delay
        return data
    }
    const resumed = async () => {
        await read('activity', shown - 1)
        return activity
    }
    const run = () => dashboard({ origin: 'http://127.0.0.1', password: 'test', until,
        readDevice, decode, resumed, guest: () => guest(actions.length), say: line => reports.push(line) })
    return { run, actions, reports }
}

test('a swipe and one Back return the browser and Android to the launcher', async t => {
    const { run, actions, reports } = browser(t)
    await run()
    assert.deepEqual(actions, ['swipe', 'back'])
    assert.deepEqual(reports, [])
})

test('an Android read failure between launcher matches requires two fresh pairs before input', async t => {
    let reads = 0
    const { run, actions, reports } = browser(t, {
        beforeSwipe: (stage, index) => {
            if (stage !== 'android') return
            reads++
            if (index === 1) rawAndroid(Buffer.alloc(8))
            if (index === 2) throw Error('private output')
        },
    })
    await run()
    assert.equal(reads, 5)
    assert.equal(reports.length, 1)
    assert.match(reports[0], /launcher.*Android read 2 failed.*header 1/)
    assert.doesNotMatch(reports[0], /private output/)
    assert.deepEqual(actions, ['swipe', 'back'])
})

test('launcher failures distinguish the command and raw frame without disclosing child output', async t => {
    const short = Buffer.alloc(19)
    for (const offset of [0, 4, 8]) short.writeUInt32LE(1, offset)
    const refused = () => [process.execPath, '-e',
        'process.stderr.write("private"); process.stdout.write("output"); process.exitCode = 7']
    const { run, actions, reports } = browser(t, {
        start: [pair(home, boot)],
        beforeSwipe: (stage, index) => {
            if (stage !== 'android' || !index) return
            if (index === 1) return readAndroid(refused, {}, () => 5000)
            if (index === 2) rawAndroid(Buffer.alloc(8))
            if (index === 3) throw Object.assign(Error('private driver output'), { stage: 'adb' })
            rawAndroid(short)
        },
    })
    await assert.rejects(run(), error => {
        assert.match(error.message, /launcher.*25 s.*1 complete, 0 matching.*Android read 49 failed/)
        assert.match(error.message, /adb 1.*exit 7.*6 bytes of output, 7 bytes of diagnostics/)
        assert.match(error.message, /header 1/)
        assert.match(error.message, /size 46.*received 19 bytes, expected 20/)
        assert.doesNotMatch(error.message, /private|stderr|process\./)
        return true
    })
    assert.deepEqual(reports, [])
    assert.deepEqual(actions, [])
})

test('a browser return alone cannot close the Back check when Android disappears', async t => {
    const command = (...args) => [process.execPath, '-e',
        'process.stderr.write("adb: device \'emulator-5600\' not found\\n"); process.exitCode = 1',
        '--', '-s', 'emulator-5600', ...args]
    const { run, actions } = browser(t, {
        end: [pair(home, drawer), pair(home)],
        afterBack: (stage, index) => {
            if (stage !== 'android' || !index) return
            if (index <= 2) return readAndroid(command, {}, () => 5000)
            rawAndroid(Buffer.alloc(8))
        },
    })
    await assert.rejects(run(), error => {
        assert.match(error.message, /Back returns.*1 complete, 0 matching.*movement 0\.0, 6\.0/)
        assert.match(error.message, /transport missing 2.*header 37/)
        assert.match(error.message, /browser alone 39, last movement 0\.0/)
        assert.doesNotMatch(error.message, /5600|process|not found/)
        return true
    })
    assert.deepEqual(actions, ['swipe', 'back'])
})

test('an unpaired browser return breaks the sequence even when both comparisons around it match', async t => {
    let reads = 0
    const { run, actions, reports } = browser(t, {
        afterBack: (stage, index) => {
            if (stage !== 'android') return
            reads++
            if (index === 1) rawAndroid(Buffer.alloc(8))
        },
    })
    await run()
    assert.equal(reads, 4)
    assert.equal(reports.length, 1)
    assert.match(reports[0], /Recovered Back returns.*header 1.*browser alone 1, last movement 0\.0/)
    assert.deepEqual(actions, ['swipe', 'back'])
})

test('the first matching frame can precede a settled launcher, drawer and return', async t => {
    const { run, actions } = browser(t, { start: [pair(boot), pair(home)],
        open: [pair(home), pair(drawer)], end: [pair(drawer), pair(home)] })
    await run()
    assert.deepEqual(actions, ['swipe', 'back'])
})

for (const [name, options] of [
    ['a different activity', { activity: 'other' }],
    ['a blank device', { start: [pair(Buffer.of(22, 22), Buffer.of(18, 26))] }],
]) {
    test(name + ' cannot establish the launcher', async t => {
        const { run, actions } = browser(t, options)
        await assert.rejects(run(), /launcher.*25 s.*0 matching/)
        assert.deepEqual(actions, [])
    })
}

test('an unavailable Back button cannot trigger a second swipe', async t => {
    const { run, actions } = browser(t, { refused: 'button' })
    await assert.rejects(run(), /Back button/)
    assert.deepEqual(actions, ['swipe'])
})

for (const [name, stuck] of [['Android', pair(home, drawer)], ['browser', pair(drawer, home)]]) {
    test('a stationary ' + name + ' cannot prove a swipe', async t => {
        const { run, actions } = browser(t, { open: [stuck] })
        await assert.rejects(run(), /drawer/)
        assert.deepEqual(actions, ['swipe'])
    })
    test('Back must return both screens, even if only ' + name + ' came back', async t => {
        const { run, actions } = browser(t, { end: [stuck] })
        await assert.rejects(run(), /Back returns/)
        assert.deepEqual(actions, ['swipe', 'back'])
    })
}

test('a single launcher frame after Back cannot hide a stuck drawer', async t => {
    const { run, actions } = browser(t, { end: [pair(home), pair(drawer)] })
    // A final poll after expiry never started either read.
    await assert.rejects(run(), /Back returns.*Android read 0 failed.*browser read 0 failed/)
    assert.deepEqual(actions, ['swipe', 'back'])
})

test('a matching second frame delivered after the Back deadline cannot pass', async t => {
    const { run, actions } = browser(t, { delay: 20_000 })
    await assert.rejects(run(), /Back returns/)
    assert.deepEqual(actions, ['swipe', 'back'])
})

for (const refused of ['swipe', 'back']) {
    test('a lost ' + refused + ' reply never repeats the input', async t => {
        const { run, actions } = browser(t, { refused })
        await assert.rejects(run(), /no reply/)
        assert.deepEqual(actions, refused === 'swipe' ? ['swipe'] : ['swipe', 'back'])
    })
}

test('slow captures of a transition and two steady pairs fit the original Back deadline', async t => {
    const { run, actions } = browser(t, { end: [pair(drawer), pair(home)],
        afterBack: stage => stage === 'android' || stage === 'browser' ? 5000 : 0 })
    await run()
    assert.deepEqual(actions, ['swipe', 'back'])
})

test('independent reads share one deadline across every Back sample', async t => {
    const { run, actions } = browser(t, { end: [pair(drawer), pair(home)],
        afterBack: stage => stage === 'android' || stage === 'browser' ? 7000 : 0 })
    await assert.rejects(run(), /Back returns.*20 s.*2 complete, 1 matching/)
    assert.deepEqual(actions, ['swipe', 'back'])
})

test('a failed capture waits for its partner and breaks the sequence of steady pairs', async t => {
    let busy = false, overlap = false, reads = 0
    const { run, actions } = browser(t, {
        afterBack: async (stage, index) => {
            if (stage === 'android') {
                reads++
                if (busy) overlap = true
                if (index === 1) throw Error('capture failed')
            } else if (stage === 'browser' && index === 1) {
                busy = true
                await nextTurn()
                busy = false
            }
        },
    })
    await run()
    assert.equal(overlap, false)
    assert.equal(reads, 4)
    assert.deepEqual(actions, ['swipe', 'back'])
})

for (const [failing, label] of [
    ['android', 'Android read'], ['Android decode', 'Android decode'],
    ['browser', 'browser read'], ['decode', 'browser decode'], ['activity', 'activity'],
]) {
    test('report a failed ' + label + ' without echoing the underlying error', async t => {
        const { run, actions } = browser(t, {
            afterBack: (stage, index) => {
                if (stage === failing && index > 0) throw Error('private driver output')
            },
        })
        await assert.rejects(run(), error => {
            assert.match(error.message, /Back returns.*20 s.*1 matching/)
            assert.match(error.message, new RegExp(label + ' [1-9][0-9]* failed'))
            assert.doesNotMatch(error.message, /private driver output/)
            return true
        })
        assert.deepEqual(actions, ['swipe', 'back'])
    })
}

for (const stage of ['Android decode', 'decode', 'activity']) {
    test('a late ' + stage + ' result cannot count as the second matching pair', async t => {
        const { run, actions } = browser(t, {
            afterBack: (name, index) => name === stage && index === 1 ? 19_500 : 0,
        })
        await assert.rejects(run(), /Back returns.*20 s.*1 matching/)
        assert.deepEqual(actions, ['swipe', 'back'])
    })
}

test('a replacement between the swipe and Back stops the next input', async t => {
    const original = { pid: '11', port: 5500 }
    let current = original
    const selected = pinEmulator(original, () => current)
    const { run, actions } = browser(t, { guest: count => {
        if (count === 1) current = { ...original, pid: '12' }
        selected()
    } })
    await assert.rejects(run(), /dashboard emulator replaced/)
    assert.deepEqual(actions, ['swipe'])
    current = original
    assert.throws(selected, /replaced/)
})

test('a port change or loss of the selected emulator ends the comparison', () => {
    const original = { pid: '11', port: 5500 }
    const moved = pinEmulator(original, () => ({ ...original, port: 5502 }))
    assert.throws(moved, /replaced/)
    const missing = pinEmulator(original, () => { throw Error('private process detail') })
    assert.throws(missing, /^Error: dashboard emulator missing$/)
})

test('the first hold cannot follow a new boot on the same console port', () => {
    const first = { pid: '11', port: 5500 }
    const second = { ...first, pid: '12' }
    let active = first
    const held = pinEmulator(first, () => active, 'held')
    assert.equal(held(), first)
    active = second
    assert.throws(held, /^Error: held emulator replaced$/)
    const dashboard = pinEmulator(second, () => active)
    assert.equal(dashboard(), second)
    active = first
    assert.throws(held, /^Error: held emulator replaced$/)
    assert.throws(dashboard, /^Error: dashboard emulator replaced$/)
})

test('a lost first guest stays missing even if the original port and process return', () => {
    const first = { pid: '11', port: 5500 }
    let found = false
    const held = pinEmulator(first, () => {
        if (!found) throw Error('private process detail')
        return first
    }, 'held')
    assert.throws(held, /^Error: held emulator missing$/)
    found = true
    assert.throws(held, /^Error: held emulator missing$/)
})

test('a lost guest and failed cleanup do not hide the last screen comparison', async t => {
    const closed = []
    const { run, actions } = browser(t, { end: [pair(drawer)],
        guest: count => {
            if (count === 2) {
                closed.push('lost')
                throw Error('dashboard emulator missing')
            }
        },
        close: () => {
            closed.push('close')
            throw Error('private driver detail')
        },
    })
    await assert.rejects(run(), /Back returns.*0 matching.*guest lost.*cleanup failed/)
    assert.deepEqual(closed, ['lost', 'close'])
    assert.deepEqual(actions, ['swipe', 'back'])
})

test('a cleanup failure also fails an otherwise successful check', async t => {
    const { run } = browser(t, { close: () => { throw Error('private driver detail') } })
    await assert.rejects(run(), /^Error: Browser cleanup failed$/)
})
