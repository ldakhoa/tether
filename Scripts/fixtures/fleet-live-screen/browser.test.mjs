import assert from 'node:assert/strict'
import test from 'node:test'
import { setImmediate as nextTurn } from 'node:timers/promises'
import { dashboard, pinEmulator } from './browser.mjs'

// Exercise the actual WebDriver sequence with independent Android and browser pictures.
// A six-level change clears the drawer threshold but still fits the cross-display tolerance.
const home = Buffer.of(20, 80), drawer = Buffer.of(26, 86), boot = Buffer.of(45, 105)
const pair = (device, shown = device) => ({ device, shown })
const element = name => ({ 'element-6066-11e4-a52e-4f735466cecf': name })

function browser(t, {
    start = [pair(home)], open = [pair(drawer)], end = [pair(home)], delay = 0, refused, activity = 'launcher',
    afterBack = () => 0, guest = () => {}, close = () => {},
} = {}) {
    const actions = []
    let now = 0, device = 0, shown = 0
    const frame = index => {
        const samples = [start, open, end][actions.length]
        return samples[Math.min(index, samples.length - 1)]
    }
    // Concurrent reads share the same start time on this clock.
    const read = async (stage, index, budget = Infinity) => {
        if (actions.length !== 2) return
        const started = now
        const elapsed = await afterBack(stage, index)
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
    const captureAndroid = async remaining => {
        const index = device++
        await read('android', index, remaining())
        return frame(index).device
    }
    const decode = async data => {
        await read('decode', shown - 1)
        if (actions.length === 2 && shown === 2) now += delay
        return data
    }
    const resumed = async () => {
        await read('activity', shown - 1)
        return activity
    }
    const run = () => dashboard({ origin: 'http://127.0.0.1', password: 'test', until,
        captureAndroid, decode, resumed, guest: () => guest(actions.length) })
    return { run, actions }
}

test('a swipe and one Back return the browser and Android to the launcher', async t => {
    const { run, actions } = browser(t)
    await run()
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
    await assert.rejects(run(), /Back returns.*android 0 failed.*browser 0 failed/)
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

for (const failing of ['android', 'browser', 'decode', 'activity']) {
    test('report a failed ' + failing + ' read without echoing the underlying error', async t => {
        const { run, actions } = browser(t, {
            afterBack: (stage, index) => {
                if (stage === failing && index > 0) throw Error('private driver output')
            },
        })
        await assert.rejects(run(), error => {
            assert.match(error.message, /Back returns.*20 s.*1 matching/)
            assert.match(error.message, new RegExp(failing + ' [1-9][0-9]* failed'))
            assert.doesNotMatch(error.message, /private driver output/)
            return true
        })
        assert.deepEqual(actions, ['swipe', 'back'])
    })
}

for (const stage of ['decode', 'activity']) {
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
