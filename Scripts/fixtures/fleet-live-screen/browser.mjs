// The manual hosted check uses the ChromeDriver on the runner and the web root
// from the hub build. Use a fresh profile and sign in as the fixture's only member.
import assert from 'node:assert/strict'
import { compare, pause } from './screen.mjs'
import { observe } from './display.mjs'

export async function dashboard({ origin, password, until, reserve, captured, small, settings, profile, say }) {
    let path = ''
    const request = async (route, body, method = body ? 'POST' : 'GET') => {
        const reply = await fetch('http://127.0.0.1:48642' + path + route, {
            method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
            signal: AbortSignal.timeout(45_000),
        })
        const { value } = await reply.json()
        if (!reply.ok) throw Error(`Browser ${route}: ${value.error}`)
        return value
    }
    const session = await request('/session', { capabilities: { alwaysMatch: {
        browserName: 'chrome', 'goog:chromeOptions': { args: [
            '--headless', '--window-size=1600,1080', '--disable-background-networking', '--no-first-run',
        ] },
    } } })
    path = '/session/' + session.sessionId
    const script = (script, ...args) => request('/execute/sync', { script, args })
    const element = 'element-6066-11e4-a52e-4f735466cecf'
    const wait = (label, expression, seconds = 15) =>
        until(label, seconds, () => script('return ' + expression))
    const click = async label => {
        const button = await wait(label,
            `[...document.querySelectorAll('button, a')].find(b => b.textContent.trim() === ${JSON.stringify(label)} && b.offsetWidth)`)
        await request('/element/' + button[element] + '/click', {})
    }
    try {
        await request('/url', { url: origin + '/account' })
        await wait('sign in', 'document.querySelector("#entry input[name=email]")?.offsetWidth')
        await script(`
            const form = document.querySelector('#entry')
            form.elements.email.value = 'admin@example.com'
            form.elements.password.value = arguments[0]
            form.requestSubmit()
        `, password)
        await wait('the signed-in dashboard', 'location.pathname === "/"')
        await request('/url', { url: origin + '/#sessions' })
        await wait('the session views', 'document.querySelector(".session-views button")')
        // A reservation lasts only 15 seconds. Open My bookings as soon as it is granted.
        await reserve()
        await click('My bookings')
        await click('Open emulator')
        await wait('the device page', 'location.pathname === "/booked/" && !location.hash')
        const canvas = await wait('the first portrait picture',
            'document.querySelector("#screen:not([hidden])")?.offsetHeight && document.querySelector("#screen:not([hidden])")', 150)
        const picture = async () => {
            const png = await request('/element/' + canvas[element] + '/screenshot')
            return small(Buffer.from(png, 'base64'), 'png')
        }
        const matches = async () => {
            const shown = await picture()
            const { apart, spread } = compare(shown, captured())
            return spread > 3 && apart < 10 && shown
        }
        const home = await until('the same launcher in the browser and Android', 25, matches)
        const size = await request('/element/' + canvas[element] + '/rect')
        const move = (y, duration) => ({
            type: 'pointerMove', origin: canvas, x: 0, y: Math.round(size.height * y), duration,
        })
        await request('/actions', { actions: [{
            type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' },
            actions: [move(0.35, 0), { type: 'pointerDown', button: 0 }, move(-0.35, 350), { type: 'pointerUp', button: 0 }],
        }] })
        await pause(1500)
        await until('the app drawer on both screens', 20, async () => {
            const drawer = await matches()
            return drawer && compare(home, drawer).apart > 5
        })
        const back = await wait('the Back button', 'document.querySelector("button[aria-label=Back]")')
        await request('/element/' + back[element] + '/click', {})
        await until('Back returns to the launcher', 20, async () => {
            const again = await matches()
            return again && compare(home, again).apart < 4
        })
        await settings()
        await pause(3500)
        const settingsPage = await until('Settings in the browser and Android', 25, async () => {
            const page = await matches()
            return page && compare(home, page).apart > 5 && compare(page, page).spread > 12 && page
        })
        await script(`(${observe.toString()})(arguments[0])`, canvas)
        const swipe = async down => {
            const [from, to] = down ? [-0.15, 0.25] : [0.25, -0.15]
            // A single pointerMove with duration can deliver just one event. Feed the
            // same twelve positions that the worker-only control drags through.
            const motion = Array.from({ length: 12 }, (_, i) => move(from + (to - from) * (i + 1) / 12, 24))
            await request('/actions', { actions: [{
                type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' },
                actions: [move(from, 0), { type: 'pointerDown', button: 0 },
                    ...motion, { type: 'pointerUp', button: 0 }],
            }] })
            await pause(400)
        }
        await script('window.measure.start(true)')
        await swipe(false)
        await pause(2000)
        const probe = await script('return window.measure.end()')
        say('browser probe ' + JSON.stringify({ profile, ...probe, android: compare(settingsPage, captured()).apart,
            shown: compare(settingsPage, await picture()).apart }))
        await until('the first Settings swipe to move both screens', 20, async () => {
            const moved = await matches()
            return moved && compare(settingsPage, moved).apart > 1
        })
        await swipe(true)
        await pause(2000)
        for (let round = 0; round < 5; round++) {
            const visible = round % 2 === 0
            await script('window.measure.start(arguments[0])', visible)
            for (let i = 0; i < 6; i++) await swipe(i % 2 === 1)
            const result = await script('return window.measure.end()')
            say('browser scroll ' + JSON.stringify({ profile, round, ...result }))
            assert.equal(result.pointerdown, 6)
            assert.equal(result.pointerup, 6)
            assert.ok(result.pointermove >= 36)
            assert.ok(result.draws >= 2 && (!visible || result.changes >= 2))
            await pause(1500)
        }
        await script('window.measure.stop()')
        await until('the last scrolled page to match', 20, matches)
        await click('End booking')
        assert.ok(await wait('Sessions again', 'location.pathname === "/" && location.hash === "#sessions"'))
    } finally {
        await request('', undefined, 'DELETE')
    }
}
