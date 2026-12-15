import assert from 'node:assert/strict'
import { once } from 'node:events'
import { createServer, connect } from 'node:net'
import { randomBytes } from 'node:crypto'
import test from 'node:test'
import { delayedHub } from './fleet-delay.mjs'

test('test delay only accepts bounded delays and exact IPv4 loopback', async t => {
    for (const address of ['example.com:1', '127.0.0.1:0', '127.0.0.1:65536', '127.0.0.1:1/path']) {
        await assert.rejects(delayedHub(t, address, 50))
    }
    for (const ms of [0, 251, NaN, 1.5]) await assert.rejects(delayedHub(t, '127.0.0.1:1', ms))
})

test('test delay preserves bytes, order and half-close in both directions', { timeout: 6000 }, async t => {
    const echo = createServer({ allowHalfOpen: true }, socket => socket.pipe(socket))
    echo.listen(0, '127.0.0.1')
    await once(echo, 'listening')
    t.after(() => echo.close())
    const url = new URL(await delayedHub(t, '127.0.0.1:' + echo.address().port, 50))
    const payload = randomBytes(1024 * 1024)
    const socket = connect({ host: url.hostname, port: Number(url.port) })
    const start = performance.now()
    socket.end(payload)
    const chunks = []
    for await (const chunk of socket) {
        if (!chunks.length) assert.ok(performance.now() - start >= 95)
        chunks.push(chunk)
    }
    assert.ok(Buffer.concat(chunks).equals(payload))
})

test('upstream FIN still permits a complete delayed client reply', { timeout: 6000 }, async t => {
    const upstream = createServer({ allowHalfOpen: true })
    upstream.listen(0, '127.0.0.1')
    await once(upstream, 'listening')
    t.after(() => upstream.close())
    const url = new URL(await delayedHub(t, '127.0.0.1:' + upstream.address().port, 10))
    const accepted = once(upstream, 'connection')
    const client = connect({ host: url.hostname, port: Number(url.port), allowHalfOpen: true })
    const [peer] = await accepted
    t.after(() => {
        peer.destroy()
        client.destroy()
    })
    const chunks = []
    const received = once(client, 'end')
    client.on('data', chunk => chunks.push(chunk))
    peer.end('request')
    await received
    assert.equal(Buffer.concat(chunks).toString(), 'request')
    const response = randomBytes(2 * 1024 * 1024)
    client.end(response)
    const reply = []
    for await (const chunk of peer) reply.push(chunk)
    assert.ok(Buffer.concat(reply).equals(response))
})

test('refused upstream closes the client without a pending delay', { timeout: 6000 }, async t => {
    const upstream = createServer()
    upstream.listen(0, '127.0.0.1')
    await once(upstream, 'listening')
    const url = new URL(await delayedHub(t, '127.0.0.1:' + upstream.address().port, 250))
    const closed = once(upstream, 'close')
    upstream.close()
    await closed
    const client = connect({ host: url.hostname, port: Number(url.port) })
    const done = once(client, 'close')
    client.resume()
    await done
    assert.equal(client.bytesRead, 0)
})
