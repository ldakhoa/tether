import assert from 'node:assert/strict'
import test from 'node:test'
import { bootStageCount, confirmBootInterrupted, simulatorBootWindow } from './fleet-shutdown.mjs'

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
