import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'
import { dirname, isAbsolute, basename } from 'node:path'

// simctl lists the entire Mac. Only the disposable target may cross into the
// fixture, and assertion output must not include the other devices or paths.
export function simulatorSet(inventory, { name, id, firstBoot }) {
    assert.match(name, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
    assert.match(id, /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i)
    const matches = Object.entries(inventory.devices).flatMap(([runtime, rows]) =>
        rows.filter(row => row.name === name || row.udid?.toLowerCase() === id.toLowerCase())
            .map(row => ({ runtime, row })))
    assert.equal(matches.length, 1, 'missing or ambiguous test simulator')
    const { runtime, row } = matches[0]
    assert.ok(runtime.startsWith('com.apple.CoreSimulator.SimRuntime.iOS-'))
    assert.ok(row.name === name && row.udid === id, 'simulator identity changed')
    assert.equal(row.state, firstBoot ? 'Shutdown' : 'Booted')
    assert.ok(typeof row.dataPath === 'string' && isAbsolute(row.dataPath))
    const container = dirname(row.dataPath)
    assert.ok(basename(container) === id && basename(row.dataPath) === 'data', 'unexpected simulator data directory')
    return dirname(container)
}

// CoreSimulator can stall for over a minute after bootstatus on hosted Macs.
// Use the same ceiling for each fresh listing during Pulse setup. Each call
// still counts against its phase's aggregate budget.
export const postBootInventoryBudget = 120_000

// No cached inventory, repeated boot or raw command output.
export function readSimulatorInventory(run = execFileSync, afterBoot = false, now = () => performance.now()) {
    const timeout = afterBoot ? postBootInventoryBudget : 30_000
    const start = now()
    let inventory
    try {
        inventory = JSON.parse(run('/usr/bin/xcrun', ['simctl', 'list', 'devices', '-j'],
            { timeout, killSignal: 'SIGKILL', stdio: 'pipe' }))
    } catch (error) {
        // Keep the subprocess timeout distinct from a late or malformed reply.
        // The original error can contain the entire Mac's device listing.
        if (error.code === 'ETIMEDOUT') {
            throw Object.assign(new Error('Simulator inventory timed out'), { code: 'ETIMEDOUT' })
        }
        throw new Error('Cannot read simulator inventory')
    }
    // Under CPU pressure the timeout may itself run late.
    const elapsed = now() - start
    if (elapsed >= timeout) throw new Error('Simulator inventory timed out')
    return inventory
}

// Only called under with-simulator.sh and heavy.sh. The Python fixture
// independently verifies the target and bounds simctl bootstatus to 360s.
export function bootFrameSimulator(target, deviceSet, run = execFileSync, now = () => performance.now()) {
    function verify(firstBoot) {
        const inventory = readSimulatorInventory(run, !firstBoot, now)
        assert.ok(simulatorSet(inventory, { ...target, firstBoot }) === deviceSet, 'simulator set changed')
    }
    verify(true)
    const start = now()
    run('/usr/bin/python3', ['-I', fileURLToPath(new URL('./flow_simulator.py', import.meta.url)),
        'boot', target.name, target.id], { stdio: ['ignore', 'ignore', 'inherit'] })
    const elapsed = now() - start
    verify(false)
    return elapsed
}

// A live iOS host also discovers Android emulators. Check after the device
// slot wait, immediately before each launch, including a replacement host.
export function launchSimulatorHost(launch, run = execFileSync) {
    let programs
    // Right after simulator boot the first process listing can stall.
    // Discard even a complete-looking partial listing on timeout. Only a
    // fresh, successful inventory may authorize this single launch.
    for (let attempt = 0; attempt < 2; attempt++) {
        try {
            programs = run('/bin/ps', ['-axww', '-o', 'comm='], { encoding: 'utf8', timeout: attempt ? 30000 : 3000, stdio: 'pipe' })
            break
        } catch (error) {
            if (attempt || error?.code !== 'ETIMEDOUT') throw new Error('Cannot check for running Android emulators.')
        }
    }
    if (!programs.trim()) throw new Error('Cannot check for running Android emulators.')
    const emulator = /^(?:emulator|emulator64-.+|qemu-system-.+)$/
    if (programs.split('\n').some(line => emulator.test(basename(line.trim())))) {
        throw new Error('An Android emulator is running. Wait for it to exit before starting the iOS host.')
    }
    return launch()
}
