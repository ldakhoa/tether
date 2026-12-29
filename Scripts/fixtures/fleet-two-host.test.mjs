import assert from 'node:assert/strict'
import { once } from 'node:events'
import { createServer } from 'node:http'
import { resolve } from 'node:path'
import test from 'node:test'
import { checkSetup, exercise, targets } from './fleet-two-host.mjs'

const fixture = {
    mode: 'simulation', origin: 'http://127.0.0.1:4000',
    human: 'member', interactive: 'interactive', ci: 'ci', tokenId: 'id',
    cookie: 'test-cookie', mcp: resolve('synthetic-mcp'),
}

test('no implicit hub, real endpoint or missing actor can start the two-host simulation', async () => {
    checkSetup(fixture)
    const unexpected = () => assert.fail('Tried to use an unconfigured fixture.')
    for (const bad of [
        undefined, {}, { ...fixture, mode: 'live' }, { ...fixture, human: fixture.ci },
        { ...fixture, cookie: ' ' }, { ...fixture, origin: [fixture.origin] },
        ...Object.keys(fixture).map(key => ({ ...fixture, [key]: '' })),
        ...['http://localhost', 'http://127.0.0.1:65536', 'http://127.0.0.1:0',
            'http://127.0.0.1:80/', 'http://127.0.0.1:80@example.org', 'https://example.org']
            .map(origin => ({ ...fixture, origin })),
    ]) {
        await assert.rejects(exercise(bad, unexpected, unexpected), /private loopback fixture/)
    }
})

test('a missing membership or wrong token scope stops before any claim or booking', async () => {
    const requests = []
    let tokens = []
    const server = createServer((request, response) => {
        requests.push([request.method, request.url])
        response.setHeader('content-type', 'application/json')
        response.end(JSON.stringify(request.url === '/api/account'
            ? { tokens } : { kind: 'library', scope: 'library', hub: {} }))
    })
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
    const config = { ...fixture, origin: 'http://127.0.0.1:' + server.address().port }
    const run = () => exercise(config, () => assert.fail('unexpected action'), () => {})
    try {
        await assert.rejects(run, assert.AssertionError)
        assert.deepEqual(requests, [['GET', '/api/account']])
        requests.length = 0
        tokens = [{ id: config.tokenId, devices: true, expired: false }]
        await assert.rejects(run, assert.AssertionError)
        assert.deepEqual(requests, [['GET', '/api/account'], ['GET', '/api/v1/token']])
    } finally {
        server.closeAllConnections()
        server.close()
    }
})

test('only the two explicit, ready offers on independent hosts qualify', () => {
    const first = { name: 'Guest', host: 'A', sessionId: 'one', revision: 'current',
        capabilities: ['ui_tree', 'single_use'], state: 'booted', busy: false, status: 'ready' }
    const studio = { ...first, name: 'Studio', host: 'B', sessionId: 'two', capabilities: ['ui_tree'] }
    assert.deepEqual(targets([studio, first]), { first, studio })
    for (const invalid of [
        [], [first], [first, null], [first, studio, studio], [first, { ...studio, host: first.host }],
        [first, { ...studio, sessionId: first.sessionId }], [first, { ...studio, capabilities: first.capabilities }],
        ...[{ status: 'unknown' }, { status: 'incompatible' }, { busy: true }, { state: 'shutdown' },
            { revision: null }, { capabilities: studio.capabilities }, { name: 'Other' }]
            .map(change => [{ ...first, ...change }, studio]),
    ]) assert.throws(() => targets(invalid), /distinct, ready synthetic hosts/)
})
