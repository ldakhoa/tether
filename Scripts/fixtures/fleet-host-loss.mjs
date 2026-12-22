// Only a newly provisioned AVD in this harness's private temporary
// directory. Never follow an ini path or clear a real worker's fence.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { lstatSync, readdirSync, renameSync } from 'node:fs'
import { join } from 'node:path'
import {
    androidAnnouncementDirs,
    findAndroidAnnouncement,
    isFlowAvd,
    isWorkerAvd,
} from './android-announcement.mjs'

// Observe the child of our specific daemon. Never send a termination
// signal by PID or infer ownership from a free emulator port.
export function emulatorChildPID(parent, { launching = false, rows } = {}) {
    assert.ok(Number.isSafeInteger(parent) && parent > 1)
    const listing = rows ?? execFileSync('/bin/ps', ['-axo', 'pid=,ppid=,comm='], { encoding: 'utf8', timeout: 3000 })
    const ids = listing.split('\n').map(line => line.match(/^\s*(\d+)\s+(\d+)\s+(.+?)\s*$/))
        .filter(row => row && Number(row[2]) === parent && row[3].endsWith('/qemu-system-aarch64-headless'))
    if (launching && !ids.length) return undefined
    assert.equal(ids.length, 1)
    const pid = Number(ids[0][1])
    assert.ok(Number.isSafeInteger(pid) && pid > 1)
    return pid
}

export function guestPID(parent, name, {
    launching = false,
    env = process.env,
    rows,
    announcementDirs,
    statPath,
    readFile,
} = {}) {
    const pid = emulatorChildPID(parent, { launching, rows })
    if (!pid) return undefined
    const dirs = announcementDirs ?? androidAnnouncementDirs(env)
    const match = findAndroidAnnouncement({
        pid,
        avd: name,
        announcementDirs: dirs,
        launching,
        statPath,
        readFile,
        allowAvd: value => isFlowAvd(value) || isWorkerAvd(value),
    })
    return match ? pid : undefined
}

export function gone(pid) {
    try {
        process.kill(pid, 0)
        return false
    } catch (error) {
        if (error.code === 'ESRCH') return true
        throw error
    }
}

export async function crashWorker({ daemon, target, directory, captureAgent, devices, inventoryRows, start,
    assertWatchEnded, startDaemon, until, warm, retireLoss, watchFrame, progress }) {
    assert.equal(target.state, warm ? 'booted' : 'shutdown')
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
    if (warm) assert.ok(await watchFrame(session.watchUrl))
    await until('worker lease', async () => (await devices()).some(row =>
        row.sessionId === target.sessionId && row.revision === target.revision && row.state === target.state && row.busy))
    const pid = warm ? guestPID(daemon.pid, target.name) : undefined
    const competitor = startDaemon()
    await until('same worker root locked', () => competitor.exitCode !== null)
    await competitor.done
    assert.notEqual(competitor.exitCode, 0)
    assert.match(competitor.output + competitor.errors, /Cannot lock the worker state directory/)
    assert.doesNotMatch(competitor.output, /"event"\s*:\s*"(provisioned|started|warmed|retired)"/)
    assert.deepEqual(identity(), before)
    if (retireLoss) {
        await call(target.sessionId, 'disconnect_device')
        await until('spent worker withdrawn before daemon loss', async () => (await inventoryRows()).length === 0)
        assert.ok(!gone(pid), 'missed guest shutdown window')
        assert.deepEqual(identity(), before)
    }
    const killedAt = performance.now()
    assert.ok(daemon.kill('SIGKILL'))
    await daemon.done
    assert.equal(daemon.signalCode, 'SIGKILL')
    if (retireLoss) {
        assert.doesNotMatch(daemon.output, /"event"\s*:\s*"retired"/)
        progress('Daemon interrupted after inventory withdrawal and before retirement confirmation')
    }
    await until('failed host excluded', async () => (await inventoryRows()).length === 0)
    await assertWatchEnded(session.watchUrl)
    await call(target.sessionId, 'query_ui_tree', {}, true)
    const inspect = async fenced => {
        const child = start('tether-fleet', ['doctor', 'worker', '--state-dir', join(directory, 'daemon'), '--json'])
        await child.done
        assert.equal(child.exitCode, fenced ? 1 : 0)
        assert.ok(!child.output.includes(target.name) && !child.output.includes(directory))
        const report = JSON.parse(child.output)
        assert.equal(report.ok, !fenced)
        assert.equal(report.common.find(check => check.id === 'emulator_cleanup')?.status, fenced ? 'fail' : 'ok')
    }
    await inspect(true)
    const restart = startDaemon()
    await until('restart refuses existing AVD home', () => restart.exitCode !== null)
    await restart.done
    assert.notEqual(restart.exitCode, 0)
    assert.ok((restart.output + restart.errors).includes('Cannot create a fresh Android home'))
    assert.doesNotMatch(restart.output, /"event"\s*:\s*"(provisioned|started|warmed|retired)"/)
    assert.deepEqual(await inventoryRows(), [])
    if (warm) {
        await until('abandoned emulator exit', () => gone(pid), 2750)
        progress('Observed abandoned emulator exit within ' + Math.ceil(performance.now() - killedAt) + ' ms')
    }
    assert.deepEqual(identity(), before)
    // Simulate operator isolation only after both test processes exited.
    // The harness removes the entire disposable root after the suite.
    renameSync(home, join(directory, 'quarantined-' + target.name))
    await inspect(false)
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
