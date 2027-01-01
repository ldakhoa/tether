import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { admissionSample, inventorySample, ownershipSample, wireSample, proofStages, leaseEndings, lastWorkerCheck, simulatorBootStages, suiteDiagnostics, suiteExit } from './fleet-diagnostics.mjs'

test('the live suite distinguishes command admission from losing a running hold', () => {
    const cli = new URL('../../Core/crates/tether-fleet-client/src/session.rs', import.meta.url)
    const names = /pub const (NO_DEVICE|HOLD_LOST): i32 = (\d+);/g
    const values = Array.from(readFileSync(cli, 'utf8').matchAll(names), ([, name, code]) => [name, Number(code)])
    assert.deepEqual(suiteExit, Object.fromEntries(values))
})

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

test('a missing cold read preserves the exact pending seed diagnostic only', () => {
    const pending = 'worker check: ios network-cache-pending seed'
    const stderr = pending + '\nError: worker check: ios network-cache resume'
    assert.deepEqual(suiteDiagnostics(stderr), ['private cache disk count pending at seed'])
    assert.equal(lastWorkerCheck(stderr), 'worker check: ios network-cache resume')
    assert.deepEqual(suiteDiagnostics(pending + ' secret'), [])
    assert.deepEqual(suiteDiagnostics(pending.replace('seed', 'resume')), [])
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
    for (const stage of ['network-inherited', 'network-http', 'network-cache', 'network-route',
        'network-listener', 'network-cache-port', 'network-cache-flush', 'network-cache-lookup', 'network-cache-task',
        'network-cache-directory', 'network-cache-open', 'network-cache-content', 'network-cache-disk',
        'network-cache-policy', 'network-cache-capacity']) {
        const line = 'worker check: ios ' + stage + ' seed'
        assert.equal(lastWorkerCheck('Error: ' + line), line)
        assert.equal(lastWorkerCheck(line + ' private value'), undefined)
    }
    const pending = 'worker check: ios network-cache-pending '
    assert.equal(lastWorkerCheck(pending + 'seed'), pending + 'seed')
    assert.equal(lastWorkerCheck(pending + 'seed private'), undefined)
    assert.equal(lastWorkerCheck(pending + 'resume'), undefined)
    assert.equal(lastWorkerCheck(pending + 'reinstall'), undefined)
    assert.equal(lastWorkerCheck('worker check: ios cookie resume'), 'worker check: ios cookie resume')
    assert.equal(lastWorkerCheck('worker check: ios cookie resume secret'), undefined)
    assert.equal(lastWorkerCheck('worker check: ios microphone denial'), 'worker check: ios microphone denial')
    assert.equal(lastWorkerCheck('worker check: ios location grant'), 'worker check: ios location grant')
    assert.equal(lastWorkerCheck('worker check: state 1 -25300 3 1 2'), 'worker check: probe state failure')
    assert.equal(lastWorkerCheck('worker check: state 1 -25300 3 1 2 private'), undefined)
    assert.equal(lastWorkerCheck('worker check: private token'), undefined)
    // The stages of the iOS driver before its first probe: listing simulators, then the device.
    assert.equal(lastWorkerCheck('worker check: ios inventory\nError: worker check: ios inventory timeout'),
        'worker check: ios inventory timeout')
    assert.equal(lastWorkerCheck('Error: worker check: ios private inventory failed'),
        'worker check: ios private inventory failed')
    assert.equal(lastWorkerCheck('worker check: ios inventory\nError: worker check: ios device not listed'),
        'worker check: ios device not listed')
    assert.equal(lastWorkerCheck('worker check: ios inventory\nworker check: ios identity\nAssertionError [ERR_ASSERTION]: Expected values'),
        'worker check: ios identity')
    assert.equal(lastWorkerCheck('worker check: ios inventory timeout /private/path'), undefined)
    assert.equal(lastWorkerCheck('worker check: ios inventory killed'), undefined)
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

test('simulator inventory accepts one complete numeric sample even if admission never finished', () => {
    const prefix = 'tether-fleet: Inventory '
    const sample = { elapsedUs: 60_000_003, proofAttempts: 5 }
    const line = prefix + JSON.stringify(sample)
    assert.deepEqual(inventorySample('private\r\n' + line +
        '\r\ntether-fleet: Simulator inventory deadline exceeded.\r\n'), sample)
    const fast = { elapsedUs: 42, proofAttempts: 0 }
    assert.deepEqual(inventorySample(prefix + JSON.stringify(fast) + '\n'), fast)
    for (const bad of [line, 'driver ' + line + '\n', line + '\n' + line + '\n', line + '\n' + prefix,
        prefix + '{\n', line + ' private\n', line.replace('{', '{"elapsedUs":1,') + '\n']) {
        assert.equal(inventorySample(bad), undefined)
    }
    for (const patch of [{ elapsedUs: -1 }, { elapsedUs: 'private' }, { elapsedUs: 1e19 },
        { proofAttempts: -1 }, { proofAttempts: 1.5 }, { proofAttempts: undefined }, { tag: 'private' }]) {
        assert.equal(inventorySample(prefix + JSON.stringify({ ...sample, ...patch }) + '\n'), undefined)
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

test('proof stages keep stalled checks and exclude arbitrary child output', () => {
    const start = 'Fleet proof received 0\nFleet proof provider 9\n'
    const first = start + 'Fleet proof completed 12\nFleet proof replied 14\n'
    assert.deepEqual(proofStages(first + 'token=secret\n' + start + 'Fleet proof completed 1', 'host'), {
        checks: 2, lastUs: { received: 0, provider: 9 },
        maxUs: { received: 0, provider: 9, completed: 12, replied: 14 },
    })
    for (const bad of [start, 'Fleet proof completed 1\n', 'Fleet proof completed 9007199254740992\n',
        'Fleet proof completed 10 secret\n', 'Fleet proof token 12\n']) {
        assert.equal(proofStages(start + bad, 'host'), undefined)
    }
    assert.equal(proofStages(first, 'hub'), undefined)
    const hub = 'Fleet proof received 0\nFleet proof dequeued 8\nFleet proof authorized 10\nFleet proof sent 12\n'
    assert.deepEqual(proofStages(hub, 'hub').lastUs, { received: 0, dequeued: 8, authorized: 10, sent: 12 })
})

test('lease diagnostics keep separate attempts without copying host output', () => {
    const closed = 'Fleet lease Disconnect 0 0\r\n'
    const timeout = 'Fleet lease RenewalTimeout 3 4000123\n'
    assert.deepEqual(leaseEndings(closed + 'private-key\n' + timeout + 'Fleet lease Interrupted 0 0'), [
        { reason: 'Disconnect', attempts: 0, peakUs: 0 },
        { reason: 'RenewalTimeout', attempts: 3, peakUs: 4000123 },
    ])
    for (const bad of ['Unknown 1 2', 'PeerDuringCall 1 2 private', 'RenewalDenied 0 0', 'Idle -1 3',
        'Interrupted 0 5', 'Disconnect 1 9007199254740992']) {
        assert.deepEqual(leaseEndings(timeout + 'Fleet lease ' + bad + '\n'), [])
    }
    assert.deepEqual(leaseEndings(closed.repeat(33)), [])
})

test('renewal breakdown binds one bounded sample to the peak of its lease', () => {
    const end = 'Fleet lease RenewalTimeout 3 4000123\n'
    const sample = 'Fleet renewal 4000123 1 13 682 0\r\n'
    const closed = 'Fleet renewal 30 1 24 - 1\nFleet lease Disconnect 1 30\n'
    assert.deepEqual(leaseEndings('private\n' + sample + end + closed), [
        { reason: 'RenewalTimeout', attempts: 3, peakUs: 4000123,
            slowest: { elapsedUs: 4000123, polls: 1, pollUs: 13, firstWakeUs: 682, ready: false } },
        { reason: 'Disconnect', attempts: 1, peakUs: 30,
            slowest: { elapsedUs: 30, polls: 1, pollUs: 24, firstWakeUs: null, ready: true } },
    ])
    for (const bad of ['30 1 23 - 1', '4000123 0 0 0 0', '4000123 1 5000000 - 1', '4000123 1 0 4000124 0',
        '4000123 1 1 12 0 secret', '4000123 9007199254740992 1 - 1', '4000123 1 1 - 2']) {
        assert.deepEqual(leaseEndings('Fleet renewal ' + bad + '\n' + end), [])
    }
    for (const bad of [sample + sample + end, sample + 'unexpected\n' + end, sample + closed, end + sample]) {
        assert.deepEqual(leaseEndings(bad), [])
    }
})

test('separates the Mac registration lookup and lease renewal from the Rust provider clock', () => {
    const start = 'Fleet callback received 2\nFleet callback registry 81\n'
    const first = 'Fleet proof received 0\n' + start + 'Fleet callback renewed 112\n'
    assert.deepEqual(proofStages(first + start, 'callback'), {
        checks: 2, lastUs: { received: 2, registry: 81 },
        maxUs: { received: 2, registry: 81, renewed: 112 },
    })
    assert.deepEqual(proofStages(first, 'host').lastUs, { received: 0 })
    for (const invalid of ['renewed 80', 'renewed 92 private', 'received 2', 'unknown 90']) {
        assert.equal(proofStages(start + 'Fleet callback ' + invalid + '\n', 'callback'), undefined)
    }
})

test('wire samples pair exactly two complete streams without exposing stderr', () => {
    const mac = 'Fleet wire mac received 40 65536 submitted 8 8192'
    const mcp = 'Fleet wire mcp received 3 255 submitted 200 47832'
    const sample = {
        mac: { received: 40, maxReceivedBytes: 65536, submitted: 8, maxSubmittedBytes: 8192 },
        mcp: { received: 3, maxReceivedBytes: 255, submitted: 200, maxSubmittedBytes: 47832 },
    }
    assert.deepEqual(wireSample(mac + '\n' + mcp + '\n'), sample)
    assert.deepEqual(wireSample('private\n' + mcp + '\r\nprivate\n' + mac + '\r\n'), sample)
    for (const other of [mac, '', mcp + '\n' + mcp, mcp + ' token', mcp.replace('mcp', 'other'),
        mcp.replace('255', '65537'), mcp.replace(' 3 ', ' 0 '), mcp.replace(' 3 ', ' 9007199254740992 ')]) {
        assert.equal(wireSample(mac + '\n' + other + '\n'), undefined)
    }
    assert.equal(wireSample(mac + '\n' + mcp), undefined)
})
