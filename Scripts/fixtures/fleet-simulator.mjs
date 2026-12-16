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
