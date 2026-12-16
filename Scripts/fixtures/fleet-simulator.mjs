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

// A busy simulator service may stop answering list immediately after boot.
// Only that read can be repeated. Keep the same outer non-boot budget and
// never include raw command output, inventory or paths in a test failure.
export function readSimulatorInventory(run = execFileSync, afterBoot = false) {
    for (let attempt = 0; ; attempt++) {
        try {
            return JSON.parse(run('/usr/bin/xcrun', ['simctl', 'list', 'devices', '-j'],
                { timeout: 30_000, killSignal: 'SIGKILL', stdio: 'pipe' }))
        } catch (error) {
            if (error.code !== 'ETIMEDOUT') throw new Error('Cannot read simulator inventory')
            if (!afterBoot || attempt !== 0) throw new Error('Simulator inventory timed out')
            console.error('Post-boot inventory timed out. Rechecking device identity once.')
        }
    }
}

// Only called under with-simulator.sh and heavy.sh. The Python fixture
// independently verifies the target and bounds simctl bootstatus to 360s.
export function bootFrameSimulator(target, deviceSet, run = execFileSync) {
    function verify(firstBoot) {
        const inventory = readSimulatorInventory(run, !firstBoot)
        assert.ok(simulatorSet(inventory, { ...target, firstBoot }) === deviceSet, 'simulator set changed')
    }
    verify(true)
    const start = performance.now()
    run('/usr/bin/python3', ['-I', fileURLToPath(new URL('./flow_simulator.py', import.meta.url)),
        'boot', target.name, target.id], { stdio: ['ignore', 'ignore', 'inherit'] })
    const elapsed = performance.now() - start
    verify(false)
    return elapsed
}
