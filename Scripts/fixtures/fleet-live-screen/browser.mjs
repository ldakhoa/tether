// The manual hosted check uses the ChromeDriver on the runner and the web root
// from the hub build. Use a fresh profile and sign in as the fixture's only member.
import assert from 'node:assert/strict'
import { compare, pause } from './screen.mjs'

export async function dashboard({ origin, password, until, captured, small, application, inputs, say }) {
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
            `[...document.querySelectorAll('button, a, summary')].find(b => b.textContent.trim() === ${JSON.stringify(label)} && b.offsetWidth && !b.disabled)`)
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
        await click('My bookings')
        await click('Book a device')
        await wait('the booking form', 'document.querySelector("input[name=saved]")?.offsetWidth')
        await script(`
            const token = [...document.querySelectorAll('option')].find(one => one.textContent.startsWith('Watcher · '))
            if (!token) throw Error('Missing fixture token')
            token.selected = true
            token.closest('select').dispatchEvent(new Event('change', { bubbles: true }))
            const platform = document.querySelector('select[name=platform]')
            platform.value = 'android'
            platform.dispatchEvent(new Event('change', { bubbles: true }))
            document.querySelector('input[name=saved]').click()
        `)
        await wait('the saved device field', 'document.querySelector("input[name=baseline]")?.offsetWidth')
        await click('Device requirements')
        await script(`
            const form = document.querySelector('input[name=baseline]').form
            form.elements.baseline.value = 'pixel@1'
            form.elements.leaseSeconds.value = '300'
            form.elements.capabilities.value = 'screen'
        `)
        await click('Review booking…')
        await click('Reserve device')
        const booking = await wait('the accepted reservation',
            `[...document.querySelectorAll('h3')].find(h => h.textContent.startsWith('Last booking · '))?.textContent.split(' · ')[1]`)
        await click('Open emulator')
        say('The signed-in member selected Android, a saved device and screen, reviewed the request and opened it.')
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
        await application()
        await until('the email field on Android', 30,
            async () => (await inputs()).match(/box (\d+) (\d+) (\d+) (\d+)/))
        await until('the app on both screens', 20, async () => {
            const app = await matches()
            return app && compare(home, app).apart > 5
        })
        const rotate = await wait('Rotate Left', 'document.querySelector("#button-rotate:not(:disabled)")')
        const turn = async landscape => {
            const before = (await inputs()).match(/^box /gm)?.length ?? 0
            if (landscape) await request('/element/' + rotate[element] + '/click', {})
            else await request('/actions', { actions: [
                { type: 'key', id: 'keyboard', actions: [
                    { type: 'keyDown', value: '\uE00A' }, { type: 'pause', duration: 60 },
                    { type: 'pause', duration: 70 }, { type: 'keyUp', value: '\uE00A' },
                ] },
                { type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' }, actions: [
                    { type: 'pointerMove', origin: rotate, x: 0, y: 0, duration: 0 },
                    { type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 }, { type: 'pause', duration: 0 },
                ] },
            ] })
            const mode = landscape ? 'landscape' : 'portrait'
            const box = await until('Android to lay out the form in ' + mode, 20, async () => {
                const boxes = [...(await inputs()).matchAll(/^box (\d+) (\d+) (\d+) (\d+)/gm)]
                if (boxes.length <= before) return false
                const [, x, y, width, height] = boxes.at(-1)
                return (Number(width) > Number(height)) === landscape && [x, y, width, height]
            })
            const view = await until('Chrome and Android to agree in ' + mode, 20, async () => {
                const rect = await request('/element/' + canvas[element] + '/rect')
                if ((rect.width > rect.height) !== landscape) return false
                const form = await matches()
                return form && compare(home, form).apart > 5 && rect
            })
            say(`The form in ${mode} matched Android at ${box[2]} by ${box[3]} and Chrome at ${Math.round(view.width)} by ${Math.round(view.height)}.`)
            return { box, view }
        }
        await turn(true)
        const { box: [x, y, w, h], view } = await turn(false)
        await request('/actions', { actions: [{
            type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' },
            actions: [{ type: 'pointerMove', origin: canvas, x: Math.round((x / w - 0.5) * view.width),
                y: Math.round((y / h - 0.5) * view.height), duration: 0 },
                { type: 'pointerDown', button: 0 }, { type: 'pause', duration: 110 }, { type: 'pointerUp', button: 0 }],
        }] })
        await pause(2500)
        const key = value => request('/actions', { actions: [{
            type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }],
        }] })
        await key('a')
        await until('the first letter', 15, async () => (await inputs()).includes('first'))
        await key('b')
        await until('both letters', 15, async () => (await inputs()).includes('pair'))
        await key('\uE003')
        await until('a single Backspace', 15, async () => /pair[\s\S]*first/.test(await inputs()))
        say('Chrome tapped the email field, typed two keys and pressed Backspace. The Android field confirmed all three edits.')
        // Construct an event on this isolated page without accessing the system clipboard.
        assert.equal(await script(`
            const data = new DataTransfer()
            data.setData('text/plain', 'đổi')
            return !document.activeElement.dispatchEvent(new ClipboardEvent('paste', {
                clipboardData: data, bubbles: true, cancelable: true
            }))
        `), true)
        await until('the final text in the focused Android field', 25, async () => (await inputs()).includes('unicode'))
        say('The focused Android field confirmed exactly the letter and the three Vietnamese letters one second after the paste event.')
        await click('End booking')
        assert.ok(await wait('Sessions again', 'location.pathname === "/" && location.hash === "#sessions"'))
        return booking
    } finally {
        await request('', undefined, 'DELETE')
    }
}
