import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, realpathSync } from 'node:fs'
import { isAbsolute, join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

export async function checkLogin(id, name, listing, execute = execFileSync) {
    assert.match(id, /^[a-f0-9-]{36}$/i)
    assert.match(name, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
    const targets = Object.values(listing.devices).flat().filter(device => device.name === name)
    assert.deepEqual(targets.map(device => device.udid), [id])
    assert.equal(targets[0].state, 'Booted')
    // A Booted inventory row can precede service readiness on a cold runner.
    // Wait on this exact simulator without issuing a second boot or install.
    function sim(command, ...args) {
        const stage = command === 'launch' ? 'launch ' + args[1] : command.replaceAll('_', '-')
        console.error('worker check: ios ' + stage)
        try {
            return execute('xcrun', ['simctl', command, id, ...args], {
                encoding: 'utf8', stdio: 'pipe',
                // Hosted cold launches can exceed 30 s even after bootstatus.
                timeout: command === 'bootstatus' || command === 'launch' ? 90000 : 30000,
            }).trim()
        } catch (error) {
            // Never expose the raw command, simulator identifiers or sandbox paths.
            const reason = error.code === 'ETIMEDOUT' ? 'timeout'
                : Number.isInteger(error.status) ? 'exit ' + error.status : 'failed'
            throw new Error('worker check: ios ' + stage + ' ' + reason)
        }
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
        sim('launch', app, mode)
        console.error('worker check: ios ' + mode + ' status')
        for (let i = 0; i < 200 && !existsSync(file); i++) await delay(100)
        assert.ok(existsSync(file), 'missing status')
        const status = readFileSync(file, 'utf8')
        if (/^(?:write|state)(?: -?\d+){1,3}$/.test(status)) console.error('worker check: ' + status)
        assert.equal(status, expected)
        sim('terminate', app)
    }
    sim('bootstatus')
    console.error('worker check: ios fresh install')
    sim('install', 'SessionProbe.app')
    await launch('seed', 'seeded')
    console.error('worker check: ios camera grant')
    sim('privacy', 'grant', 'camera', app)
    await launch('resume', 'resumed')
    console.error('worker check: ios reinstall')
    sim('install', 'SessionProbe.app')
    await launch('reinstall', 'resumed')
}
