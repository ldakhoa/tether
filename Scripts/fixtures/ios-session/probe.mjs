import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, realpathSync } from 'node:fs'
import { isAbsolute, join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

export async function checkLogin(id, name, listing, execute = execFileSync, now = () => performance.now(), privateSet) {
    assert.match(id, /^[a-f0-9-]{36}$/i)
    const host = execute
    if (privateSet) {
        const { privateTarget, privateCommands } = await import('./private.mjs')
        privateTarget(privateSet, name, listing, 'Booted')
        execute = privateCommands(privateSet, process.cwd(), execute)
    } else assert.match(name, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
    const targets = Object.values(listing.devices).flat().filter(device => device.name === name)
    assert.deepEqual(targets.map(device => device.udid), [id])
    assert.equal(targets[0].state, 'Booted')
    // A Booted inventory row can precede service readiness on a cold runner.
    // Wait on this exact simulator without issuing a second boot or install.
    // The hosted VM can be slow even after bootstatus. Give every command
    // a finite share of one monotonic budget, without retrying a timeout.
    const deadline = now() + 480_000
    let phase = 'seed'
    function sim(command, ...args) {
        const started = now()
        const stage = command.replaceAll('_', '-') + ' ' + phase
        // On a hosted cold boot even the first launch acknowledgement can
        // exceed two minutes. Borrow from the same budget, never replay it.
        const limit = command === 'launch' && phase === 'seed' ? 240_000 : 120_000
        const timeout = Math.min(limit, Math.floor(deadline - started))
        if (timeout <= 0) throw new Error('worker check: ios ' + stage + ' deadline')
        console.error('worker check: ios ' + stage)
        let result, elapsed
        try {
            result = execute('xcrun', ['simctl', command, id, ...args], {
                encoding: 'utf8', stdio: 'pipe',
                timeout, killSignal: 'SIGKILL',
            }).trim()
        } catch (error) {
            // Never expose the raw command, simulator identifiers or sandbox paths.
            const reason = error.code === 'ETIMEDOUT' ? 'timeout'
                : Number.isInteger(error.status) ? 'exit ' + error.status : 'failed'
            throw new Error('worker check: ios ' + stage + ' ' + reason)
        } finally {
            elapsed = now() - started
            console.error('probe timing ' + stage + ' ' + Math.round(elapsed))
        }
        // A blocked host can deliver a nominal success late. Even the last
        // termination must finish in time before we accept the lease proof.
        if (elapsed >= timeout) throw new Error('worker check: ios ' + stage + ' timeout')
        return result
    }
    const app = 'dev.tether.sessionprobe'
    const launch = async (mode, expected) => {
        const data = sim('get_app_container', app, 'data')
        console.error('worker check: ios ' + mode + ' container')
        assert.ok(isAbsolute(data))
        const root = join(realpathSync(targets[0].dataPath), 'Containers', 'Data', 'Application')
        assert.ok(realpathSync(data).startsWith(root + '/'))
        const file = join(data, 'Documents', mode)
        assert.ok(!existsSync(file), 'stale probe status')
        if (privateSet) {
            // Recheck immediately before each launch, including after slow installs.
            const started = now()
            const timeout = Math.min(5000, Math.floor(deadline - started))
            if (timeout <= 0) throw new Error('worker check: ios pasteboard sync deadline')
            let sync
            try {
                sync = host('/usr/bin/defaults', ['read', 'com.apple.iphonesimulator', 'PasteboardAutomaticSync'],
                    { encoding: 'utf8', stdio: 'pipe', timeout, killSignal: 'SIGKILL' }).trim()
            } catch { /* Unknown sync state must stop the probe. */ }
            if (now() - started >= timeout) throw new Error('worker check: ios pasteboard sync deadline')
            assert.ok(sync === '0', 'worker check: ios pasteboard sync unsafe')
        }
        sim('launch', app, mode, ...(privateSet ? ['private-pasteboard', 'private-network'] : []))
        console.error('worker check: ios ' + mode + ' status')
        for (let i = 0; i < 600 && now() < deadline && !existsSync(file); i++) await delay(100)
        assert.ok(existsSync(file), 'missing status')
        const status = readFileSync(file, 'utf8')
        if (/^(?:write -?\d+|state(?: -?\d+){5})$/.test(status)) console.error('worker check: ' + status)
        if (status === 'cookie') throw new Error('worker check: ios cookie ' + mode)
        if (privateSet && status === 'pasteboard') throw new Error('worker check: ios pasteboard ' + mode)
        let receipt = expected + '-cookie'
        if (privateSet) {
            if (['network-inherited', 'network-http', 'network-cache', 'network-route',
                'network-listener', 'network-cache-port', 'network-cache-flush', 'network-cache-lookup', 'network-cache-task',
                'network-cache-directory', 'network-cache-open', 'network-cache-content', 'network-cache-disk',
                'network-cache-capacity', 'network-cache-policy'].includes(status)) {
                throw new Error('worker check: ios ' + status + ' ' + mode)
            }
            // An exact seed read can precede disk accounting. The two cold processes below
            // must each recover the entry without another write, whatever the seed reported.
            if (mode === 'seed' && status === receipt + '-private-network-pending') {
                console.error('worker check: ios network-cache-pending seed')
                receipt += '-private-network-pending'
            } else receipt += mode === 'seed' ? '-private-network-seeded' : '-private-network-retained'
        }
        assert.ok(status === receipt, 'worker check: ios unexpected status ' + mode)
        sim('terminate', app)
    }
    sim('bootstatus')
    console.error('worker check: ios fresh install')
    sim('install', 'SessionProbe.app')
    await launch('seed', 'seeded-v2')
    phase = 'resume'
    // These proxy address fields belong to the private simulator's launchd. No
    // library, certificate, Mac routing setting or system proxy is installed.
    if (privateSet) sim('spawn', 'launchctl', 'setenv', 'TETHER_PROXY_HOST', '127.0.0.1', 'TETHER_PROXY_PORT', '1')
    console.error('worker check: ios camera grant')
    sim('privacy', 'grant', 'camera', app)
    console.error('worker check: ios microphone denial')
    sim('privacy', 'revoke', 'microphone', app)
    console.error('worker check: ios location grant')
    sim('privacy', 'grant', 'location', app)
    await launch('resume', 'resumed-v2')
    phase = 'reinstall'
    console.error('worker check: ios reinstall')
    sim('install', 'SessionProbe.app')
    await launch('reinstall', 'resumed-v2')
}
