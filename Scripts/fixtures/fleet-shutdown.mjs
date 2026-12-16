// Only the shared daemon started by this isolated suite. The test never kills a guest.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { basename, dirname } from 'node:path'
import { existsSync, rmdirSync } from 'node:fs'

function simulatorState({ deviceSet, liveName }) {
    const inventory = JSON.parse(execFileSync('xcrun', [
        'simctl', '--set', deviceSet, 'list', 'devices', '-j',
    ], { timeout: 15_000 }))
    const matches = Object.values(inventory.devices).flat().filter(row => row.udid === process.env.TETHER_SIM_UDIDS)
    assert.equal(matches.length, 1)
    assert.equal(matches[0].name, liveName)
    return matches[0].state
}

function stopped(native) {
    return native.guest ? native.guest.gone(native.pid) : simulatorState(native) === 'Shutdown'
}

export function confirmNativeShutdown(native) {
    assert.ok(stopped(native), 'native device still running')
}

export async function waitForNativeBoot({ android, daemon, target, deviceSet, liveName, until }) {
    if (android) {
        const { guestPID } = await import('./fleet-host-loss.mjs')
        return until('native emulator launch', () => guestPID(daemon.pid, target.name, { launching: true }))
    } else {
        await until('native simulator boot', () => {
            const state = simulatorState({ deviceSet, liveName })
            assert.notEqual(state, 'Booted', 'missed simulator boot window')
            return state === 'Booting'
        })
    }
}

async function checkShutdown(start, marker, fenced) {
    const state = dirname(dirname(marker))
    const child = start('tether-fleet', ['doctor', 'worker', '--state-dir', state, '--json'])
    await child.done
    assert.equal(child.exitCode, fenced ? 1 : 0)
    const output = child.output + child.errors
    assert.ok(!output.includes(state) && !output.includes(basename(marker)))
    const report = JSON.parse(child.output)
    assert.equal(report.ok, !fenced)
    assert.equal(report.common.find(check => check.id === 'shared_cleanup')?.status, fenced ? 'fail' : 'ok')
    assert.equal(existsSync(marker), fenced)
}

export async function verifyQuarantine({ start, daemon, marker, pending, challenger, inventoryRows, restart, until, progress }) {
    assert.ok(existsSync(marker), 'missed the pending operation window')
    assert.ok(daemon.kill('SIGKILL'))
    await daemon.done
    assert.equal(daemon.signalCode, 'SIGKILL')
    assert.ok(existsSync(marker), 'original daemon cleared the marker before exit')

    const row = async () => (await inventoryRows()).find(item => item.sessionId === pending.sessionId)
    const offline = () => until('interrupted Mac offline', async () => !(await row()))
    await offline()
    await checkShutdown(start, marker, true)
    progress('Worker doctor detected the pending shared shutdown without changing the marker')
    const replacement = restart()
    const blocked = await until('replacement Mac inventory', row)
    assert.notEqual(blocked.revision, pending.revision)
    assert.equal(blocked.state, 'unavailable')
    assert.equal(blocked.busy, false)
    assert.match(await challenger.call(blocked.sessionId, 'connect_device', { revision: blocked.revision }, true), /already in use/)
    progress('Replacement Mac denied the quarantined device after SIGKILL')

    return { row, blocked, replacement, offline }
}

export async function interruptShutdown(options) {
    const { native, challenger, until, marker, restart, progress } = options
    const { row, blocked, replacement, offline } = await verifyQuarantine(options)

    // Native shutdown may outlive both the daemon and its connector.
    // A power-state update alone cannot prove that the previous owner finished cleanup.
    await until('native device stopped after interruption', () => stopped(native), 120)
    const quarantined = await row()
    assert.equal(quarantined.state, 'unavailable')
    assert.equal(quarantined.revision, blocked.revision)
    assert.match(await challenger.call(blocked.sessionId, 'connect_device', { revision: blocked.revision }, true), /already in use/)

    // Simulate the documented manual procedure only in the disposable test state.
    assert.ok(replacement.kill('SIGTERM'))
    await replacement.done
    assert.equal(replacement.exitCode, 0)
    await offline()
    confirmNativeShutdown(native)
    rmdirSync(marker)
    await checkShutdown(options.start, marker, false)
    restart()
    const restored = await until('recovered Mac inventory', row)
    assert.notEqual(restored.revision, blocked.revision)
    assert.equal(restored.state, 'shutdown')
    assert.equal(restored.busy, false)
    progress('Native stop verified before manual recovery and fresh inventory')
}
