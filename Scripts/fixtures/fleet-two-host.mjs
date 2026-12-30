// Run from the repository root with Node 22.18 or newer:
// TETHER_TEST_NODE="$(command -v node)" Scripts/heavy.sh cargo test --manifest-path Core/Cargo.toml \
//   --locked -j 4 -p tether-fleet --test real_hub two_hosts_contend_and_recover -- --nocapture
// The test owns a new loopback hub, two synthetic connectors, a private directory and all tokens.
// Its pipe supplies the endpoints. No saved profile, discovered host or external hub is a fallback.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { createServer } from 'node:http'
import { isAbsolute } from 'node:path'
import { createInterface } from 'node:readline'
import { setTimeout as pause } from 'node:timers/promises'
import { checkedMcpText } from './fleet-diagnostics.mjs'

export function checkSetup(config) {
    if (config?.mode !== 'simulation' || typeof config.origin !== 'string'
        || !/^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}$/.test(config.origin)
        || Number(config.origin.split(':').at(-1)) > 65535
        || !['human', 'interactive', 'ci', 'tokenId', 'cookie', 'mcp'].every(key =>
            typeof config[key] === 'string' && config[key].trim().length > 0)
        || new Set([config.human, config.interactive, config.ci]).size !== 3
        || !isAbsolute(config.mcp)) {
        throw new Error('The two-host simulation needs a private loopback fixture.')
    }
}

// Require the two intended offers. A third free device or another host with the same name must
// not turn a missing worker into permission to run the scenario there.
export function targets(rows) {
    const first = rows.find(row => row?.name === 'Guest')
    const studio = rows.find(row => row?.name === 'Studio')
    if (rows.length !== 2 || rows.some(row => row?.busy !== false || row.state !== 'booted'
        || row.status !== 'ready' || !row.sessionId || !row.revision || !row.host
        || !Array.isArray(row.capabilities) || !row.capabilities.includes('ui_tree'))
        || !first?.capabilities.includes('single_use') || !studio || studio.capabilities.includes('single_use')
        || first.host === studio.host || first.sessionId === studio.sessionId) {
        throw new Error('Expected two distinct, ready synthetic hosts.')
    }
    return { first, studio }
}

// The provider can finish cleanup before its inventory reaches the hub. The old
// offer may briefly look ready again, even with a fresh revision after reconnect.
export function nextGuest(items, previous) {
    const ready = items.filter(row => row.name === 'Guest' && row.status === 'ready')
    assert.ok(ready.length <= 1)
    const row = ready[0]
    if (!row || row.sessionId === previous.sessionId) return undefined
    assert.ok(row.host === previous.host && row.sessionId && row.revision && row.revision !== previous.revision
        && row.busy === false && row.state === 'booted' && row.capabilities.includes('single_use')
        && row.capabilities.includes('ui_tree'))
    return row
}

const terminal = new Set(['busy', 'cancelled', 'ended', 'expired', 'interrupted', 'revoked', 'unavailable', 'unconfirmed'])

export function reached(answer, expected) {
    if (answer.status === expected) return answer
    if (!terminal.has(answer.status)) return false
    // Only the fixed status above is safe to name in the public failure report.
    const error = new Error('The booking ended before reaching the requested state.')
    error.name = 'Booking_' + answer.status
    throw error
}

// This particular grant returned a Watch frame and a tap reply before the
// caller cancelled it. A missing measurement is not a zero-duration sample.
export function measuredCancellation(receipt) {
    assert.ok(receipt?.status === 'cancelled' && receipt.code === 'cancelled' && receipt.grant === 'ready',
        'Expected the cancellation of the original ready booking.')
    const { queueMs, attachMs, readyMs, firstReplyMs, firstFrameMs, grantedMs } = receipt
    const timing = { queueMs, attachMs, readyMs, firstReplyMs, firstFrameMs, grantedMs }
    for (const [name, value] of Object.entries(timing)) {
        assert.ok(Number.isSafeInteger(value) && value >= 0, 'Missing or invalid booking timing ' + name)
    }
    return timing
}

export function readyAgain(items, pin) {
    const matches = items.filter(row => row.host === pin.host && row.sessionId === pin.sessionId)
    return matches.length === 1 && matches[0].revision === pin.revision
        && matches[0].status === 'ready' && matches[0].busy === false
}

async function until(check, limit = 15_000) {
    const deadline = performance.now() + limit
    do {
        const found = await check()
        if (found) return found
        await pause(40)
    } while (performance.now() < deadline)
    throw new Error('Fixture did not reach the requested barrier.')
}

async function bounded(promise, ms) {
    let timer
    try {
        return await Promise.race([promise, new Promise((_, reject) => {
            timer = setTimeout(() => reject(new Error('Fixture deadline expired.')), ms)
        })])
    } finally {
        clearTimeout(timer)
    }
}

function agent({ origin, mcp, interactive }) {
    const child = spawn(mcp, ['mcp', '--hub', origin, '--allow-devices', '--share-live'], {
        stdio: ['pipe', 'pipe', 'ignore'],
        env: { HOME: process.cwd(), XDG_STATE_HOME: process.cwd(), TETHER_HUB_API_TOKEN: interactive },
    })
    const closed = once(child, 'close')
    const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]()
    let id = 0
    const write = body => child.stdin.write(JSON.stringify({ jsonrpc: '2.0', ...body }) + '\n')
    async function ask(method, params) {
        write({ id: ++id, method, params })
        const reply = JSON.parse((await bounded(lines.next(), 20_000)).value)
        assert.equal(reply.id, id)
        assert.ok(reply.result)
        return reply.result
    }
    return {
        async start() {
            await ask('initialize', { protocolVersion: '2025-06-18', capabilities: {},
                clientInfo: { name: 'two-host', version: '1' } })
            write({ method: 'notifications/initialized' })
        },
        async call(name, args, refused = false) {
            return checkedMcpText(await ask('tools/call', { name, arguments: args }), refused)
        },
        async stop() {
            child.stdin.end()
            try {
                const [code] = await bounded(closed, 5000)
                assert.equal(code, 0)
            } finally {
                if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL')
                await closed
            }
        },
    }
}

function page({ origin, cookie, tokenId }) {
    return async (id, cancel = false) => {
        const body = cancel ? { tokenId } : { tokenId, platform: 'ios', device: 'Guest',
            create: false, allowDownload: false, leaseSeconds: 120, waitSeconds: 60 }
        const reply = await fetch(origin + '/api/account/bookings/' + id + (cancel ? '/cancel' : ''), {
            method: 'POST', redirect: 'error', headers: { origin, cookie, 'content-type': 'application/json' },
            body: JSON.stringify(body), signal: AbortSignal.timeout(5000),
        })
        assert.equal(reply.status, 200)
    }
}

async function watch({ origin, cookie }, link, ended = false) {
    const url = new URL(link)
    assert.ok(url.origin === origin && url.pathname === '/watch' && /^#[a-f0-9-]{36}$/.test(url.hash))
    const viewer = new WebSocket(origin.replace('http:', 'ws:') + '/api/watch/' + url.hash.slice(1),
        { headers: { origin, cookie } })
    viewer.binaryType = 'arraybuffer'
    try {
        const live = new Promise((resolve, reject) => {
            viewer.onerror = viewer.onclose = () => reject(new Error('Watch closed early.'))
            viewer.onmessage = ({ data }) => {
                if (typeof data === 'string') {
                    if (JSON.parse(data).state === 'ended') resolve('ended')
                } else resolve(Buffer.from(data).toString('hex', 0, 8))
            }
        })
        assert.equal(await bounded(live, 8000), ended ? 'ended' : '89504e470d0a1a0a')
    } finally {
        viewer.close()
    }
}

// Forward the real client's first POST once. Drop the downstream connection only after the hub
// has accepted it. The client must look up that same booking and recover its original deadline.
async function loseFirstReply(config, client, id, terms) {
    const { fleetClient, FleetError } = await import('../../Fleet/Client/fleet.ts')
    let count = 0
    let receipt
    const path = '/api/v1/bookings/' + id
    const proxy = createServer(async (request, response) => {
        try {
            if (++count !== 1 || request.method !== 'POST' || request.url !== path) return
            let body = ''
            for await (const bytes of request) body += bytes
            const answer = await fetch(config.origin + path, { method: 'POST', body, redirect: 'error',
                headers: { authorization: request.headers.authorization, 'content-type': 'application/json' },
                signal: AbortSignal.timeout(5000) })
            if (answer.ok) receipt = await answer.json()
        } catch {
            // An upstream failure cannot count as a deliberately dropped reply.
            receipt = undefined
        } finally {
            response.destroy()
        }
    })
    proxy.listen(0, '127.0.0.1')
    await once(proxy, 'listening')
    try {
        const first = fleetClient('http://127.0.0.1:' + proxy.address().port, config.ci)
        await assert.rejects(first.create(id, terms), FleetError)
        assert.equal(count, 1)
        assert.ok(receipt)
    } finally {
        proxy.closeAllConnections()
        proxy.close()
    }
    const original = await until(async () => {
        const result = await client.status(id)
        return result.status === 'reserved' && result
    })
    const retry = await client.create(id, terms)
    assert.equal(retry.requestId, id)
    assert.equal(retry.sessionId, terms.sessionId)
    assert.equal(retry.revision, terms.revision)
    assert.ok(Number.isInteger(original.attachBy))
    assert.equal(retry.attachBy, original.attachBy)
    if (receipt.attachBy != null) assert.equal(original.attachBy, receipt.attachBy)
    await assert.rejects(client.create(id, { ...terms, leaseSeconds: 90 }), error =>
        error.status === 409 && error.code === 'changed')
}

async function screen(device, edited, generation) {
    const reply = await device.call('query_ui_tree')
    assert.equal(reply.status, 'done')
    assert.deepEqual(JSON.parse(reply.text), { edited, generation })
}

// Keep the scenario independent of how the disposable fixture implements the barriers.
export async function exercise(config, control, mark) {
    checkSetup(config)
    const { attach, OutcomeUnknownError } = await import('../../Fleet/Client/device.ts')
    const { bookingId, fleetClient, FleetError } = await import('../../Fleet/Client/fleet.ts')
    const { origin } = config
    const ci = fleetClient(origin, config.ci)
    const human = fleetClient(origin, config.human)
    const interactive = fleetClient(origin, config.interactive)
    const member = page(config)
    const pin = ({ sessionId, revision }) => ({ sessionId, revision })
    const expect = (client, id, status) => until(async () => reached(await client.status(id), status), 30_000)
    const guest = previous => until(async () => nextGuest((await ci.explain()).items, previous))
    const absent = () => until(async () => !(await ci.devices()).some(one => one.name === 'Guest'))
    const barrier = check => until(async () => check((await control('snapshot')).guest))
    const devices = new Set()
    async function use(id, row) {
        const device = await attach(origin, config.ci, id, pin(row))
        devices.add(device)
        return device
    }
    const reserve = async row => {
        const id = bookingId()
        await ci.create(id, { ...pin(row), leaseSeconds: 120 })
        await expect(ci, id, 'reserved')
        return id
    }
    mark('setup')
    const memberPage = await fetch(origin + '/api/account', { redirect: 'error',
        headers: { cookie: config.cookie }, signal: AbortSignal.timeout(5000) })
    assert.equal(memberPage.status, 200)
    const { tokens } = await memberPage.json()
    assert.ok(tokens.some(token => token.id === config.tokenId && token.devices && !token.expired))
    for (const actor of [ci, human, interactive]) {
        assert.equal((await actor.tokenStatus(AbortSignal.timeout(5000))).kind, 'device')
    }
    const { first, studio } = await until(async () => {
        const { items } = await ci.explain()
        return items.length >= 2 && targets(items)
    })
    mark('ready')
    const mcp = agent(config)
    try {
        await mcp.start()
        mark('lostCreate')
        const job = bookingId()
        await loseFirstReply(config, ci, job, { ...pin(studio), leaseSeconds: 120 })
        const sibling = await use(job, studio)
        assert.equal((await sibling.call('tap', { x: 1, y: 2 })).status, 'done')

        mark('humanFirst')
        const firstId = bookingId()
        await member(firstId)
        assert.equal((await expect(human, firstId, 'reserved')).sessionId, first.sessionId)
        await mcp.call('connect_device', pin(first), true)
        assert.equal((await control('snapshot')).guest.claims, 0)
        await member(firstId, true)
        await expect(human, firstId, 'cancelled')

        mark('mcpFirst')
        const agentId = bookingId()
        await interactive.create(agentId, { ...pin(first), leaseSeconds: 120 })
        await expect(interactive, agentId, 'reserved')
        const pending = mcp.call('connect_device', { ...pin(first), bookingId: agentId })
        await Promise.race([barrier(state => state.claims === 1 && state.held),
            pending.then(() => assert.fail('Attached before the provider admitted the claim.'))])
        mark('claim')
        await screen(sibling, true, 0)
        await control('grant')
        const connected = await pending
        await expect(interactive, agentId, 'attached')
        mark('attached')
        const waiting = bookingId()
        await member(waiting)
        await expect(human, waiting, 'pending')
        await member(waiting, true)
        await expect(human, waiting, 'cancelled')
        await watch(config, connected.watchUrl)
        mark('firstFrame')
        assert.equal((await control('snapshot')).guest.claims, 1)
        await mcp.call('tap', { sessionId: first.sessionId, x: 10, y: 20 })
        await interactive.cancel(agentId)
        await expect(interactive, agentId, 'cancelled')
        await barrier(state => state.cleaning && state.edited)
        mark('cleaning')
        await absent()
        await watch(config, connected.watchUrl, true)
        await screen(sibling, true, 0)
        await control('cleanup')
        const second = await guest(first)
        assert.notEqual(second.sessionId, first.sessionId)
        await mcp.call('query_ui_tree', { sessionId: first.sessionId }, true)
        mark('secondGuest')
        const device = await use(await reserve(second), second)
        await screen(device, false, 1)
        const interrupted = assert.rejects(device.call('tap', { x: 20, y: 40 }), OutcomeUnknownError)
        await Promise.race([barrier(state => state.taps === 2),
            interrupted.then(() => assert.fail('Lost the action before dispatch.'))])
        mark('dispatched')
        await control('lose')
        await interrupted
        await absent()
        await barrier(state => state.quarantined && state.edited)
        mark('quarantined')
        await control('reconnect')
        await until(async () => (await control('snapshot')).connected)
        await absent()
        await assert.rejects(ci.create(bookingId(), { ...pin(second), leaseSeconds: 30 }), FleetError)
        await screen(sibling, true, 0)
        await control('repair')
        const replacement = await guest(second)
        assert.notEqual(replacement.sessionId, second.sessionId)
        const fresh = await use(await reserve(replacement), replacement)
        await control('late')
        await barrier(state => state.lateDiscarded)
        await assert.rejects(device.call('query_ui_tree'), FleetError)
        await screen(fresh, false, 2)
        await watch(config, connected.watchUrl, true)
        mark('lateDiscarded')
        await fresh.close()
        await barrier(state => state.cleanups === 3)

        const free = await guest(replacement)
        assert.notEqual(free.sessionId, replacement.sessionId)
        const unused = await reserve(free)
        mark('unattached')
        // The socket closing can precede the hub releasing its booking. Wait for
        // the host and hub to confirm release before making a single new request.
        await sibling.close()
        mark('sharedEnd')
        assert.equal((await expect(ci, job, 'ended')).code, 'hold_ended')
        await until(async () => {
            const { shared } = await control('snapshot')
            return !shared.held && shared.releases === 1 && readyAgain((await ci.explain()).items, studio)
        })
        mark('sharedReady')
        const again = await reserve(studio)
        const restored = await use(again, studio)
        await screen(restored, true, 0)
        await restored.close()
        await expect(ci, again, 'ended')
        mark('expiry')
        assert.equal((await expect(ci, unused, 'expired')).code, 'attach_expired')
        await assert.rejects(attach(origin, config.ci, unused, pin(free)), FleetError)
        mark('expired')
        const final = await control('snapshot')
        assert.equal(final.guest.claims, 3)
        assert.ok(final.guest.frames > 0)
        assert.equal(final.guest.taps, 2)
        assert.equal(final.shared.claims, 2)
        assert.equal(final.shared.taps, 1)
        for (const state of [final.guest, final.shared]) {
            assert.equal(state.attempts, state.claims)
            assert.equal(state.claims, state.releases)
            assert.equal(state.held, false)
        }
        const timing = measuredCancellation(await interactive.status(agentId))
        return { simulation: true, guest: final.guest, shared: final.shared, timing }
    } finally {
        await Promise.allSettled([...devices].map(device => device.close()))
        await mcp.stop()
    }
}

if (import.meta.main) {
    const input = createInterface({ input: process.stdin })
    const lines = input[Symbol.asyncIterator]()
    const read = async () => JSON.parse((await bounded(lines.next(), 10_000)).value)
    const write = value => process.stdout.write(value + '\n')
    const control = command => { write(command); return read() }
    const start = performance.now()
    const elapsedMs = {}
    let stage = 'setup'
    try {
        assert.ok(process.argv.length === 3 && process.argv[2] === '--simulation')
        const result = await exercise(await read(), control, name => {
            stage = name
            elapsedMs[name] = Math.round(performance.now() - start)
        })
        write(JSON.stringify({ ...result, elapsedMs, clientsExited: true }))
    } catch (error) {
        // Never echo a request, Watch link, token, reply or local path.
        const line = error.stack?.match(/fleet-two-host\.mjs:(\d+)/)?.[1]
        console.error('Two-host simulation stopped at', stage, error.name, line ?? '')
        process.exitCode = 1
    } finally {
        input.close()
    }
}
