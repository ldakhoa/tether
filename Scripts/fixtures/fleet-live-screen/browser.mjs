// The manual hosted check uses the ChromeDriver on the runner and the web root
// from the hub build. Use a fresh profile and sign in as the fixture's only member.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { compare, pause } from './screen.mjs'

export async function dashboard({ origin, password, until, captureAndroid, decode, resumed }) {
    let path = ''
    const request = async (route, body, method = body ? 'POST' : 'GET', timeout = 50_000) => {
        const transfer = Math.min(timeout, 45_000)
        if (process.env.CHECK_WINDOWS_BROWSER === '1') {
            // Use the host loopback for WebDriver. The browser on Windows reaches
            // the guest's hub through WSL's localhost forwarding.
            const args = ['-q', '--noproxy', '*', '-sS', '--max-time', String(transfer / 1000), '-X', method,
                '-H', 'content-type: application/json', 'http://127.0.0.1:48642' + path + route]
            if (body) args.push('--data-binary', '@-')
            const json = execFileSync('/mnt/c/Windows/System32/curl.exe', args, {
                encoding: 'utf8', timeout: Math.min(timeout, 50_000), input: body ? JSON.stringify(body) : '', maxBuffer: 1 << 24,
            })
            const { value } = JSON.parse(json)
            if (value?.error) throw Error(`Browser ${route}: ${value.error}`)
            return value
        }
        const reply = await fetch('http://127.0.0.1:48642' + path + route, {
            method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
            signal: AbortSignal.timeout(transfer),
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
    const script = (script, args = [], timeout) => request('/execute/sync', { script, args }, 'POST', timeout)
    const element = 'element-6066-11e4-a52e-4f735466cecf'
    // Only observations may repeat. Bound each read by the same deadline and
    // reject a matching sample that finished after it.
    const observe = (label, seconds, read) => {
        const limit = performance.now() + seconds * 1000
        const remaining = () => {
            const ms = Math.ceil(limit - performance.now())
            if (ms <= 0) throw Error('Browser observation expired')
            return ms
        }
        return until(label, seconds, async () => {
            const answer = await read(remaining)
            remaining()
            return answer
        })
    }
    const wait = (label, expression, seconds = 15) =>
        observe(label, seconds, remaining => script('return ' + expression, [], remaining()))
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
        `, [password])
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
        // A first picture can still be part of startup or a transition. As
        // with the socket check, require two steady pairs. Compare each
        // display against its own launcher, even when the pair looks alike.
        const settled = async (label, seconds, home, moved) => {
            const values = pair => pair ? pair.map(n => n.toFixed(1)).join(', ') : 'n/a'
            let previous, complete = 0, matching = 0, last = 'no pair'
            try {
                return await observe(label, seconds, async remaining => {
                    const before = previous
                    previous = undefined
                    const device = await captureAndroid(remaining)
                    const png = await request('/element/' + canvas[element] + '/screenshot', undefined, 'GET', remaining())
                    const shown = await decode(Buffer.from(png, 'base64'), 'png', remaining)
                    const { apart, spread } = compare(shown, device)
                    const contrast = Math.min(spread, compare(device, shown).spread)
                    const changes = from => [compare(device, from.device).apart, compare(shown, from.shown).apart]
                    const movement = home && changes(home)
                    const delta = before && changes(before)
                    complete++
                    last = `gap ${apart.toFixed(1)}, spread ${contrast.toFixed(1)}, ` +
                        `movement ${values(movement)}, previous ${values(delta)}`
                    if (contrast <= 3 || apart >= 10 || (home && !movement.every(moved))) return
                    if (!/launcher/i.test(await resumed(remaining))) return
                    matching++
                    previous = { device, shown }
                    if (delta?.every(change => change < 1)) return previous
                })
            } catch {
                throw Error(`${label} took more than ${seconds} s (${complete} complete, ${matching} matching, last ${last})`)
            }
        }
        const home = await settled('the same launcher in the browser and Android', 25)
        const size = await request('/element/' + canvas[element] + '/rect')
        const move = (y, duration) => ({
            type: 'pointerMove', origin: canvas, x: 0, y: Math.round(size.height * y), duration,
        })
        await request('/actions', { actions: [{
            type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' },
            actions: [move(0.35, 0), { type: 'pointerDown', button: 0 }, move(-0.35, 350), { type: 'pointerUp', button: 0 }],
        }] })
        await pause(1500)
        await settled('the app drawer on both screens', 20, home, change => change > 5)
        const back = await wait('the Back button',
            `[...document.querySelectorAll('#toolbar button[aria-label=Back]:enabled')].find(b =>
                b.offsetWidth && b.offsetHeight && !b.closest('[inert]') && getComputedStyle(b).visibility === 'visible')`)
        await request('/element/' + back[element] + '/click', {})
        await settled('Back returns to the launcher', 20, home, change => change < 4)
        await click('End booking')
        assert.ok(await wait('Sessions again', 'location.pathname === "/" && location.hash === "#sessions"'))
        return booking
    } finally {
        await request('', undefined, 'DELETE')
    }
}
