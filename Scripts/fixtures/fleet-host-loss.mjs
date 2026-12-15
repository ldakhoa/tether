// Only a newly provisioned, stopped AVD in this harness's private temporary
// directory. Never boot it, follow an ini path or clear a real worker's fence.
import assert from 'node:assert/strict'
import { lstatSync, readdirSync, renameSync } from 'node:fs'
import { join } from 'node:path'

export async function crashColdWorker({ daemon, target, directory, captureAgent, devices, inventoryRows,
    assertWatchEnded, startDaemon, until }) {
    assert.equal(target.state, 'shutdown')
    assert.match(target.name, /^Fleet-CI-[a-f0-9-]{36}$/i)
    const home = join(directory, 'daemon', 'FleetAVDs')
    const names = [target.name + '.avd', target.name + '.ini']
    function identity() {
        const paths = [directory, join(directory, 'daemon'), home, ...names.map(name => join(home, name))]
        const ids = paths.map((path, i) => {
            const stat = lstatSync(path, { bigint: true })
            assert.ok(i === paths.length - 1 ? stat.isFile() && stat.nlink === 1n : stat.isDirectory())
            assert.equal(stat.uid, BigInt(process.getuid()))
            return [stat.dev, stat.ino, stat.birthtimeNs]
        })
        assert.deepEqual(readdirSync(home).sort(), names)
        return ids
    }
    const before = identity()
    const { agent, call } = await captureAgent()
    const session = await call(target.sessionId, 'connect_device', { revision: target.revision })
    await until('cold worker lease', async () => (await devices()).some(row =>
        row.sessionId === target.sessionId && row.revision === target.revision && row.state === 'shutdown' && row.busy))
    assert.ok(daemon.kill('SIGKILL'))
    await daemon.done
    assert.equal(daemon.signalCode, 'SIGKILL')
    await until('failed host excluded', async () => (await inventoryRows()).length === 0)
    await assertWatchEnded(session.watchUrl)
    await call(target.sessionId, 'query_ui_tree', {}, true)
    const restart = startDaemon()
    await until('restart refuses existing AVD home', () => restart.exitCode !== null)
    await restart.done
    assert.notEqual(restart.exitCode, 0)
    assert.ok((restart.output + restart.errors).includes('Cannot create a fresh Android home'))
    assert.doesNotMatch(restart.output, /"event"\s*:\s*"(provisioned|started|warmed|retired)"/)
    assert.deepEqual(await inventoryRows(), [])
    assert.deepEqual(identity(), before)
    // Simulate operator isolation only after both test processes exited.
    // The harness removes the entire disposable root after the suite.
    renameSync(home, join(directory, 'quarantined-' + target.name))
    return async replacement => {
        assert.notEqual(replacement.sessionId, target.sessionId)
        assert.notEqual(replacement.name, target.name)
        assert.notEqual(replacement.revision, target.revision)
        await assertWatchEnded(session.watchUrl)
        await call(target.sessionId, 'connect_device', { revision: target.revision }, true)
        await call(replacement.sessionId, 'connect_device', { revision: target.revision }, true)
        assert.ok((await devices()).some(row => row.sessionId === replacement.sessionId
            && row.revision === replacement.revision && !row.busy))
        agent.stdin.end()
    }
}
