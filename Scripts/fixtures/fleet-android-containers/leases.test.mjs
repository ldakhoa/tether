import assert from 'node:assert/strict'
import test from 'node:test'
import { APP } from '../fleet-linux-worker/fleet.mjs'
import { checkNoScreen, markLease, released, checkReplacement } from './leases.mjs'

const lost = { slot: 2, generation: 'first', device: 'old', sessionId: 'before' }
const fresh = { slot: 2, generation: 'second', device: 'new' }
const replacement = { host: 'slot-2', sessionId: 'after', revision: 'r2' }
const resources = device => ({ containers: [device], networks: [device], volumes: [device] })
const packages = installed => ({ status: 0, stdout: 'package:android\n' + (installed ? `package:${APP}\n` : '') })

test('a listed device and the hub agree that both live screen capabilities are missing', async () => {
    const item = { sessionId: 'box', capabilities: ['single_use', 'ui_tree'] }
    const row = { sessionId: 'box', reason: 'requirements', missing: ['screen_h264', 'screen'] }
    const fleet = {
        json: answer => answer,
        client(args) {
            assert.deepEqual(args, ['devices', 'explain', '--platform', 'android', '--capabilities', 'screen,screen_h264', '--json'])
            return { status: 'incompatible', items: [row] }
        },
    }
    await checkNoScreen(fleet, [item])
    await assert.rejects(checkNoScreen(fleet, []), /no container/)
    for (const feature of row.missing) {
        await assert.rejects(checkNoScreen(fleet, [{ ...item, capabilities: [...item.capabilities, feature] }]), /advertised/)
    }
    await assert.rejects(checkNoScreen(fleet, [{ ...item, sessionId: 'different' }]), assert.AssertionError)
    row.missing = ['screen_h264']
    await assert.rejects(checkNoScreen(fleet, [item]), assert.AssertionError)
})

test('retirement requires the old container, network and data volume all to be gone', () => {
    const kept = resources('neighbour')
    assert.ok(released(kept, lost.device))
    for (const kind of Object.keys(kept)) {
        assert.ok(!released({ ...kept, [kind]: [lost.device] }, lost.device), kind)
    }
})

function fixture() {
    const actions = []
    let held
    return {
        actions, build: 'sample', json: answer => answer,
        client(args) {
            if (args[0] === 'device') {
                assert.deepEqual(args, ['device', 'disconnect', 'fresh'])
                actions.push('disconnect')
                return
            }
            assert.equal(args[1], 'list')
            return { items: [{ host: 'slot-1', sessionId: 'neighbour' }, replacement] }
        },
        connect(name, { more }) {
            actions.push(name)
            held = name === 'ended' ? lost : fresh
            if (held === fresh) assert.deepEqual(more, ['--session', 'after', '--revision', 'r2', '--json'])
            return { state: 'held', sessionId: held === lost ? 'before' : 'after', revision: held === lost ? 'r1' : 'r2' }
        },
        slotOf: () => held,
        device(name, args) { actions.push([name, ...args]) },
        kept: () => resources(held.device),
        serial: slot => `serial-${slot}`,
        adb(slot, args) {
            assert.equal(slot, 2)
            assert.deepEqual(args, ['-s', 'serial-2', 'shell', 'pm', 'list', 'packages'])
            return packages(held === lost)
        },
    }
}

test('the one install marks the old lease and the pinned replacement is usable and clean', async () => {
    const fleet = fixture()
    const before = await markLease(fleet)
    assert.deepEqual(before, lost)
    await checkReplacement(fleet, before)
    assert.deepEqual(fleet.actions, ['ended', ['ended', 'install', 'sample'], 'fresh', ['fresh', 'elements'], 'disconnect'])
})

test('a stale discovery, a different slot or a reused generation cannot prove recovery', async () => {
    const stale = fixture()
    stale.client = () => ({ items: [{ ...replacement, sessionId: lost.sessionId }] })
    await assert.rejects(checkReplacement(stale, lost), /old session/)
    assert.deepEqual(stale.actions, [])
    const changed = fixture()
    changed.connect = () => ({ state: 'held', sessionId: 'after', revision: 'different' })
    await assert.rejects(checkReplacement(changed, lost), /changed revisions/)
    assert.deepEqual(changed.actions, ['disconnect'])
    for (const changed of [{ slot: 1 }, { device: lost.device }, { generation: lost.generation }, { generation: null }]) {
        const fleet = fixture()
        fleet.slotOf = () => ({ ...fresh, ...changed })
        await assert.rejects(checkReplacement(fleet, lost), assert.AssertionError)
        assert.equal(fleet.actions.at(-1), 'disconnect')
    }
})

test('a failed install check, old data or a broken package query cannot pass for clean', async () => {
    const before = fixture()
    before.adb = () => packages(false)
    await assert.rejects(markLease(before), /sample app/)
    assert.deepEqual(before.actions, ['ended', ['ended', 'install', 'sample']])
    for (const answer of [packages(true), { status: 0, stdout: '' }, { status: 1, stdout: 'package:android' }]) {
        const fleet = fixture()
        fleet.adb = () => answer
        await assert.rejects(checkReplacement(fleet, lost), assert.AssertionError)
        assert.equal(fleet.actions.at(-1), 'disconnect')
    }
})
