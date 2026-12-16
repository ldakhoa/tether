import assert from 'node:assert/strict'
import test from 'node:test'
import { admissionSample, ownershipSample, lastWorkerCheck, simulatorBootStages, suiteDiagnostics } from './fleet-diagnostics.mjs'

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

test('boot progress accepts complete daemon records with fixed stages only', () => {
    const event = stage => JSON.stringify({ event: 'simulator_boot', stage, secret: 'private' })
    const output = ['null', '{', '{"event":"other","stage":"ready"}', event('state'),
        event('state private'), event(['ready']), event('display'), event('ready')].join('\r\n')
    assert.deepEqual(simulatorBootStages(output), ['state', 'display'])
    assert.deepEqual(simulatorBootStages(output + '\n'), ['state', 'display', 'ready'])
})

test('only exact CLI milestones and driver stages reach job logs', () => {
    const id = 'a1b2c3d4-1111-2222-3333-444444444444'
    assert.deepEqual(suiteDiagnostics([
        'tether-fleet: Preparing Fleet run ' + id,
        'tether-fleet: Started Fleet run ' + id + ' secret',
        'tether-fleet: Started Fleet run abc',
        'tether-fleet: Simulator inventory deadline exceeded.',
        'tether-fleet: Cannot read simulator inventory. /private',
        'tether-fleet: Cannot list available simulators with simctl.',
    ].join('\n')), ['preparing run', 'inventory deadline exceeded', 'inventory failed'])
    assert.deepEqual(suiteDiagnostics('tether-fleet: Started Fleet run ' + id), ['started run'])
    assert.equal(lastWorkerCheck('worker check: ios private identity\nworker check: ios private identity secret'),
        'worker check: ios private identity')
    assert.equal(lastWorkerCheck('Error: worker check: ios launch seed timeout'), 'worker check: ios launch seed timeout')
    assert.equal(lastWorkerCheck('worker check: background modes secret'), 'worker check: background modes')
    assert.equal(lastWorkerCheck('worker check: runtime grant'), 'worker check: runtime grant')
    assert.equal(lastWorkerCheck('worker check: private token'), undefined)
})

test('suite timings exclude unrelated output and reject ambiguous or unsafe samples', () => {
    const prefix = 'tether-fleet: Admission '
    const sample = { grants: 2, requestToGrantUs: 2100000, bootRequestUs: 9453200 }
    const line = prefix + JSON.stringify(sample)
    assert.deepEqual(admissionSample('secret\r\n' + line + '\r\nprivate'), sample)
    const warm = { ...sample, bootRequestUs: null }
    assert.deepEqual(admissionSample(prefix + JSON.stringify(warm)), warm)
    for (const bad of ['secret', prefix + '{', line + '\n' + line, 'driver ' + line]) {
        assert.equal(admissionSample(bad), undefined)
    }
    for (const patch of [{ grants: 0 }, { requestToGrantUs: -1 }, { token: 'private' },
        { bootRequestUs: 'secret' }, { bootRequestUs: undefined }, { bootRequestUs: 1e19 }]) {
        assert.equal(admissionSample(prefix + JSON.stringify({ ...sample, ...patch })), undefined)
    }
})

test('ownership timings distinguish incomplete writes, missing replies and late replies without forwarding stderr', () => {
    const sample = { checks: 2, maxReplyUs: 110, lastSentUs: 10, lastReplyUs: 5100000, lastElapsedUs: 5200000 }
    const line = patch => 'tether-fleet: Ownership ' + JSON.stringify({ ...sample, ...patch })
    for (const patch of [{}, { lastReplyUs: null }, { lastSentUs: null, lastReplyUs: null }]) {
        assert.deepEqual(ownershipSample('private\r\n' + line(patch) + '\r\nprivate'), { ...sample, ...patch })
    }
    for (const patch of [{ checks: 0 }, { maxReplyUs: -1 }, { lastElapsedUs: 1e19 },
        { lastReplyUs: 9 }, { lastReplyUs: 5200001 }, { lastSentUs: null }, { lastSentUs: 'secret' },
        { lastSentUs: 5200001, lastReplyUs: null }, { token: 'private' }, { lastReplyUs: undefined }]) {
        assert.equal(ownershipSample(line(patch)), undefined)
    }
    for (const bad of ['driver ' + line(), line() + '\n' + line(), 'tether-fleet: Ownership {']) {
        assert.equal(ownershipSample(bad), undefined)
    }
})
