import assert from 'node:assert/strict'
import test from 'node:test'
import { dashboard } from './browser.mjs'

// Exercise the actual WebDriver sequence with independent Android and browser pictures.
// A six-level change clears the drawer threshold but still fits the cross-display tolerance.
const home = Buffer.of(20, 80), drawer = Buffer.of(26, 86), boot = Buffer.of(45, 105)
const pair = (device, shown = device) => ({ device, shown })
const element = name => ({ 'element-6066-11e4-a52e-4f735466cecf': name })

function browser(t, {
    start = [pair(home)], open = [pair(drawer)], end = [pair(home)], delay = 0, refused, activity = 'launcher',
} = {}) {
    const actions = []
    let now = 0, device = 0, shown = 0
    const frame = index => {
        const samples = [start, open, end][actions.length]
        return samples[Math.min(index, samples.length - 1)]
    }
    t.mock.method(performance, 'now', () => now)
    t.mock.method(globalThis, 'setTimeout', (done, ms) => { now += ms; done() })
    if (process.env.CHECK_WINDOWS_BROWSER === '1') {
        delete process.env.CHECK_WINDOWS_BROWSER
        t.after(() => { process.env.CHECK_WINDOWS_BROWSER = '1' })
    }
    t.mock.method(globalThis, 'fetch', async (url, { body }) => {
        let value
        const command = body && JSON.parse(body)
        if (url.endsWith('/session')) value = { sessionId: 'test' }
        if (url.endsWith('/execute/sync')) {
            const { script } = command
            if (script.includes('Last booking')) value = '1234567890-00000000-0000-4000-8000-000000000001'
            else if (script.includes('Back')) value = refused === 'button' ? null : element('back')
            else value = element('control')
        }
        if (url.endsWith('/rect')) value = { height: 640 }
        if (url.endsWith('/screenshot')) value = frame(shown++).shown.toString('base64')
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
        while (now < limit) {
            try {
                const answer = await read()
                if (answer) return answer
            } catch { /* The fixture retries observations within the original deadline. */ }
            now += 500
        }
        throw Error(label)
    }
    const captureAndroid = () => frame(device++).device
    const decode = data => {
        if (actions.length === 2 && shown === 2) now += delay
        return data
    }
    const run = () => dashboard({ origin: 'http://127.0.0.1', password: 'test', until,
        captureAndroid, decode, resumed: () => activity })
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
    await assert.rejects(run(), /Back returns/)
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
