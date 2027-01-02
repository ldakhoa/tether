// Opt-in loopback test. Use unique browser sessions, never the operator's profile.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { randomBytes, randomUUID } from 'node:crypto'
import { fileURLToPath } from 'node:url'

export function browser({ measureWire = false } = {}) {
    const session = 'fleet-' + randomUUID()
    const env = { AGENT_BROWSER_DEFAULT_TIMEOUT: '5000' }
    for (const key of ['PATH', 'HOME', 'TMPDIR', 'AGENT_BROWSER_EXECUTABLE_PATH']) {
        if (process.env[key]) env[key] = process.env[key]
    }
    if (measureWire) env.AGENT_BROWSER_INIT_SCRIPTS = fileURLToPath(new URL('./fleet-input/web-wire.js', import.meta.url))
    function run(args, input) {
        try {
            return execFileSync('agent-browser', ['--session', session, ...args], {
                encoding: 'utf8', input, timeout: 15000, stdio: 'pipe', env,
            }).trim()
        } catch (error) {
            if (error.code === 'ENOENT') throw new Error('agent-browser is not on PATH; the browser checks need it')
            // Avoid echoing credentials, pairing URLs or page content.
            throw new Error('Fleet browser command failed during ' + args[0])
        }
    }
    const evaluate = script => JSON.parse(run(['eval', '--stdin'], script))
    return {
        run, evaluate,
        login(origin, body) {
            run(['open', origin])
            assert.equal(evaluate('location.origin'), origin)
            const request = { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }
            assert.equal(evaluate('(async()=> (await fetch("/api/account",' + JSON.stringify(request) + ')).status)()'), 200)
            run(['open', origin])
        },
    }
}

// Direct Fleet links hide the device list. Only the person controlling the
// selected device sees End Session in the bar above its screen.
export function showsOwnedScreen(doc, selector = 'canvas#screen') {
    const target = doc.querySelector(selector)
    const action = doc.querySelector('#session-bar')?.querySelector('button')
    return Boolean(target?.offsetWidth && target.offsetHeight && !target.disabled && action?.offsetWidth && action.offsetHeight
        && !action.disabled && action.innerText.trim() === 'End Session')
}

const ownedScreen = '(' + showsOwnedScreen.toString() + ')(document)'

// A separate browser member must own the same disposable guest before MCP.
// Validate each document independently. Resume never inherits a prior count.
export function webWireSample(raw) {
    assert.ok(raw?.sockets === 1 && raw.errors === 0, 'expected one clean remote socket')
    const result = {}
    for (const key of ['sent', 'received', 'key', 'delta']) {
        const { count, maxBytes } = raw[key] ?? {}
        assert.ok(Number.isSafeInteger(count) && count >= 0 && (count > 0 || key === 'delta'),
            'missing ' + key + ' sample')
        assert.ok(Number.isSafeInteger(maxBytes) && (count ? maxBytes > 0 : maxBytes === 0),
            'invalid ' + key + ' size')
        if (key === 'sent' || key === 'received') assert.ok(maxBytes <= 1024 * 1024, 'oversized ' + key + ' message')
        result[key] = { count, maxBytes }
    }
    const { firstKeyMs, firstDrawMs, keyframeRequests } = raw
    assert.ok(Number.isFinite(firstKeyMs) && firstKeyMs >= 0 && Number.isFinite(firstDrawMs)
        && firstDrawMs >= firstKeyMs, 'missing keyframe or out-of-order first draw')
    assert.ok(Number.isSafeInteger(keyframeRequests) && keyframeRequests >= 0, 'invalid request count')
    return { ...result, firstKeyMs: Math.round(firstKeyMs), firstDrawMs: Math.round(firstDrawMs),
        keyToDrawMs: +(firstDrawMs - firstKeyMs).toFixed(2), keyframeRequests }
}

export async function checkRemoteWire({ origin, name, invite, until, held, challenge }) {
    assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/)
    assert.match(name, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
    const qa = browser({ measureWire: true })
    try {
        qa.login(origin, { action: 'accept', secret: invite, name: 'QA', password: randomBytes(24).toString('hex') })
        qa.run(['fill', 'input[aria-label="Find devices"]', name])
        qa.run(['find', 'role', 'button', 'click', '--name', 'Open ' + name + ' on Demo', '--exact'])
        const picture = () => qa.evaluate('location.pathname === "/h/demo/" && ' + ownedScreen)
        const size = async () => {
            await until('browser picture', picture)
            await until('matching active browser hold', () => held(true))
            await until('first decoded picture on the canvas', () => qa.evaluate('Number.isFinite(window.__fleetSizes?.().firstDrawMs)'))
            return webWireSample(qa.evaluate('window.__fleetSizes()'))
        }
        const first = await size()
        const session = qa.evaluate('new URL(location.href).searchParams.get("session")')
        assert.ok(session)
        await challenge()
        assert.ok(await held(true), 'MCP displaced the browser')
        qa.run(['reload'])
        const resumed = await size()
        assert.ok(qa.evaluate('new URL(location.href).searchParams.get("session")') === session,
            'browser resumed another session')
        qa.run(['find', 'role', 'button', 'click', '--name', 'End Session', '--exact'])
        await until('release after keyframe measurement', () => held(false))
        return { first, resumed }
    } finally {
        qa.run(['close'])
    }
}

const UUID_PATTERN = /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i
const MAX_DEVICE_ID = 256

function isValidHostId(value) {
    return typeof value === 'string' && value.length > 0 && value.trim() === value && !value.includes('/')
}

function isValidDeviceId(value) {
    return typeof value === 'string' && value.length > 0 && value.trim() === value && value.length <= MAX_DEVICE_ID
}

// Serialize a string value for a CSS double-quoted attribute selector (CSSOM
// "serialize a string"), escaping control characters such as the literal
// newline in Fleet's React data-list-key as "\a " so hex digits that follow
// (for example a simulator UDID) are not absorbed into the escape.
export function escapeCssString(value) {
    let out = ''
    for (const ch of String(value)) {
        const code = ch.codePointAt(0)
        if (code === 0) out += '\uFFFD'
        else if ((code >= 0x01 && code <= 0x1f) || code === 0x7f) out += '\\' + code.toString(16) + ' '
        else if (ch === '"' || ch === '\\') out += '\\' + ch
        else out += ch
    }
    return out
}

// Build exact Open button match criteria for both the packaged React dashboard
// (Fleet/Web/src/Overview.tsx: data-list-item="main" and data-list-key="device:<host>\n<device>")
// and the fallback renderer (Core/crates/tether-hub/web/fleet.js: data-key="open:<host>:<device>").
export function fleetOpenControlSpec(hostId, deviceId) {
    if (!isValidHostId(hostId) || !isValidDeviceId(deviceId)) {
        throw new Error('missing browser boot target')
    }
    const reactItem = 'main'
    const reactKey = `device:${hostId}\n${deviceId}`
    const fallbackKey = `open:${hostId}:${deviceId}`
    const enabledFilter = ':not(:disabled):not([aria-disabled="true"])'
    return {
        hostId,
        deviceId,
        reactItem,
        reactKey,
        fallbackKey,
        selectors: {
            react: `button[data-list-item="${escapeCssString(reactItem)}"][data-list-key="${escapeCssString(reactKey)}"]${enabledFilter}`,
            fallback: `button[data-key="${escapeCssString(fallbackKey)}"]${enabledFilter}`,
        },
    }
}

// Keep this function self-contained (no outer closures) so checkBrowserBoot can
// evaluate the exact same implementation in the browser and in DOM unit tests.
export function inspectFleetOpenControls(doc, { reactItem, reactKey, fallbackKey, selectors }) {
    const isDisabled = button => Boolean(button.disabled)
        || (typeof button.hasAttribute === 'function' && button.hasAttribute('disabled'))
        || button.getAttribute('aria-disabled') === 'true'
        || (typeof button.matches === 'function' && button.matches(':disabled, [aria-disabled="true"]'))
    const react = [...doc.querySelectorAll('button[data-list-item][data-list-key]')]
        .filter(button => button.getAttribute('data-list-item') === reactItem
            && button.getAttribute('data-list-key') === reactKey)
    const fallback = [...doc.querySelectorAll('button[data-key]')]
        .filter(button => button.getAttribute('data-key') === fallbackKey)
    const matches = [...react, ...fallback]
    const enabled = matches.filter(button => !isDisabled(button))
    const renderer = matches.length === 1 && enabled.length === 1
        ? (react.length === 1 ? 'react' : 'fallback')
        : null
    let selectorMatched = false
    if (renderer && selectors && typeof selectors[renderer] === 'string') {
        const selected = [...doc.querySelectorAll(selectors[renderer])]
        selectorMatched = selected.length === 1 && selected[0] === enabled[0]
    }
    return {
        total: matches.length,
        enabled: enabled.length,
        reactTotal: react.length,
        fallbackTotal: fallback.length,
        renderer,
        selectorMatched,
    }
}

export function fleetOpenControlEvalScript(spec) {
    return `(${inspectFleetOpenControls.toString()})(document, ${JSON.stringify(spec)})`
}

function resolveFleetOpenControlSelector(state, spec) {
    if (!state || typeof state !== 'object'
        || !Number.isInteger(state.total) || state.total < 0
        || !Number.isInteger(state.enabled) || state.enabled < 0) {
        throw new Error('unexpected browser boot target')
    }
    if (state.total > 1) throw new Error('ambiguous browser boot target')
    if (state.total === 1 && state.enabled === 1) {
        if ((state.renderer !== 'react' && state.renderer !== 'fallback') || state.selectorMatched !== true) {
            throw new Error('unexpected browser boot target')
        }
        return spec.selectors[state.renderer]
    }
    return undefined
}

export function selectFleetOpenControl(doc, { hostId, deviceId }) {
    const spec = fleetOpenControlSpec(hostId, deviceId)
    const state = inspectFleetOpenControls(doc, spec)
    const selector = resolveFleetOpenControlSelector(state, spec)
    return selector ? { renderer: state.renderer, selector, state } : null
}

// Match Packages/TetherRemote/Web/src/lib/deviceLink.ts (fleetRoute and linkedSession)
// and pin the exact origin, host ID and device ID without echoing private identifiers.
export function parseFleetDeviceRoute(href, { origin, hostId, deviceId, requireSession = false } = {}) {
    let url
    try {
        url = new URL(href)
    } catch {
        throw new Error('unexpected browser boot host')
    }
    if (origin !== undefined && url.origin !== origin) throw new Error('unexpected browser boot host')
    if (!/^\/h\/[^/]+\/$/.test(url.pathname)) throw new Error('unexpected browser boot host')
    let decodedHost
    try {
        decodedHost = decodeURIComponent(url.pathname.slice('/h/'.length, -1))
    } catch {
        throw new Error('unexpected browser boot host')
    }
    if (!isValidHostId(decodedHost) || (hostId !== undefined && decodedHost !== hostId)) {
        throw new Error('unexpected browser boot host')
    }
    const params = url.searchParams
    const devices = params.getAll('device')
    if (devices.length !== 1 || !isValidDeviceId(devices[0])
        || (deviceId !== undefined && devices[0] !== deviceId)) {
        throw new Error('unexpected browser boot device')
    }
    if (!params.has('session')) {
        if (requireSession) return null
        return { hostId: decodedHost, deviceId: devices[0], sessionId: null }
    }
    const sessions = params.getAll('session')
    if (sessions.length !== 1) throw new Error('ambiguous browser boot session')
    if (!UUID_PATTERN.test(sessions[0])) throw new Error('invalid browser boot session')
    return { hostId: decodedHost, deviceId: devices[0], sessionId: sessions[0] }
}

// Runs inside the disposable demo page. The session bar and the device frame
// can move Start after it becomes visible. Never dispatch a second click.
async function tabletStart(selector, owned) {
    const href = location.href
    if (location.pathname !== '/h/demo/' || document.readyState !== 'complete'
        || !new URL(href).searchParams.has('session')) return false
    const button = document.querySelector(selector)
    const ready = () => location.href === href && document.querySelectorAll(selector).length === 1
        && document.querySelector(selector) === button && owned(document, selector)
    function position() {
        if (!ready()) return
        const { x, y, width, height } = button.getBoundingClientRect()
        if (width > 0 && height > 0 && button.contains(document.elementFromPoint(x + width / 2, y + height / 2))) {
            return [x, y, width, height].join(',')
        }
    }
    const before = position()
    if (!before) return false
    for (let frame = 0; frame < 2; frame++) {
        await new Promise(done => requestAnimationFrame(done))
        if (position() !== before) return false
    }
    document.addEventListener('click', event => {
        document.__fleetStart = event.isTrusted && button.contains(event.target) && ready()
        if (!document.__fleetStart) {
            event.preventDefault()
            event.stopImmediatePropagation()
        }
    }, { capture: true, once: true })
    return href
}

export async function checkBrowserBoot({ origin, invite, until, active, released, liveName, hostId, deviceId, interrupt }) {
    const name = liveName ?? 'Fake iPad'
    let expectedOrigin = origin
    if (interrupt) {
        assert.match(liveName, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
        let parsed
        try {
            parsed = new URL(origin)
        } catch {
            throw new Error('missing browser boot target')
        }
        if (parsed.origin !== origin || !isValidHostId(hostId) || !isValidDeviceId(deviceId)) {
            throw new Error('missing browser boot target')
        }
        expectedOrigin = parsed.origin
    }
    const qa = browser()
    try {
        qa.login(origin, { action: 'accept', secret: invite, name: 'QA', password: randomBytes(24).toString('hex') })
        // A shared Mac can report many simulators. Filter to the disposable
        // guest before clicking, then verify the precise host, device and Start target.
        qa.run(['fill', 'input[aria-label="Find devices"]', name])
        if (interrupt) {
            const spec = fleetOpenControlSpec(hostId, deviceId)
            const probeScript = fleetOpenControlEvalScript(spec)
            const openSelector = await until('target open control', () => {
                if (qa.evaluate('location.origin') !== expectedOrigin) throw new Error('unexpected browser boot host')
                return resolveFleetOpenControlSelector(qa.evaluate(probeScript), spec)
            })
            if (typeof openSelector !== 'string' || !openSelector) {
                throw new Error('missing browser boot target')
            }
            qa.run(['click', openSelector])
        } else {
            qa.run(['find', 'role', 'button', 'click', '--name', 'Open ' + name + ' on Demo', '--exact'])
        }
        const start = '#stage-button[title="Start ' + name + '"]'
        const readLocation = () => qa.evaluate('location.href')
        let readyLocation
        try {
            await until('target start control', () => {
                if (interrupt) {
                    const href = readLocation()
                    let url
                    try {
                        url = new URL(href)
                    } catch {
                        throw new Error('unexpected browser boot host')
                    }
                    if (url.origin !== expectedOrigin) throw new Error('unexpected browser boot host')
                    if (url.pathname === '/') return undefined
                    if (!url.pathname.startsWith('/h/')) throw new Error('unexpected browser boot host')
                    parseFleetDeviceRoute(href, { origin: expectedOrigin, hostId, deviceId, requireSession: false })
                    return qa.evaluate('!!document.querySelector(' + JSON.stringify(start) + ')') ? true : undefined
                }
                readyLocation = qa.evaluate(`(${tabletStart.toString()})(
                    ${JSON.stringify(start)}, ${showsOwnedScreen.toString()})`)
                return Boolean(readyLocation)
            })
        } catch (error) {
            if (interrupt && /^(unexpected|ambiguous|invalid) browser boot/.test(error?.message ?? '')) throw error
            // Report only fixed flags. Never copy the address, page content or device names.
            const flags = qa.evaluate(`({
                remote: location.pathname.startsWith('/h/'),
                target: document.body.innerText.includes(${JSON.stringify(name)}),
                pairing: document.body.innerText.includes('Pair This Browser'),
                missing: document.body.innerText.includes('Device Unavailable'),
                start: [...document.querySelectorAll('button')].some(b => b.innerText === 'Start'),
            })`)
            throw new Error('Browser boot state ' + JSON.stringify(flags), { cause: error })
        }
        const demoSession = (href = readLocation()) => parseFleetDeviceRoute(href, {
            origin, hostId: 'demo', deviceId: 'FAKE-IPAD',
        }).sessionId
        let memberId, startingSession
        if (interrupt) {
            // The Mac associates a hold with the Fleet member, whose ID differs from the account record.
            memberId = qa.evaluate(`(async () => {
                const response = await fetch('/api/fleet', { cache: 'no-store' })
                return response.ok ? (await response.json()).member_id ?? null : null
            })()`)
            if (typeof memberId !== 'string' || !memberId.trim()) {
                throw new Error('missing QA member identity')
            }
            // Re-verify the exact pinned host, device and Start target immediately before clicking Start.
            parseFleetDeviceRoute(readLocation(), { origin: expectedOrigin, hostId, deviceId, requireSession: false })
            if (!qa.evaluate('!!document.querySelector(' + JSON.stringify(start) + ')')) {
                throw new Error('unexpected browser boot device')
            }
        } else {
            startingSession = demoSession()
            assert.ok(startingSession && demoSession(readyLocation) === startingSession,
                'Lost the demo tablet session before Start')
        }
        qa.run(['click', start])
        if (interrupt) {
            const readSessionId = () => {
                const route = parseFleetDeviceRoute(readLocation(), {
                    origin: expectedOrigin,
                    hostId,
                    deviceId,
                    requireSession: true,
                })
                return route ? route.sessionId : null
            }
            const sessionId = await until('browser boot session', () => readSessionId() ?? undefined)
            return await interrupt({ hostId, deviceId, memberId, sessionId, readSessionId })
        }
        const picture = () => qa.evaluate(ownedScreen)
        let clicked = false, busy = false, refused = false
        try {
            await until('QA boot and picture', () => {
                // The failure toast disappears before the picture timeout.
                const state = qa.evaluate(`({
                    clicked: document.__fleetStart === true,
                    busy: !!document.querySelector('#stage-message')?.querySelector('.placeholder-spinner'),
                    refused: document.querySelector('#toast')?.innerText.startsWith('Fake iPad did not start.') === true,
                    picture: ${ownedScreen},
                })`)
                clicked = state.clicked
                busy ||= state.busy
                refused ||= state.refused
                if (!clicked || refused) throw new Error('The demo tablet did not accept Start')
                return state.picture
            })
        } catch (cause) {
            // Do not retry Start. Record only fixed flags, never the URL, the
            // session identifier or page text.
            const flags = qa.evaluate(`({
                session: new URL(location.href).searchParams.has('session'),
                canvas: !!document.querySelector('canvas#screen')?.offsetWidth,
                bar: !!document.querySelector('#session-bar')?.offsetWidth,
                start: !!document.querySelector(${JSON.stringify(start)}),
            })`)
            let heldWithMarker = null, sameSession = false
            try { sameSession = demoSession() === startingSession } catch { /* invalid route */ }
            try { heldWithMarker = Boolean(await active()) } catch { /* keep the picture failure */ }
            throw new Error('Tablet picture state ' + JSON.stringify({
                ...flags, clicked, busy, refused, sameSession, heldWithMarker,
            }), { cause })
        }
        await until('active marker and hold', active)
        const session = demoSession()
        assert.ok(session === startingSession, 'Lost the demo tablet session during boot')
        qa.run(['reload'])
        await until('resumed tablet picture', picture)
        assert.ok(demoSession() === session, 'Lost the demo tablet session on reload')
        assert.ok(await active(), 'reloading lost the hold or shutdown marker')
        qa.run(['find', 'role', 'button', 'click', '--name', 'End Session'])
        await until('released tablet with no marker', released)
    } finally {
        qa.run(['close'])
    }
}

export async function checkMissingDevice(qa, until) {
    // The toolbar is present while the Mac is still connecting. Wait for the
    // linked device to be refused before opening the connected layout's picker.
    try {
        await until('missing target', () => qa.evaluate('document.querySelector("#stage-title")?.innerText === "Device Unavailable"'))
        qa.run(['click', '#sidebar-show'])
        await until('inventory after missing device link', () => qa.evaluate(`
            document.querySelector('#sidebar-show')?.getAttribute('aria-expanded') === 'true'
            && document.querySelector('#sidebar')?.innerText.includes('Fake iPhone') === true
        `))
        assert.ok(qa.evaluate('document.body.innerText.includes("Device Unavailable")'), 'missing device did not stay pinned')
    } catch (cause) {
        // Report only fixed flags. The page and its address can contain private data.
        const flags = qa.evaluate(`({
            missing: document.body.innerText.includes('Device Unavailable'),
            expired: document.body.innerText.includes('No Longer Available'),
            expanded: document.querySelector('#sidebar-show')?.getAttribute('aria-expanded') === 'true',
            listed: document.querySelector('#sidebar')?.innerText.includes('Fake iPhone') === true,
        })`)
        throw new Error('Missing device link state ' + JSON.stringify(flags), { cause })
    }
}

export async function checkMemberTabs({ origin, adminPassword, invite, busy, inspect, until, claim, replaceAgent, query, stopAgent, queueCI }) {
    const qa = browser()
    const admin = browser()
    const password = randomBytes(24).toString('hex')
    try {
        qa.login(origin, { action: 'accept', secret: invite, name: 'QA', password })
        qa.run(['find', 'role', 'button', 'click', '--name', 'Open Fake iPhone on Demo'])
        const picture = () => qa.evaluate(ownedScreen)
        await until('QA picture', picture)
        const session = qa.evaluate('new URL(location.href).searchParams.get("session")')
        assert.ok(session)
        qa.run(['reload'])
        await until('resumed picture', picture)
        assert.equal(qa.evaluate('new URL(location.href).searchParams.get("session")'), session)
        await until('busy phone', busy)
        admin.login(origin, { action: 'sign_in', email: 'admin@example.com', password: adminPassword })
        await until('other holder on admin dashboard', () => admin.evaluate('document.body.innerText.includes("QA")'))
        const path = qa.evaluate('location.pathname + location.search')
        assert.equal(new URL(path, origin).origin, origin)
        admin.run(['open', origin + path])
        // A Fleet member opens the Mac from Resources. Only a standalone Mac asks for a code.
        await until('unavailable Fleet link', () => admin.evaluate(`
            document.querySelector('#stage-title')?.innerText === 'No Longer Available'
            && document.querySelector('#stage-link[href="/#macs"]')?.innerText === 'Back to Devices'
        `))
        assert.equal(admin.evaluate('document.body.innerText.includes("Pair This Browser")'), false)
        assert.equal(admin.evaluate('!!document.querySelector("#screen")?.offsetWidth'), false)
        assert.ok(picture())
        assert.equal(await busy(), true)
        admin.run(['open', origin])
        await until('device list without Mac cards', () => admin.evaluate(`
            !!document.querySelector('input[aria-label="Find devices"]')
            && !document.body.innerText.includes('Open Mac')
            && !document.querySelector('.fleet-link[href="/account"]')
        `))
        admin.run(['click', '.fleet-account'])
        await until('settings and shortcuts in account menu', () => admin.evaluate(`
            ['Settings…', 'Keyboard shortcuts', 'Sign Out'].every(name =>
                [...document.querySelectorAll('[role="menuitem"]')].some(item => item.innerText.includes(name)))
        `))
        admin.run(['find', 'role', 'menuitem', 'click', '--name', 'Keyboard shortcuts'])
        await until('shortcut guide', () => admin.evaluate('!!document.querySelector("dialog[open] #shortcut-title")'))
        admin.run(['press', 'Escape'])
        admin.run(['click', '.fleet-link[href="#resources"]'])
        await until('current Mac and usage history', () => admin.evaluate(`
            document.body.innerText.includes('Mac resources') && document.body.innerText.includes('Usage history')
        `))
        admin.run(['find', 'role', 'button', 'click', '--name', 'Open Mac'])
        await until('paired admin Mac', () => admin.evaluate('location.pathname.startsWith("/h/") && document.body.innerText.includes("Fake iPhone")'))
        admin.run(['open', origin + path])
        await until('wrong member refusal', () => admin.evaluate('document.body.innerText.includes("This session has ended or is not yours")'))
        assert.ok(picture())
        assert.equal(await busy(), true)
        const denied = await inspect()
        assert.equal(denied.status, 409)
        await denied.body.cancel()

        // Let the session wait. Open its actual Fleet link in a second browser
        // signed in as QA, without copying the first browser's Mac pairing.
        qa.run(['open', origin + '/#sessions/waiting'])
        const bookmark = await until('exact waiting session link', () => qa.evaluate(
            '[...document.querySelectorAll("a[href]")].find(a => a.hash.startsWith("#sessions/")'
            + ' && a.hash.endsWith("/id-" + ' + JSON.stringify(session) + '))?.hash ?? null'))
        const other = browser()
        try {
            other.login(origin, { action: 'sign_in', email: 'qa@example.com', password })
            other.run(['open', 'about:blank'])
            other.run(['open', origin + '/' + bookmark])
            const resumed = () => other.evaluate(ownedScreen)
            await until('second QA browser resumed', resumed)
            assert.equal(other.evaluate('new URL(location.href).searchParams.get("session")'), session)
            qa.run(['open', origin + path])
            await until('first QA browser reconnected', picture)
            assert.ok(resumed())
            qa.run(['find', 'role', 'button', 'click', '--name', 'End Session'])
            await until('second browser lost the ended session', () => !resumed())
            other.run(['reload'])
            await until('second browser cannot revive it', () => other.evaluate('document.body.innerText.includes("This session has ended or is not yours")'))
        } finally {
            other.run(['close'])
        }
        await until('released phone', async () => (await busy()) === false)
        const free = await inspect()
        assert.equal(free.status, 200)
        assert.equal(free.headers.get('content-type'), 'image/png')
        assert.equal(Buffer.from(await free.arrayBuffer()).toString('hex', 0, 8), '89504e470d0a1a0a')
        qa.run(['reload'])
        await until('expired link refusal', () => qa.evaluate('document.body.innerText.includes("This session has ended or is not yours")'))
        await until('no new hold', async () => (await busy()) === false)

        // A link from Sessions can outlive the device it named. Neither a saved
        // selection nor a saved canvas may silently acquire a different phone.
        const missing = new URL(path, origin)
        for (const canvas of [false, true]) {
            missing.search = '?device=removed-device' + (canvas ? '&build=12' : '')
            qa.evaluate('localStorage.setItem("tether.remote.canvasActive", "' + canvas + '"), true')
            qa.run(['open', missing.href])
            await checkMissingDevice(qa, until)
            assert.equal(qa.evaluate('localStorage.getItem("tether.remote.canvasActive")'), String(canvas))
            assert.equal(picture(), false)
            assert.equal(await busy(), false)
            assert.equal(qa.evaluate('location.search'), missing.search)
            qa.run(['reload'])
            await until('missing target after reload', () => qa.evaluate('document.body.innerText.includes("Device Unavailable")'))
            assert.equal(await busy(), false)
        }
        qa.evaluate('localStorage.removeItem("tether.remote.canvasActive"), true')

        await claim()
        qa.run(['open', origin])
        qa.run(['find', 'role', 'button', 'click', '--name', 'Open Fake iPhone on Demo'])
        const spectating = () => qa.evaluate(`
            document.querySelector('#session-bar')?.innerText.includes('An agent is driving Fake iPhone') === true
        `)
        const settingsReady = () => qa.evaluate(`
            !!document.querySelector('#panel-settings [aria-label="Refresh Settings"]:enabled')
            && !!document.querySelector('#panel-settings [aria-label="Display and Accessibility"]')
            && !document.querySelector('#panel-settings [role="alert"]')
            && !document.querySelector('#panel-settings').innerText.includes('An agent is driving')
        `)
        const checkSpectatorSettings = async () => {
            qa.run(['click', '#tab-settings'])
            await until('settings wait for control', () => qa.evaluate(`
                document.querySelector('#panel-settings [role="status"]')?.innerText.includes('An agent is driving Fake iPhone') === true
                && !document.querySelector('#panel-settings [aria-label="Refresh Settings"]')
            `))
        }
        await until('agent spectator', spectating)
        await checkSpectatorSettings()
        qa.run(['find', 'role', 'button', 'click', '--name', 'Take Control…', '--exact'])
        const confirming = () => qa.evaluate('document.querySelector("#take-over-dialog")?.open === true')
        assert.ok(confirming())
        await replaceAgent()
        await until('old confirmation withdrawn', () => !confirming() && spectating())
        assert.equal(picture(), false)
        await query()
        qa.run(['find', 'role', 'button', 'click', '--name', 'Take Control…', '--exact'])
        await query()
        qa.run(['find', 'role', 'button', 'click', '--name', 'Take Control', '--exact'])
        await until('QA control after takeover', picture)
        await until('settings for the new holder after agent takeover', settingsReady)
        const takeover = qa.evaluate('new URL(location.href).searchParams.get("session")')
        assert.ok(takeover && takeover !== session)
        await query(true)
        await stopAgent()
        qa.run(['reload'])
        await until('retained browser ownership after agent exit', picture)
        assert.equal(qa.evaluate('new URL(location.href).searchParams.get("session")'), takeover)
        assert.equal(await busy(), true)
        const ci = await queueCI()
        assert.equal(await ci.driving(), false)
        assert.ok(picture())
        qa.run(['find', 'role', 'button', 'click', '--name', 'End Session'])
        await until('queued CI gains control', ci.driving)
        qa.run(['open', origin])
        qa.run(['find', 'role', 'button', 'click', '--name', 'Open Fake iPhone on Demo'])
        await until('spectating CI', spectating)
        await checkSpectatorSettings()
        qa.run(['find', 'role', 'button', 'click', '--name', 'Take Control…', '--exact'])
        qa.run(['find', 'role', 'button', 'click', '--name', 'Take Control', '--exact'])
        await until('QA takes over CI', picture)
        await until('settings for the new holder after CI takeover', settingsReady)
        const fromCI = qa.evaluate('new URL(location.href).searchParams.get("session")')
        assert.ok(fromCI && fromCI !== takeover && fromCI !== session)
        await ci.confirmExit()
        qa.run(['reload'])
        await until('QA still owns device after CI exits', picture)
        assert.equal(qa.evaluate('new URL(location.href).searchParams.get("session")'), fromCI)
        assert.equal(await busy(), true)
        qa.run(['find', 'role', 'button', 'click', '--name', 'End Session'])
        await until('released takeover', async () => (await busy()) === false)
    } finally {
        try { qa.run(['close']) } finally { admin.run(['close']) }
    }
}
