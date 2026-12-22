import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import {
    chmodSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, renameSync, rmSync, symlinkSync, writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { bootStageCount, confirmBootInterrupted, simulatorBootWindow, verifyQuarantine } from './fleet-shutdown.mjs'

const first = ['starting', 'state', 'bootstatus', 'display', 'interface', 'ready']

test('a shared simulator boot window waits for the native boot to start', () => {
    assert.equal(simulatorBootWindow('Shutdown', first), undefined)
    assert.equal(simulatorBootWindow('Shutdown', [...first, 'starting']), undefined)
})

test('Booting is inside the window, as before', () => {
    assert.equal(simulatorBootWindow('Booting', [...first, 'starting']), 'Booting')
})

test('Booted is inside the window while the Mac has not finished its own boot', () => {
    assert.equal(simulatorBootWindow('Booted', [...first, 'starting', 'state', 'bootstatus']),
        'Booted, Mac at bootstatus')
    assert.equal(simulatorBootWindow('Booted', [...first, 'starting', 'state', 'bootstatus', 'display', 'interface']),
        'Booted, Mac at interface')
})

test('Booted after the Mac reported ready, or with no boot by the Mac, missed the window', () => {
    const missed = { message: 'missed simulator boot window' }
    assert.throws(() => simulatorBootWindow('Booted', first), missed)
    assert.throws(() => simulatorBootWindow('Booted', [...first, ...first]), missed)
    assert.throws(() => simulatorBootWindow('Booted', []), missed)
})

// What a daemon that reported these boot stages wrote, as the suites keep it.
const daemon = stages => ({
    output: stages.map(stage => JSON.stringify({ event: 'simulator_boot', stage }) + '\n').join(''),
})

test('an interruption counts only when the boot it meant to hit had not finished', async () => {
    await confirmBootInterrupted({ daemon: daemon([...first, 'starting', 'state', 'bootstatus', 'display', 'interface']) })
    const finished = { message: /^simulator boot finished before the interruption/ }
    await assert.rejects(confirmBootInterrupted({ daemon: daemon([...first, 'starting', 'interface', 'ready']) }), finished)
    await assert.rejects(confirmBootInterrupted({ daemon: daemon([]) }), finished)
    // Android boots report no stages.
    await confirmBootInterrupted({ android: true, daemon: daemon(first) })
})

test('an earlier boot that never finished does not stand in for the one interrupted', async () => {
    const earlier = ['starting', 'state']
    const since = bootStageCount(daemon(earlier))
    assert.equal(since, 2)
    await confirmBootInterrupted({ daemon: daemon(earlier) })
    await assert.rejects(confirmBootInterrupted({ daemon: daemon(earlier), since }))
    await confirmBootInterrupted({ daemon: daemon([...earlier, 'starting', 'state']), since })
})

test('the boot window reads records the daemon wrote while the inventory was read', async () => {
    // The inventory read blocks this process, so a record written meanwhile arrives after it.
    const late = daemon([])
    setImmediate(() => { late.output = daemon(['starting', 'state']).output })
    await confirmBootInterrupted({ daemon: late })
})

const simulatorId = '00000000-0000-0000-0000-00000000A001'
const markerKey = createHash('sha256').update(simulatorId).digest('hex')
const privateEntry = 'SYNTHETIC_PRIVATE_MARKER_ENTRY'
const pending = { sessionId: 'synthetic-ios-inventory-session', revision: 'synthetic-ios-first-revision' }
const blocked = { ...pending, revision: 'synthetic-ios-next-revision', state: 'unavailable', busy: false }
const refusal = 'already in use (SYNTHETIC_PRIVATE_REFUSAL_DETAIL)'

function iosBootQuarantine(t) {
    const root = mkdtempSync(join(tmpdir(), 'tether-ios-marker-'))
    t.after(() => rmSync(root, { recursive: true, force: true }))
    const state = join(root, 'daemon')
    const store = join(state, 'FleetShutdown')
    const marker = join(store, markerKey)
    mkdirSync(marker, { recursive: true, mode: 0o700 })
    const calls = []
    const messages = []
    const replacement = {}
    let restarted = false
    // Only the disposable filesystem is real. Keep all quarantine observations
    // favorable so they cannot be used as substitutes for validating the marker.
    const options = {
        marker,
        pending,
        daemon: {
            ...daemon(['starting', 'state']),
            signalCode: 'SIGKILL',
            done: Promise.resolve(),
            kill(signal) {
                assert.equal(signal, 'SIGKILL')
                calls.push('kill')
                return true
            },
        },
        boot: { android: false, checkHeld: async () => {} },
        start(command, args) {
            assert.ok(command === 'tether-fleet' && args.join(' ') === `doctor worker --state-dir ${state} --json`)
            calls.push('doctor')
            return {
                done: Promise.resolve(),
                exitCode: 1,
                output: JSON.stringify({ ok: false, common: [{ id: 'shared_cleanup', status: 'fail' }] }),
                errors: '',
            }
        },
        restart() {
            calls.push('restart')
            restarted = true
            return replacement
        },
        until: async (_label, check) => check(),
        inventoryRows: async () => restarted ? [blocked] : [],
        challenger: {
            async call(sessionId, tool, args, expectError) {
                assert.ok(sessionId === blocked.sessionId && tool === 'connect_device'
                    && args.revision === blocked.revision && expectError === true)
                calls.push('refuse')
                return refusal
            },
        },
        progress: line => messages.push(line),
    }
    return { options, root, store, marker, calls, messages, replacement }
}

function assertPrivateDiagnostics(fixture, error) {
    const output = [...fixture.messages, error?.stack ?? ''].join('\n')
    for (const value of [fixture.root, markerKey, simulatorId, privateEntry, pending.sessionId,
        pending.revision, blocked.revision, 'SYNTHETIC_PRIVATE_REFUSAL_DETAIL']) {
        assert.ok(!output.includes(value), 'quarantine diagnostics included a private value')
    }
}

async function assertMarkerRejected(fixture) {
    await assert.rejects(verifyQuarantine(fixture.options), error => {
        assertPrivateDiagnostics(fixture, error)
        assert.match(error.message, /marker|store|directory/i)
        assert.match(error.message, /unsafe|invalid|mode|permission|nonempty|not empty|chang|replac/i)
        return true
    }, 'expected iOS boot quarantine to reject the marker evidence')
}

test('iOS boot quarantine credits an unchanged private store and empty marker', async t => {
    const fixture = iosBootQuarantine(t)
    const before = [fixture.store, fixture.marker].map(path => lstatSync(path))
    for (const info of before) {
        assert.equal(info.isDirectory(), true)
        assert.equal(info.uid, process.getuid())
        assert.equal(info.mode & 0o7777, 0o700)
    }
    assert.deepEqual(readdirSync(fixture.marker), [])
    const result = await verifyQuarantine(fixture.options)
    assert.ok(result.blocked === blocked && result.replacement === fixture.replacement)
    assert.deepEqual(fixture.calls, ['kill', 'doctor', 'restart', 'refuse'])
    assert.ok(fixture.messages.some(line => line.includes('denied the quarantined device')))
    assertPrivateDiagnostics(fixture)
    for (const [index, path] of [fixture.store, fixture.marker].entries()) {
        const after = lstatSync(path)
        assert.equal(after.dev, before[index].dev)
        assert.equal(after.ino, before[index].ino)
    }
    assert.deepEqual(readdirSync(fixture.marker), [])
})

for (const [shape, arrange] of [
    ['a regular file marker', ({ marker }) => {
        rmSync(marker, { recursive: true })
        writeFileSync(marker, privateEntry, { mode: 0o600 })
    }],
    ['a marker symlink to a valid directory', ({ root, marker }) => {
        const target = join(root, privateEntry)
        renameSync(marker, target)
        symlinkSync(target, marker)
    }],
    ['a store symlink to a valid directory', ({ root, store }) => {
        const target = join(root, privateEntry)
        renameSync(store, target)
        symlinkSync(target, store)
    }],
    ['a store with group access', ({ store }) => chmodSync(store, 0o750)],
    ['a marker with group access', ({ marker }) => chmodSync(marker, 0o750)],
    ['a marker with a special permission bit', ({ marker }) => chmodSync(marker, 0o1700)],
    ['a nonempty marker', ({ marker }) => writeFileSync(join(marker, privateEntry), '')],
]) {
    test(`iOS boot quarantine rejects ${shape} before killing`, async t => {
        const fixture = iosBootQuarantine(t)
        arrange(fixture)
        await assertMarkerRejected(fixture)
        assert.deepEqual(fixture.calls, [])
        assert.deepEqual(fixture.messages, [])
    })
}

for (const [entry, replace] of [
    ['store', ({ root, store, marker }) => {
        const original = join(root, 'original-store')
        renameSync(store, original)
        mkdirSync(store, { mode: 0o700 })
        // Preserve the marker inode so this case depends on the store identity.
        renameSync(join(original, markerKey), marker)
    }],
    ['marker', ({ root, marker }) => {
        renameSync(marker, join(root, 'original-marker'))
        mkdirSync(marker, { mode: 0o700 })
    }],
]) {
    test(`iOS boot quarantine rejects a replaced ${entry} before killing`, async t => {
        const fixture = iosBootQuarantine(t)
        fixture.options.boot.checkHeld = async () => replace(fixture)
        await assertMarkerRejected(fixture)
        assert.deepEqual(fixture.calls, [])
        assert.deepEqual(fixture.messages, [])
    })

    test(`iOS boot quarantine rejects a replaced ${entry} after restarting`, async t => {
        const fixture = iosBootQuarantine(t)
        const inventoryRows = fixture.options.inventoryRows
        let messagesBeforeReplacement
        fixture.options.inventoryRows = async () => {
            const rows = await inventoryRows()
            if (rows.length) {
                messagesBeforeReplacement = fixture.messages.length
                replace(fixture)
            }
            return rows
        }
        await assertMarkerRejected(fixture)
        assert.ok(fixture.calls.includes('restart'))
        assert.equal(fixture.messages.length, messagesBeforeReplacement)
        assert.ok(fixture.messages.every(line => !line.includes('denied the quarantined device')))
    })
}

test('iOS boot quarantine rejects a marker made nonempty during the replacement refusal', async t => {
    const fixture = iosBootQuarantine(t)
    const call = fixture.options.challenger.call
    let messagesBeforeRefusal
    fixture.options.challenger.call = async (...args) => {
        const result = await call(...args)
        messagesBeforeRefusal = fixture.messages.length
        writeFileSync(join(fixture.marker, privateEntry), '')
        return result
    }
    await assertMarkerRejected(fixture)
    assert.deepEqual(fixture.calls, ['kill', 'doctor', 'restart', 'refuse'])
    assert.equal(fixture.messages.length, messagesBeforeRefusal)
    assert.ok(fixture.messages.every(line => !line.includes('denied the quarantined device')))
})
