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

function privateProbe(t, { sync = () => '0', report = mode => mode === 'seed' ? 'seeded-private' : 'resumed-private' } = {}) {
    const { root, set, row } = fixture(t)
    const cwd = process.cwd()
    process.chdir(root)
    t.after(() => process.chdir(cwd))
    const sandbox = join(row.dataPath, 'Containers', 'Data', 'Application', 'sandbox')
    mkdirSync(join(sandbox, 'Documents'), { recursive: true })
    const commands = []
    const launches = []
    function execute(binary, args, options) {
        if (binary === '/usr/bin/defaults') {
            assert.deepEqual(args, ['read', 'com.apple.iphonesimulator', 'PasteboardAutomaticSync'])
            assert.equal(options.timeout, 5000)
            commands.push('sync')
            return sync(launches.length)
        }
        const [tool, flag, path, command, target, , mode, marker] = args
        assert.deepEqual([binary, tool, flag, path, target], ['xcrun', 'simctl', '--set', set, id])
        commands.push(command)
        if (command === 'get_app_container') return sandbox
        if (command === 'launch') {
            assert.equal(marker, 'private-pasteboard')
            launches.push(mode)
            writeFileSync(join(sandbox, 'Documents', mode), report(mode))
        }
        return ''
    }
    const run = now => checkLogin(id, name, { devices: { ios: [row] } }, execute, now, set)
    return { commands, launches, run }
}

test('a slow sync check cannot extend the shared deadline or start the app', async t => {
    let elapsed = 0
    const { run, launches } = privateProbe(t, { sync: () => {
        elapsed = 480_000
        return '0'
    } })
    await assert.rejects(run(() => elapsed), { message: 'worker check: ios launch seed deadline' })
    assert.deepEqual(launches, [])
})

test('private probe pins the set and checks sync before every launch through reinstall', async t => {
    const { commands, launches, run } = privateProbe(t)
    await run()
    assert.deepEqual(launches, ['seed', 'resume', 'reinstall'])
    assert.deepEqual(commands, ['bootstatus', 'install', 'get_app_container', 'sync', 'launch', 'terminate',
        'privacy', 'get_app_container', 'sync', 'launch', 'terminate', 'install', 'get_app_container', 'sync', 'launch', 'terminate'])
})

for (const [name, sync, expected] of [
    ['enabled', () => '1', []],
    ['missing', () => { throw new Error('private path') }, []],
    ['malformed', () => 'false', []],
    ['enabled after seed', count => count ? '1' : '0', ['seed']],
]) {
    test('private probe stops before launch when sync is ' + name, async t => {
        const { launches, run } = privateProbe(t, { sync })
        await assert.rejects(run(), { message: 'worker check: ios pasteboard sync unsafe' })
        assert.deepEqual(launches, expected)
    })
}

for (const [name, report, failure] of [
    ['stale pasteboard', () => 'pasteboard', 'pasteboard seed'],
    ['missing marker on resume', mode => mode === 'seed' ? 'seeded-private' : 'pasteboard', 'pasteboard resume'],
    ['legacy probe', () => 'seeded', 'unexpected status seed'],
    ['untrusted result', () => 'private path', 'unexpected status seed'],
]) {
    test('private probe rejects ' + name + ' without logging contents', async t => {
        const { run } = privateProbe(t, { report })
        await assert.rejects(run(), { message: 'worker check: ios ' + failure })
    })
}
