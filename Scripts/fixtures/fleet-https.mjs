// Optional local HTTPS exercise. Only this Node test process trusts the
// temporary certificate. Never install it in the system trust store.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { join } from 'node:path'
import { getCACertificates, setDefaultCACertificates } from 'node:tls'
import { setTimeout as delay } from 'node:timers/promises'
import { certificates } from './fleet-certificates.mjs'

export async function proxy(context, directory, upstream, children) {
    assert.notEqual(process.env.NODE_TLS_REJECT_UNAUTHORIZED, '0')
    const probe = createServer()
    probe.listen(0, '127.0.0.1')
    await once(probe, 'listening')
    const { port } = probe.address()
    const address = '127.0.0.1:' + port
    await new Promise(resolve => probe.close(resolve))
    const origin = 'https://' + address
    const { ca, admin, rotate } = certificates(directory, port)
    const previous = getCACertificates()
    setDefaultCACertificates([ca])
    context.after(() => setDefaultCACertificates(previous))
    writeFileSync(join(directory, 'Caddyfile'), `{
    admin ${admin}
    auto_https off
    skip_install_trust
}
${origin} {
    bind 127.0.0.1
    tls test.pem key.pem
    reverse_proxy ${upstream}
}
`)
    const child = spawn('caddy', ['run', '--config', 'Caddyfile'], {
        cwd: directory, stdio: 'ignore',
        env: { HOME: directory, PATH: process.env.PATH, XDG_DATA_HOME: directory, XDG_CONFIG_HOME: directory },
    })
    child.done = new Promise(resolve => child.once('close', resolve))
    const ready = once(child, 'spawn')
    children.push(child)
    await ready
    for (let attempt = 0; attempt < 50; attempt++) {
        assert.equal(child.exitCode, null, 'Caddy stopped before the health check')
        try {
            const response = await fetch(origin + '/healthz', { redirect: 'error', signal: AbortSignal.timeout(1000) })
            if (response.status === 200 && response.headers.get('x-tether-hub') === 'ok'
                && await response.text() === 'ok\n') return { origin, rotate }
        } catch { /* listener not ready yet */ }
        await delay(100)
    }
    throw new Error('Local Caddy did not serve the expected Fleet health response')
}

// Exercise the real WSS admission path independently of the MCP connection.
// Replies are length-prefixed JSON and can straddle WebSocket messages.
export async function queueProbe(origin, token, { sessionId, revision }, held, refresh = false) {
    const url = new URL('/api/v1/devices/any', origin)
    assert.equal(url.protocol, 'https:')
    assert.equal(url.hostname, '127.0.0.1')
    url.protocol = 'wss:'
    url.searchParams.set('wait', '15')
    url.searchParams.set('candidate', sessionId + '.' + revision)
    const socket = new WebSocket(url, { headers: {
        authorization: 'Bearer ' + token,
        'tether-automatic-queue': '1',
        'tether-queue-remaining-ms': refresh ? '4000' : held ? '250' : '15000',
        ...(refresh ? { 'tether-queue-refresh': '1' } : {}),
    } })
    socket.binaryType = 'arraybuffer'
    const reply = () => new Promise((resolve, reject) => {
        let data = Buffer.alloc(0)
        const timer = setTimeout(() => fail('timed out'), held ? 5000 : 20000)
        function cleanup() {
            clearTimeout(timer)
            socket.onclose = socket.onerror = socket.onmessage = null
        }
        function fail(reason) {
            cleanup()
            reject(new Error('Fleet WSS queue ' + reason))
        }
        socket.onerror = () => fail('connection failed')
        socket.onclose = () => fail('closed without a reply')
        socket.onmessage = event => {
            if (!(event.data instanceof ArrayBuffer) || data.length + event.data.byteLength > 4096) {
                return fail('unexpected frame')
            }
            data = Buffer.concat([data, Buffer.from(event.data)])
            if (data.length < 4) return
            const size = data.readUInt32BE(0)
            if (!size || size > 4092 || data.length > size + 4) return fail('invalid length')
            if (data.length < size + 4) return
            cleanup()
            try { resolve(JSON.parse(data.subarray(4).toString())) }
            catch { fail('invalid JSON') }
        }
    })
    function send(value) {
        const body = Buffer.from(JSON.stringify(value))
        const length = Buffer.alloc(4)
        length.writeUInt32BE(body.length)
        socket.send(Buffer.concat([length, body]))
    }
    try {
        let result = await reply()
        if (refresh) {
            assert.equal(result.status, 'queue_refresh')
            const expired = reply()
            send(null)
            result = await expired
        }
        if (held) {
            assert.ok(result.status === 'failed' && result.message === 'Device queue wait expired.')
            return
        }
        assert.ok(result.status === 'selected' && result.session === sessionId && result.revision === revision)
        const released = reply()
        send({ tool: 'disconnect_device', arguments: {} })
        assert.equal((await released).status, 'released')
    } finally {
        socket.close()
    }
}
