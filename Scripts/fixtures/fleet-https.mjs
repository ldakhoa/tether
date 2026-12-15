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
