import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, realpathSync } from 'node:fs'
import { isAbsolute, join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

export async function checkLogin(id, name, listing) {
    assert.match(id, /^[a-f0-9-]{36}$/i)
    assert.match(name, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
    const targets = Object.values(listing.devices).flat().filter(device => device.name === name)
    assert.deepEqual(targets.map(device => device.udid), [id])
    assert.equal(targets[0].state, 'Booted')
    const sim = (command, ...args) => execFileSync('xcrun', ['simctl', command, id, ...args],
        { encoding: 'utf8', timeout: 30000 }).trim()
    const app = 'dev.tether.sessionprobe'
    const launch = async (mode, expected) => {
        const data = sim('get_app_container', app, 'data')
        assert.ok(isAbsolute(data))
        const root = join(realpathSync(targets[0].dataPath), 'Containers', 'Data', 'Application')
        assert.ok(realpathSync(data).startsWith(root + '/'))
        const file = join(data, 'Documents', mode)
        assert.ok(!existsSync(file), 'stale probe status')
        sim('launch', app, mode)
        for (let i = 0; i < 200 && !existsSync(file); i++) await delay(100)
        assert.ok(existsSync(file), 'missing status')
        const status = readFileSync(file, 'utf8')
        if (/^(?:write|state)(?: -?\d+){1,3}$/.test(status)) console.error('worker check: ' + status)
        assert.equal(status, expected)
        sim('terminate', app)
    }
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
