import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { lstatSync, readdirSync, realpathSync } from 'node:fs'
import { join, resolve } from 'node:path'

const uuid = /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i

// The native suite runs from the harness's scratch directory. Never fall
// back to the default set if the CLI drops or changes the set variable.
export function privateCommands(set, root = process.cwd(), execute = execFileSync) {
    assert.ok(set === resolve(realpathSync(root), 'daemon', 'FleetDevices'), 'wrong private device set')
    const marker = join(set, '.tether-pending')
    function validate() {
        assert.ok(realpathSync(set) === join(realpathSync(root), 'daemon', 'FleetDevices'))
        assert.ok(lstatSync(marker).isDirectory(), 'missing private provisioning marker')
    }
    validate()
    return (binary, [tool, ...args], options) => {
        validate()
        assert.equal(binary, 'xcrun')
        assert.equal(tool, 'simctl')
        return execute(binary, [tool, '--set', set, ...args], options)
    }
}

export function privateTarget(set, name, listing, state) {
    assert.match(name, /^Fleet-CI-[a-f0-9-]{36}$/i)
    const rows = Object.values(listing.devices).flat()
    assert.equal(rows.length, 1, 'expected exactly one private simulator')
    const [row] = rows
    assert.equal(row.name, name)
    assert.equal(row.state, state)
    assert.match(row.udid, uuid)
    assert.ok(realpathSync(row.dataPath) === join(realpathSync(set), row.udid, 'data'))
    assert.ok(lstatSync(join(set, row.udid)).isDirectory())
    return row
}

export function emptySet(set) {
    return !readdirSync(set).some(entry => entry === '.tether-pending' || uuid.test(entry))
}
