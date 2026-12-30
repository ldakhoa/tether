// Read the same disposable hub with the client shipped in 0.8.0 and this checkout.
// Neither client can create a booking or send input in this check.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import * as current from '../../../Fleet/Client/fleet.ts'

const source = new URL('../../../build/earlier-client/Fleet/Client/fleet.ts', import.meta.url)

export async function earlierClient(file = source) {
    const hash = createHash('sha256').update(readFileSync(file)).digest('hex')
    assert.ok(hash === 'a611324826884dff3c928f085ef49f93d9ddd314a8bfc592a2696edb96e9e711', 'wrong earlier client digest')
    const api = await import(file.href)
    assert.equal(api.CLIENT, 'fleet-node/0.8.0')
    assert.notEqual(api.CLIENT, current.CLIENT)
    return api
}

export async function checkClient(api, origin, token, hold) {
    assert.ok(/^http:\/\/127\.0\.0\.1:\d+$/.test(origin), 'only a loopback fixture hub')
    if (hold !== null) {
        assert.ok(['sessionId', 'revision', 'host', 'bookingId'].every(key =>
            typeof hold?.[key] === 'string' && hold[key].length > 0), 'incomplete hold')
    }
    const client = api.fleetClient(origin, token)
    const signal = AbortSignal.timeout(10_000)
    const devices = await client.devices({ platform: 'android', capabilities: 'single_use' }, signal)
    if (hold === null) {
        assert.ok(devices.length === 0, 'expected an empty hub')
    } else {
        const rows = devices.filter(d => d.sessionId === hold.sessionId)
        assert.ok(rows.length === 1 && rows[0].busy && rows[0].host === hold.host &&
            rows[0].revision === hold.revision &&
            rows[0].platform.toLowerCase() === 'android', 'expected the same held worker')
        const booking = await client.status(hold.bookingId, signal)
        assert.ok(booking.status === 'attached' && booking.sessionId === hold.sessionId &&
            booking.revision === hold.revision, 'expected the same attached booking')
    }
    await assert.rejects(client.status(api.bookingId(), signal), error =>
        error instanceof api.FleetError && error.status === 404 && error.code === 'no_such_booking' && !error.retryable)
}

export async function compareClients(origin, token, hold) {
    const previous = await earlierClient()
    for (const api of [current, previous]) await checkClient(api, origin, token, hold)
    return [previous.CLIENT, current.CLIENT].join(' and ') + ' read the inventory and recognized no_such_booking'
}
