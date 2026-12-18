import assert from 'node:assert/strict'
import test from 'node:test'
import { simulatorBootWindow } from './fleet-shutdown.mjs'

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
