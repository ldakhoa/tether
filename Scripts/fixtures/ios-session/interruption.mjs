// Only for a private simulator created inside this invocation's temporary
// daemon root. Never infer ownership from a Fleet name or UDID alone.
import assert from 'node:assert/strict'
import { lstatSync, readdirSync, rmdirSync } from 'node:fs'
import { join } from 'node:path'
import { privateCommands, privateTarget } from './private.mjs'

export function pinSimulator(root, set, target, execute) {
    const run = privateCommands(set, root, execute)
    const { name, udid } = target
    const marker = join(set, '.tether-pending')
    const identity = path => {
        const stat = lstatSync(path, { bigint: true })
        assert.ok(stat.isDirectory() && stat.uid === BigInt(process.getuid()))
        return [stat.dev, stat.ino, stat.birthtimeNs]
    }
    const parent = () => [join(root, 'daemon'), set, marker].map(identity)
    const original = parent()
    const command = (...args) => run('xcrun', ['simctl', ...args], { timeout: 60000, killSignal: 'SIGKILL' })
    const list = () => JSON.parse(command('list', 'devices', '-j'))
    const check = state => {
        assert.deepEqual(parent(), original)
        const row = privateTarget(set, name, list(), state)
        assert.equal(row.udid, udid)
        assert.deepEqual(readdirSync(set).filter(entry => /^[0-9a-f-]{36}$/i.test(entry)), [udid])
        return [join(set, udid), join(set, udid, 'data')].map(identity)
    }
    const device = check('Shutdown')
    const booted = () => assert.deepEqual(check('Booted'), device)
    return {
        booted,
        async dispose(until, checkFence) {
            booted()
            command('shutdown', udid)
            assert.deepEqual(check('Shutdown'), device)
            command('delete', udid)
            await until('test simulator storage removal', () => !readdirSync(set).includes(udid), 600)
            assert.deepEqual(Object.values(list().devices).flat(), [])
            // The replacement must still refuse this root even after native
            // removal. Only then may the test wrapper discard its own marker.
            await checkFence()
            assert.deepEqual(parent(), original)
            assert.ok(!readdirSync(set).some(entry => /^[0-9a-f-]{36}$/i.test(entry)))
            rmdirSync(marker)
        },
    }
}

export async function interruptSimulator({ pin, daemon, inventoryRows, startDaemon, until, start, directory, checkActive }) {
    pin.booted()
    checkActive()
    assert.ok(daemon.kill('SIGKILL'))
    await daemon.done
    assert.equal(daemon.signalCode, 'SIGKILL')
    await until('private Mac offline', async () => !(await inventoryRows()).length)
    const checkFence = async () => {
        const doctor = start('tether-fleet', ['doctor', 'worker', '--state-dir', join(directory, 'daemon'), '--json'])
        await doctor.done
        assert.equal(doctor.exitCode, 1)
        const report = JSON.parse(doctor.output)
        const check = report.common.find(item => item.id === 'simulator_cleanup')
        assert.equal(check?.status, 'fail')
        assert.match(check.message, /Simulator work may be active or unfinished/)
        const replacement = startDaemon()
        await until('refuse interrupted simulator root', () => replacement.exitCode !== null, 300)
        await replacement.done
        assert.notEqual(replacement.exitCode, 0)
        assert.match(replacement.output + replacement.errors, /Unconfirmed Fleet cleanup/)
        assert.deepEqual(await inventoryRows(), [])
    }
    await checkFence()
    pin.booted()
    return () => pin.dispose(until, checkFence)
}
