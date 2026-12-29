import assert from 'node:assert/strict'
import { once } from 'node:events'
import { createServer } from 'node:http'
import test from 'node:test'
import * as current from '../../../Fleet/Client/fleet.ts'
import { checkClient, earlierClient } from './clients.mjs'

const hold = {
    host: 'slot-1', sessionId: 'd'.repeat(43), revision: 'r'.repeat(43), bookingId: current.bookingId(),
}
const metro = {
    mechanism: null, devicePort: 8081, preparation: 'unavailable', prerequisites: ['Private reverse port 8081'],
    next: 'Choose a simulator or emulator whose hold allows reverse port 8081.',
}
const row = { ...hold, platform: 'Android', name: 'Phone', busy: true, metro }
const refused = { code: 'no_such_booking', retryable: false, error: 'No such booking.' }

async function fixture(t, options = {}) {
    const calls = []
    const server = createServer((req, reply) => {
        calls.push([req.method, req.headers['x-tether-client'], req.url.split('?')[0]])
        reply.setHeader('content-type', 'application/json')
        if (req.url.startsWith('/api/v1/devices?')) {
            reply.end(JSON.stringify({ items: options.rows ?? [row] }))
        } else if (req.url === '/api/v1/bookings/' + hold.bookingId) {
            reply.end(JSON.stringify({ ...hold, status: 'attached', ...options.booking }))
        } else {
            reply.statusCode = options.status ?? 404
            reply.end(JSON.stringify(options.refusal ?? refused))
        }
    })
    t.after(() => server.close())
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
    const origin = 'http://127.0.0.1:' + server.address().port
    return { calls, run: (client = current, pin = hold) => checkClient(client, origin, 'localTest', pin) }
}

test('a client reads the held worker and recognizes only a structured refusal without writes', async t => {
    const { calls, run } = await fixture(t)
    const clients = [current]
    if (process.env.CHECK_EARLIER_CLIENT === '1') clients.push(await earlierClient())
    for (const api of clients) {
        await run(api)
        assert.deepEqual(calls.splice(0, 2), [
            ['GET', api.CLIENT, '/api/v1/devices'],
            ['GET', api.CLIENT, '/api/v1/bookings/' + hold.bookingId],
        ])
        assert.equal(calls.length, 1)
        const [missing] = calls.splice(0)
        assert.deepEqual(missing.slice(0, 2), ['GET', api.CLIENT])
        assert.match(missing[2], /^\/api\/v1\/bookings\//)
        assert.notEqual(missing[2], '/api/v1/bookings/' + hold.bookingId)
    }
})

test('an older inventory may omit Metro, but a partial offer cannot establish a hold', async t => {
    const absent = await fixture(t, { rows: [{ ...row, metro: undefined }] })
    await absent.run()
    const partial = await fixture(t, { rows: [{ ...row, metro: { status: 'unavailable' } }] })
    await assert.rejects(partial.run(), current.FleetError)
    assert.deepEqual(partial.calls, [['GET', current.CLIENT, '/api/v1/devices']])
})

test('duplicates, a different host, a released worker or a different booking fail closed', async t => {
    for (const rows of [[], [row, row], [{ ...row, host: 'other' }], [{ ...row, busy: false }], [{ ...row, revision: 's'.repeat(43) }]]) {
        const { calls, run } = await fixture(t, { rows })
        await assert.rejects(run(), /held worker/)
        assert.equal(calls.length, 1)
    }
    for (const booking of [{ sessionId: 'x'.repeat(43) }, { revision: 'x'.repeat(43) }, { status: 'ended' }]) {
        const { calls, run } = await fixture(t, { booking })
        await assert.rejects(run(), /attached booking/)
        assert.equal(calls.length, 2)
    }
})

test('a missing booking or pin is never reduced to an inventory-only check', async t => {
    const { calls, run } = await fixture(t)
    for (const key of ['sessionId', 'revision', 'host', 'bookingId']) {
        await assert.rejects(run(current, { ...hold, [key]: undefined }), /incomplete hold/)
    }
    assert.equal(calls.length, 0)
})

test('a bare 404, a different error or a surprising success is not the expected refusal', async t => {
    for (const bad of [{ refusal: {} }, { refusal: { ...refused, retryable: true } },
        { refusal: { ...refused, code: 'other' } }, { status: 503 }, { status: 200 }]) {
        const { calls, run } = await fixture(t, bad)
        await assert.rejects(run())
        assert.equal(calls.length, 3)
    }
})

test('a fresh hub can return an empty list and the same refusal without a hold', async t => {
    await (await fixture(t, { rows: [] })).run(current, null)
    await assert.rejects((await fixture(t)).run(current, null), /empty/)
})

test('the compatibility check rejects non-loopback origins and mismatched input before use', async () => {
    await assert.rejects(checkClient(current, 'https://example.invalid', 'localTest', hold), /loopback/)
    await assert.rejects(earlierClient(new URL('./clients.test.mjs', import.meta.url)), /digest/)
})
