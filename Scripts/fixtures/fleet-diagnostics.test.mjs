import assert from 'node:assert/strict'
import test from 'node:test'
import { suiteDiagnostics } from './fleet-diagnostics.mjs'

test('distinguishes slow ownership proof, transport failure and release uncertainty', () => {
    assert.deepEqual(suiteDiagnostics([
        'tether-fleet: Boot result unknown. Release was not confirmed.',
        'tether-fleet: Fleet connection lost. Check the device state before repeating any input.',
    ].join('\n')), ['boot result unknown and release unconfirmed', 'connection lost'])
    assert.deepEqual(suiteDiagnostics([
        'tether-fleet: Device ownership check timed out.',
        'tether-fleet: Device connection lost. Release was not confirmed.',
        'tether-fleet: Device connection lost. Release was not confirmed.',
    ].join('\r\n')), ['ownership check timeout', 'release unconfirmed'])
    assert.deepEqual(suiteDiagnostics('tether-fleet: Fleet connection lost. Check the device state before repeating any input.'),
        ['connection lost'])
})

test('private command, watch and driver output never enters diagnostics', () => {
    assert.deepEqual(suiteDiagnostics([
        'tether-fleet: Watch the device: https://private.invalid/watch#token',
        'tether-fleet: Device ownership check timed out. /private/path',
        'driver: tether-fleet: Run cancelled.',
        'tether-fleet: External command exceeded its time limit.',
    ].join('\n')), ['command timeout'])
})
