import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { emptySet, privateCommands, privateTarget } from './private.mjs'
import { checkLogin } from './probe.mjs'

const id = '00000000-0000-0000-0000-000000000001'
const name = 'Fleet-CI-00000000-0000-0000-0000-000000000002'
function fixture(t) {
    const root = realpathSync(mkdtempSync(join(tmpdir(), 'private-ios-')))
    t.after(() => rmSync(root, { recursive: true, force: true }))
    const set = join(root, 'daemon', 'FleetDevices')
    const marker = join(set, '.tether-pending')
    const dataPath = join(set, id, 'data')
    mkdirSync(marker, { recursive: true })
    mkdirSync(dataPath, { recursive: true })
    const row = { name, udid: id, dataPath, state: 'Booted' }
    return { root, set, marker, row }
}

test('private commands reject missing set, aliases, sibling paths and a lost marker', t => {
    const { root, set, marker } = fixture(t)
    const alias = join(root, 'alias')
    symlinkSync(set, alias)
    let calls = 0
    const fake = () => calls++
    for (const other of [undefined, '', alias, root]) assert.throws(() => privateCommands(other, root, fake))
    const execute = privateCommands(set, root, fake)
    rmSync(marker, { recursive: true })
    assert.throws(() => execute('xcrun', ['simctl', 'install']))
    symlinkSync(root, marker)
    assert.throws(() => execute('xcrun', ['simctl', 'install']))
    assert.equal(calls, 0)
})

test('private inventory rejects duplicate, wrong state, unowned or redirected storage', t => {
    const { root, set, row } = fixture(t)
    const target = (...rows) => privateTarget(set, name, { devices: { ios: rows } }, 'Booted')
    assert.equal(target(row), row)
    for (const rows of [[], [row, row], [{ ...row, state: 'Shutdown' }], [{ ...row, name: 'other' }],
        [{ ...row, dataPath: root }], [{ ...row, udid: 'booted' }]]) {
        assert.throws(() => target(...rows))
    }
    assert.equal(emptySet(set), false)
    rmSync(join(set, id), { recursive: true })
    assert.equal(emptySet(set), false)
    rmSync(join(set, '.tether-pending'), { recursive: true })
    assert.equal(emptySet(set), true)
    symlinkSync(root, join(set, id))
    assert.equal(emptySet(set), false)
})

test('every native probe command uses the private set and pinned id through reinstall', async t => {
    const { root, set, row } = fixture(t)
    const cwd = process.cwd()
    process.chdir(root)
    t.after(() => process.chdir(cwd))
    const sandbox = join(row.dataPath, 'Containers', 'Data', 'Application', 'sandbox')
    mkdirSync(join(sandbox, 'Documents'), { recursive: true })
    const commands = []
    function execute(binary, [tool, flag, path, command, target, , mode]) {
        assert.deepEqual([binary, tool, flag, path, target], ['xcrun', 'simctl', '--set', set, id])
        commands.push(command)
        if (command === 'get_app_container') return sandbox
        if (command === 'launch') {
            writeFileSync(join(sandbox, 'Documents', mode), mode === 'seed' ? 'seeded' : 'resumed')
        }
        return ''
    }
    await checkLogin(id, name, { devices: { ios: [row] } }, execute, undefined, set)
    assert.deepEqual(commands, ['bootstatus', 'install', 'get_app_container', 'launch', 'terminate',
        'privacy', 'get_app_container', 'launch', 'terminate', 'install', 'get_app_container', 'launch', 'terminate'])
})
