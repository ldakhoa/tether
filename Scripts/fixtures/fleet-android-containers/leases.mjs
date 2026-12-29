// What a container worker can offer and what happens to the device after a crash.
import assert from 'node:assert/strict'
import { APP } from '../fleet-linux-worker/fleet.mjs'

export async function checkNoScreen(fleet, items) {
    // The operator enabled the channel. A container has still pictures and input,
    // but no live screen provider. Require the hub to name the missing features.
    const wanted = ['screen', 'screen_h264']
    const result = await fleet.json(fleet.client(['devices', 'explain', '--platform', 'android',
        '--capabilities', wanted.join(','), '--json'], { env: { TETHER_HUB_URL: fleet.origin } }))
    assert.equal(result.status, 'incompatible')
    assert.ok(items.length, 'no container was listed')
    assert.equal(new Set(items.map(item => item.sessionId)).size, items.length, 'a session was listed twice')
    for (const item of items) {
        assert.ok(item.sessionId, 'missing session identity')
        assert.ok(item.capabilities.includes('single_use'))
        for (const name of wanted) assert.ok(!item.capabilities.includes(name), `a container advertised ${name}`)
        const row = result.items.find(row => row.sessionId === item.sessionId)
        assert.equal(row?.reason, 'requirements')
        assert.deepEqual(row.missing.toSorted(), wanted)
    }
}

const resources = ['containers', 'networks', 'volumes']

export function released(kept, device) {
    return resources.every(kind => !kept[kind].includes(device))
}

async function checkGuest(fleet, slot, installed) {
    assert.ok(slot.device && slot.generation, 'the lease needs a device and generation')
    const kept = await fleet.kept()
    for (const kind of resources) assert.ok(kept[kind].includes(slot.device), `missing guest in ${kind}`)
    // A failed launch or an unavailable package manager cannot prove a clean guest.
    const serial = await fleet.serial(slot.slot)
    const { status, stdout } = await fleet.adb(slot.slot, ['-s', serial, 'shell', 'pm', 'list', 'packages'])
    assert.equal(status, 0, 'could not list the packages')
    const packages = stdout.split(/\r?\n/)
    assert.ok(packages.includes('package:android'), 'missing Android system package')
    assert.equal(packages.includes(`package:${APP}`), installed, 'unexpected sample app installation')
}

export async function markLease(fleet) {
    assert.ok(fleet.build, 'no sample build in the library')
    const { state, sessionId } = await fleet.json(fleet.connect('ended', { more: ['--json'] }))
    assert.equal(state, 'held')
    assert.ok(sessionId, 'the first lease has no session ID')
    const slot = await fleet.slotOf('ended')
    await fleet.device('ended', ['install', fleet.build])
    await checkGuest(fleet, slot, true)
    return { ...slot, sessionId }
}

export async function checkReplacement(fleet, lost) {
    // Another healthy slot may be free. Pin the session now offered by the lost
    // device's slot, then compare the actual lease with that selection.
    const { items } = await fleet.json(fleet.client(['devices', 'list', '--platform', 'android',
        '--capabilities', 'single_use', '--json']))
    const same = items.filter(item => item.host === `slot-${lost.slot}`)
    assert.equal(same.length, 1, 'expected one replacement in the same slot')
    const [{ sessionId, revision }] = same
    assert.ok(sessionId && revision, 'missing replacement identity')
    assert.notEqual(sessionId, lost.sessionId, 'the old session is still offered')
    const connected = await fleet.connect('fresh', { more: ['--session', sessionId, '--revision', revision, '--json'] })
    try {
        const lease = await fleet.json(connected)
        assert.equal(lease.state, 'held')
        assert.equal(lease.sessionId, sessionId, 'the lease changed sessions')
        assert.equal(lease.revision, revision, 'the lease changed revisions')
        const fresh = await fleet.slotOf('fresh')
        assert.equal(fresh.slot, lost.slot, 'a different slot was leased')
        assert.notEqual(fresh.device, lost.device, 'the old device was leased')
        assert.notEqual(fresh.generation, lost.generation, 'the old generation was reused')
        await fleet.device('fresh', ['elements'])
        await checkGuest(fleet, fresh, false)
    } finally {
        await fleet.client(['device', 'disconnect', 'fresh'])
    }
}
