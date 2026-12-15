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
