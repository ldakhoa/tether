// The manual hosted check uses the ChromeDriver on the runner and the web root
// from the hub build. Use a fresh profile and sign in as the fixture's only member.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { compare, pause } from './screen.mjs'

export async function dashboard({ origin, password, until, captured, small }) {
    let path = ''
    const request = async (route, body, method = body ? 'POST' : 'GET') => {
        if (process.env.CHECK_WINDOWS_BROWSER === '1') {
            // Use the host loopback for WebDriver. The browser on Windows reaches
            // the guest's hub through WSL's localhost forwarding.
            const args = ['-q', '--noproxy', '*', '-sS', '--max-time', '45', '-X', method,
                '-H', 'content-type: application/json', 'http://127.0.0.1:48642' + path + route]
            if (body) args.push('--data-binary', '@-')
            const json = execFileSync('/mnt/c/Windows/System32/curl.exe', args, {
                encoding: 'utf8', timeout: 50_000, input: body ? JSON.stringify(body) : '', maxBuffer: 1 << 24,
            })
            const { value } = JSON.parse(json)
            if (value?.error) throw Error(`Browser ${route}: ${value.error}`)
            return value
        }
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
        assert.match(booking, /^\d{10}-[0-9a-f-]{36}$/)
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
        await click('End booking')
        assert.ok(await wait('Sessions again', 'location.pathname === "/" && location.hash === "#sessions"'))
        return booking
    } finally {
        await request('', undefined, 'DELETE')
    }
}
