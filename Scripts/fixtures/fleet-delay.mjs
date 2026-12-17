// Add propagation delay only to the test daemon's connection to a local
// temporary hub. No system routing changes. Never inspect or log payloads.
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { connect, createServer } from 'node:net'
import { Readable } from 'node:stream'
import { pipeline } from 'node:stream/promises'
import { setTimeout as delay } from 'node:timers/promises'

export async function delayedHub(context, upstream, ms) {
    assert.match(upstream, /^127\.0\.0\.1:[1-9]\d{0,4}$/)
    const port = Number(upstream.split(':')[1])
    assert.ok(port <= 65535)
    assert.ok(Number.isInteger(ms) && ms >= 1 && ms <= 250)
    const connections = new Set()
    const server = createServer({ allowHalfOpen: true }, client => {
        const remote = connect({ host: '127.0.0.1', port, allowHalfOpen: true })
        const close = () => {
            remote.destroy()
            client.destroy()
        }
        connections.add(close)
        // Let adjacent chunks fly concurrently while preserving byte order.
        // Bound the number in flight and propagate downstream backpressure.
        const forward = (from, to) => {
            // Node 26.15 destroys a socket when its default async iterator
            // reaches EOF. A FIN ends only this direction. Keep the socket
            // writable until the opposite pipeline has drained its reply.
            const input = Readable.from(from.iterator({ destroyOnReturn: false }), { objectMode: false })
            return pipeline(input.map(async (chunk, { signal }) => {
                await delay(ms, undefined, { signal })
                return chunk
            }, { concurrency: 16, highWaterMark: 16 }), to)
        }
        Promise.all([forward(client, remote), forward(remote, client)])
            .catch(close).finally(() => connections.delete(close))
    })
    server.maxConnections = 32
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
    context.after(async () => {
        const closed = once(server, 'close')
        server.close()
        for (const close of connections) close()
        await closed
    })
    return 'http://127.0.0.1:' + server.address().port
}
