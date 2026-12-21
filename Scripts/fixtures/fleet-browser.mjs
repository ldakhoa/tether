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
        const picture = () => qa.evaluate('location.pathname === "/h/demo/" && document.body.innerText.includes("Yours") && !!document.querySelector("canvas")?.offsetWidth')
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

export async function checkBrowserBoot({ origin, invite, until, active, released, liveName, interrupt }) {
    const name = liveName ?? 'Fake iPad'
    if (interrupt) assert.match(liveName, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
    const qa = browser()
    try {
        qa.login(origin, { action: 'accept', secret: invite, name: 'QA', password: randomBytes(24).toString('hex') })
        // A shared Mac can report many simulators. Filter to the disposable
        // guest before clicking, then verify the precise Start target.
        qa.run(['fill', 'input[aria-label="Find devices"]', name])
        qa.run(['find', 'role', 'button', 'click', '--name', 'Open ' + name + ' on Demo', '--exact'])
        const start = '#stage-button[title="Start ' + name + '"]'
        try {
            await until('target start control', () => qa.evaluate('location.pathname.startsWith("/h/") && !!document.querySelector(' + JSON.stringify(start) + ')'))
        } catch (error) {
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
        qa.run(['click', start])
        if (interrupt) return await interrupt()
        const picture = () => qa.evaluate('document.body.innerText.includes("Yours") && !!document.querySelector("canvas")?.offsetWidth')
        await until('QA boot and picture', picture)
        await until('active marker and hold', active)
        const session = qa.evaluate('new URL(location.href).searchParams.get("session")')
        assert.ok(session)
        qa.run(['reload'])
        await until('resumed tablet picture', picture)
        assert.equal(qa.evaluate('new URL(location.href).searchParams.get("session")'), session)
        assert.ok(await active(), 'reloading lost the hold or shutdown marker')
        qa.run(['find', 'role', 'button', 'click', '--name', 'End Session'])
        await until('released tablet with no marker', released)
    } finally {
        qa.run(['close'])
    }
}

export async function checkMemberTabs({ origin, adminPassword, invite, busy, inspect, until, claim, replaceAgent, query, stopAgent, queueCI }) {
    const qa = browser()
    const admin = browser()
    const password = randomBytes(24).toString('hex')
    try {
        qa.login(origin, { action: 'accept', secret: invite, name: 'QA', password })
        qa.run(['find', 'role', 'button', 'click', '--name', 'Open Fake iPhone on Demo'])
        const picture = () => qa.evaluate('document.body.innerText.includes("Yours") && !!document.querySelector("canvas")?.offsetWidth')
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
        // A Fleet member opens the Mac from Devices. Only a standalone Mac asks for a code.
        await until('unavailable Fleet link', () => admin.evaluate(`
            document.querySelector('#stage-title')?.innerText === 'No Longer Available'
            && document.querySelector('#stage-link[href="/#macs"]')?.innerText === 'Back to Devices'
        `))
        assert.equal(admin.evaluate('document.body.innerText.includes("Pair This Browser")'), false)
        assert.equal(admin.evaluate('!!document.querySelector("#screen")?.offsetWidth'), false)
        assert.ok(picture())
        assert.equal(await busy(), true)
        admin.run(['open', origin])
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
            const resumed = () => other.evaluate('document.body.innerText.includes("Yours") && !!document.querySelector("canvas")?.offsetWidth')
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
            await until('inventory after missing device link', () => qa.evaluate('document.body.innerText.includes("Fake iPhone")'))
            assert.ok(qa.evaluate('document.body.innerText.includes("Device Unavailable")'), 'missing device did not stay pinned')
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
