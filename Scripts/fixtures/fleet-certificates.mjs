// A single test CA signs two distinct leaf keys. Trust stays confined to
// this test process. Caddy's reload socket lives in the private test root.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { X509Certificate } from 'node:crypto'
import { once } from 'node:events'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { connect } from 'node:tls'

export function certificates(directory, port) {
    const options = {
        cwd: directory, stdio: 'pipe', timeout: 15000,
        env: { HOME: directory, PATH: process.env.PATH, XDG_DATA_HOME: directory, XDG_CONFIG_HOME: directory },
    }
    const admin = 'unix/./reload.sock'
    const openssl = (...args) => execFileSync('openssl', args, options)
    const key = ['-new', '-nodes', '-newkey', 'rsa:2048']
    openssl('req', ...key, '-x509', '-days', '1', '-subj', '/CN=Fleet test CA',
        '-addext', 'basicConstraints=critical,CA:TRUE', '-keyout', 'ca.key', '-out', 'ca.pem')
    const ca = readFileSync(join(directory, 'ca.pem'), 'utf8')
    writeFileSync(join(directory, 'leaf.ext'), 'basicConstraints=CA:FALSE\nsubjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n')
    function issue(serial) {
        openssl('req', ...key, '-subj', '/CN=localhost', '-keyout', 'key.pem', '-out', 'leaf.csr')
        openssl('x509', '-req', '-in', 'leaf.csr', '-CA', 'ca.pem', '-CAkey', 'ca.key',
            '-set_serial', serial, '-days', '1', '-extfile', 'leaf.ext', '-out', 'test.pem')
        return new X509Certificate(readFileSync(join(directory, 'test.pem'))).fingerprint256
    }
    async function fingerprint() {
        const socket = connect({ host: '127.0.0.1', port, ca, rejectUnauthorized: true })
        try {
            await once(socket, 'secureConnect', { signal: AbortSignal.timeout(5000) })
            assert.ok(socket.authorized)
            return socket.getPeerCertificate().fingerprint256
        } finally {
            socket.destroy()
        }
    }
    const initial = issue('1')
    return {
        ca, admin,
        async rotate() {
            assert.equal(await fingerprint(), initial)
            const next = issue('2')
            assert.notEqual(initial, next)
            execFileSync('caddy', ['reload', '--config', 'Caddyfile', '--address', admin, '--force'], options)
            assert.equal(await fingerprint(), next)
        },
    }
}
