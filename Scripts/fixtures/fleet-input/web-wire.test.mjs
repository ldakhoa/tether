import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import { webWireSample } from '../fleet-browser.mjs'

const probe = readFileSync(new URL('./web-wire.js', import.meta.url), 'utf8')
function page(url, frame = false) {
    class Socket extends EventTarget {
        static OPEN = 1
        readyState = 1
        constructor(url) { super(); this.url = url }
        send(value) { if (value === null) throw new Error('send failed') }
    }
    const history = {
        state: { test: true },
        replaceState(state, _, url) { assert.equal(state, this.state); window.location = url },
    }
    const window = { location: new URL(url), WebSocket: Socket, structuredClone, URL, history }
    window.window = window
    window.top = frame ? {} : window
    runInNewContext(probe, window)
    return window
}

const origin = 'http://127.0.0.1:4321/h/demo/'
const remote = 'ws://127.0.0.1:4321/h/demo/ws'
test('browser probe is confined to an isolated loopback Remote and one socket', () => {
    for (const url of ['http://example.org/h/demo/', 'https://127.0.0.1/h/demo/', origin + 'more', 'http://127.0.0.1:4321/']) {
        assert.equal(page(url).__fleetSizes, undefined)
    }
    assert.equal(page(origin, true).__fleetSizes, undefined)
    const guest = page(origin)
    for (const url of [remote + 'x', remote + '?secret', remote.replace('4321', '1234')]) {
        const socket = new guest.WebSocket(url)
        socket.send(new Uint8Array(42))
    }
    assert.equal(guest.__fleetSizes().sockets, 0)
    assert.equal(guest.__fleetSizes().sent.count, 0)
})

test('counts binary messages separately from the video timeline and preserves send failures', () => {
    const guest = page(origin + '?session=opaque#pair')
    assert.equal(guest.location.searchParams.get('bench'), '1')
    assert.equal(guest.location.searchParams.get('session'), 'opaque')
    assert.equal(guest.location.hash, '#pair')
    const frames = [{ keyframe: true, bytes: 1024 * 1024 + 9, arrivedMs: 120.1, decodedMs: 123, drawnMs: 125.14 },
        { keyframe: false, bytes: 15, arrivedMs: 151, decodedMs: 156, drawnMs: 159 }]
    guest.tetherBench = { snapshot: () => ({ frames, keyframeRequests: [] }) }
    const socket = new guest.WebSocket(remote)
    assert.throws(() => socket.send(null), /send failed/)
    socket.send(new Uint8Array(8))
    socket.send(new Uint8Array(40).subarray(4, 34))
    socket.dispatchEvent(new MessageEvent('message', { data: new ArrayBuffer(1024 * 1024) }))
    const result = webWireSample(guest.__fleetSizes())
    assert.deepEqual(result, {
        firstKeyMs: 120, firstDrawMs: 125, keyToDrawMs: 5.04, keyframeRequests: 0,
        received: { count: 1, maxBytes: 1024 * 1024 }, sent: { count: 2, maxBytes: 30 },
        key: { count: 1, maxBytes: 1024 * 1024 + 9 }, delta: { count: 1, maxBytes: 15 },
    })
    const more = guest.__fleetSizes()
    more.sent.count = -1
    assert.throws(() => webWireSample(more))
    assert.deepEqual(webWireSample(guest.__fleetSizes()), result)
    socket.dispatchEvent(new MessageEvent('message', { data: 'sensitive' }))
    assert.throws(() => webWireSample(guest.__fleetSizes()), /clean remote/)
    assert.ok(!JSON.stringify(guest.__fleetSizes()).includes('sensitive'))
})

test('browser wire measurement requires both legs and a keyframe, rejects extra connections, errors and oversized messages', () => {
    const row = { count: 2, maxBytes: 1024 * 1024, extra: 'private' }
    const empty = { count: 0, maxBytes: 0 }
    const good = { sockets: 1, errors: 0, sent: row, received: row, key: row, delta: empty,
        firstKeyMs: 1, firstDrawMs: 2, keyframeRequests: 1 }
    assert.ok(!JSON.stringify(webWireSample(good)).includes('private'))
    for (const patch of [{ sockets: 2 }, { errors: 1 }, { received: undefined }, { sent: empty }, { key: empty },
        { firstKeyMs: -1 }, { firstDrawMs: 0 }, { firstDrawMs: NaN }, { keyframeRequests: -1 },
        { delta: { count: 0, maxBytes: 1 } }, { key: { count: 1, maxBytes: NaN } },
        ...['sent', 'received'].map(name => ({ [name]: { count: 1, maxBytes: 1024 * 1024 + 1 } }))]) {
        assert.throws(() => webWireSample({ ...good, ...patch }))
    }
})
