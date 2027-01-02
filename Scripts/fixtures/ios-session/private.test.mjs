import assert from 'node:assert/strict'
import { existsSync, renameSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { emptySet, privateCommands, privateTarget } from './private.mjs'
import { interruptSimulator, pinSimulator } from './interruption.mjs'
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

const privateReceipt = mode => mode === 'seed'
    ? 'seeded-v2-cookie-private-network-seeded' : 'resumed-v2-cookie-private-network-retained'
const pending = 'seeded-v2-cookie-private-network-pending'

function privateProbe(t, { sync = () => '0', report = privateReceipt, terminate } = {}) {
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
        const [tool, flag, path, command, target, , mode, ...markers] = args
        assert.deepEqual([binary, tool, flag, path, target], ['xcrun', 'simctl', '--set', set, id])
        commands.push(command)
        if (command === 'spawn') {
            assert.deepEqual(args.slice(5), ['launchctl', 'setenv', 'TETHER_PROXY_HOST', '127.0.0.1', 'TETHER_PROXY_PORT', '1'])
        }
        if (command === 'get_app_container') return sandbox
        if (command === 'terminate') terminate?.(launches.at(-1), options.timeout)
        if (command === 'launch') {
            assert.deepEqual(markers, ['private-pasteboard', 'private-network'])
            launches.push(mode)
            writeFileSync(join(sandbox, 'Documents', mode), report(mode))
        }
        return ''
    }
    const run = now => checkLogin(id, name, { devices: { ios: [row] } }, execute, now, set)
    return { commands, launches, run }
}

for (const margin of [1, 0]) {
    test('the last terminate must finish before its deadline, margin ' + margin + ' ms', async t => {
        let elapsed = 0
        const replies = []
        const { run, launches, commands } = privateProbe(t, {
            terminate(mode, timeout) {
                replies.push([mode, timeout])
                if (mode === 'reinstall') elapsed += timeout - margin
            },
        })
        const result = run(() => elapsed)
        if (margin) await result
        else await assert.rejects(result, { message: 'worker check: ios terminate reinstall timeout' })
        assert.deepEqual(launches, ['seed', 'resume', 'reinstall'])
        assert.deepEqual(replies, [['seed', 120_000], ['resume', 120_000], ['reinstall', 120_000]])
        assert.equal(commands.at(-1), 'terminate')
    })
}

test('even a shorter final terminate must fit the remaining lease budget', async t => {
    let elapsed = 0
    const replies = []
    const { run, commands } = privateProbe(t, {
        report(mode) {
            elapsed += mode === 'seed' ? 200_000 : 100_000
            return privateReceipt(mode)
        },
        terminate(mode, timeout) {
            replies.push([mode, timeout])
            if (mode === 'reinstall') elapsed += timeout
        },
    })
    await assert.rejects(run(() => elapsed), { message: 'worker check: ios terminate reinstall timeout' })
    assert.deepEqual(replies, [['seed', 120_000], ['resume', 120_000], ['reinstall', 80_000]])
    assert.equal(elapsed, 480_000)
    assert.equal(commands.at(-1), 'terminate')
})

test('a late reply to the sync check cannot authorize launch', async t => {
    let elapsed = 0
    const { run, launches, commands } = privateProbe(t, { sync: () => {
        elapsed += 5000
        return '0'
    } })
    await assert.rejects(run(() => elapsed), { message: 'worker check: ios pasteboard sync deadline' })
    assert.deepEqual(launches, [])
    assert.equal(commands.at(-1), 'sync')
})

test('a slow sync check cannot extend the shared deadline or start the app', async t => {
    let elapsed = 0
    const { run, launches } = privateProbe(t, { sync: () => {
        elapsed = 480_000
        return '0'
    } })
    await assert.rejects(run(() => elapsed), { message: 'worker check: ios pasteboard sync deadline' })
    assert.deepEqual(launches, [])
})

test('private probe pins the set and checks sync before every launch through reinstall', async t => {
    const { commands, launches, run } = privateProbe(t)
    await run()
    assert.deepEqual(launches, ['seed', 'resume', 'reinstall'])
    assert.deepEqual(commands, ['bootstatus', 'install', 'get_app_container', 'sync', 'launch', 'terminate',
        'spawn', 'privacy', 'privacy', 'privacy', 'get_app_container', 'sync', 'launch', 'terminate', 'install', 'get_app_container', 'sync', 'launch', 'terminate'])
})

test('a shared login cannot use a pending private seed receipt', async t => {
    const { row } = fixture(t)
    const shared = { ...row, name: 'TetherTest-Flow-01234567-abc' }
    const sandbox = join(row.dataPath, 'Containers', 'Data', 'Application', 'sandbox')
    mkdirSync(join(sandbox, 'Documents'), { recursive: true })
    const calls = []
    function execute(_, [, command]) {
        calls.push(command)
        if (command === 'get_app_container') return sandbox
        if (command === 'launch') writeFileSync(join(sandbox, 'Documents', 'seed'), pending)
        return ''
    }
    await assert.rejects(checkLogin(id, shared.name, { devices: { ios: [shared] } }, execute),
        { message: 'worker check: ios unexpected status seed' })
    assert.deepEqual(calls, ['bootstatus', 'install', 'get_app_container', 'launch'])
})

test('a private seed without a disk count needs two cold cache reads', async t => {
    const { commands, launches, run } = privateProbe(t, {
        report: mode => mode === 'seed' ? pending : privateReceipt(mode),
    })
    await run()
    assert.deepEqual(launches, ['seed', 'resume', 'reinstall'])
    assert.deepEqual(commands.filter(command => ['install', 'launch', 'terminate'].includes(command)),
        ['install', 'launch', 'terminate', 'launch', 'terminate', 'install', 'launch', 'terminate'])
})

for (const phase of ['resume', 'reinstall']) {
    for (const [label, seed] of [['pending', pending], ['counted', privateReceipt('seed')]]) {
        for (const [receipt, reason] of [
            [pending, 'unexpected status'],
            [privateReceipt('seed'), 'unexpected status'],
            ['network-cache', 'network-cache'],
            ['network-cache-directory', 'network-cache-directory'],
            ['network-cache-content', 'network-cache-content'],
            ['network-cache-policy', 'network-cache-policy'],
        ]) {
            test(label + ' seed cannot cover ' + receipt + ' on ' + phase, async t => {
                const { commands, launches, run } = privateProbe(t, {
                    report: mode => mode === 'seed' ? seed : mode === phase ? receipt : privateReceipt(mode),
                })
                await assert.rejects(run(), { message: 'worker check: ios ' + reason + ' ' + phase })
                assert.deepEqual(launches, phase === 'resume' ? ['seed', 'resume'] : ['seed', 'resume', 'reinstall'])
                assert.equal(commands.at(-1), 'launch')
            })
        }
    }
}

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
    ['missing marker on resume', mode => mode === 'resume' ? 'pasteboard' : privateReceipt(mode), 'pasteboard resume'],
    ['inherited cookie', () => 'cookie', 'cookie seed'],
    ['missing cookie after termination', mode => mode === 'resume' ? 'cookie' : privateReceipt(mode), 'cookie resume'],
    ['missing cookie after reinstall', mode => mode === 'reinstall' ? 'cookie' : privateReceipt(mode), 'cookie reinstall'],
    ['probe without cookie assertion', () => 'seeded-v2-private', 'unexpected status seed'],
    ['camera-only probe', () => 'seeded-private', 'unexpected status seed'],
    ['legacy probe', () => 'seeded-v2', 'unexpected status seed'],
    ['untrusted result', () => 'private path', 'unexpected status seed'],
]) {
    test('private probe rejects ' + name + ' without logging contents', async t => {
        const { run } = privateProbe(t, { report })
        await assert.rejects(run(), { message: 'worker check: ios ' + failure })
    })
}

for (const [mode, result, failure] of [
    ['seed', 'network-route', 'network-route'],
    ['resume', 'network-route', 'network-route'],
    ['reinstall', 'network-route', 'network-route'],
    ['seed', 'network-inherited', 'network-inherited'],
    ['seed', 'network-http', 'network-http'],
    ['seed', 'network-listener', 'network-listener'],
    ['seed', 'network-cache-flush', 'network-cache-flush'],
    ['resume', 'network-cache-port', 'network-cache-port'],
    ['reinstall', 'network-cache-lookup', 'network-cache-lookup'],
    ['resume', 'network-cache-task', 'network-cache-task'],
    ['seed', 'network-cache', 'network-cache'],
    ['seed', 'network-cache-directory', 'network-cache-directory'],
    ['seed', 'network-cache-open', 'network-cache-open'],
    ['seed', 'network-cache-disk', 'network-cache-disk'],
    ['seed', 'network-cache-policy', 'network-cache-policy'],
    ['seed', 'network-cache-capacity', 'network-cache-capacity'],
    ['seed', 'network-cache-pending', 'unexpected status'],
    ['seed', pending + ' private', 'unexpected status'],
    ['seed', 'network-cache-disk private', 'unexpected status'],
    ['resume', 'network-cache-content', 'network-cache-content'],
    ['seed', 'seeded-v2-cookie-private', 'unexpected status'],
    ['resume', 'network-cache', 'network-cache'],
    ['reinstall', 'network-cache', 'network-cache'],
    ['reinstall', 'resumed-v2-cookie-private-network-seeded', 'unexpected status'],
]) {
    test('private probe rejects ' + result + ' at ' + mode + ' without retrying', async t => {
        const { commands, launches, run } = privateProbe(t, {
            report: phase => phase === mode ? result : privateReceipt(phase),
        })
        await assert.rejects(run(), { message: 'worker check: ios ' + failure + ' ' + mode })
        const phases = ['seed', 'resume', 'reinstall']
        assert.deepEqual(launches, phases.slice(0, phases.indexOf(mode) + 1))
        assert.equal(commands.at(-1), 'launch')
    })
}

function interrupted(t, mutate = () => {}) {
    const { root, set, marker, row } = fixture(t)
    row.state = 'Shutdown'
    const calls = []
    let present = true
    const execute = (binary, [tool, scope, dir, command, idArg]) => {
        assert.deepEqual([binary, tool, scope, dir], ['xcrun', 'simctl', '--set', set])
        if (command === 'list') return JSON.stringify({ devices: { ios: present ? [row] : [] } })
        assert.equal(idArg, id)
        calls.push(command)
        if (command === 'shutdown') {
            row.state = 'Shutdown'
            mutate(row)
        } else {
            assert.equal(command, 'delete')
            present = false
            rmSync(join(set, id), { recursive: true })
        }
    }
    const pin = pinSimulator(root, set, row, execute)
    row.state = 'Booted'
    const dispose = fence => pin.dispose(async (_, check) => assert.ok(check()), fence)
    return { pin, calls, row, set, marker, dispose }
}

test('interrupted simulator keeps its marker through the post-delete refusal check', async t => {
    const { pin, calls, set, marker, dispose } = interrupted(t)
    pin.booted()
    let checked = false
    await dispose(() => {
        assert.deepEqual(calls, ['shutdown', 'delete'])
        assert.equal(emptySet(set), false)
        assert.ok(existsSync(marker))
        checked = true
    })
    assert.ok(checked)
    assert.ok(emptySet(set))
})

test('a missing restart refusal retains the marker after native removal', async t => {
    const { marker, dispose } = interrupted(t)
    await assert.rejects(dispose(() => { throw new Error('unexpected admission') }), /unexpected admission/)
    assert.ok(existsSync(marker))
})

test('replacement of the marker during restart keeps the new fence', async t => {
    const { marker, dispose } = interrupted(t)
    await assert.rejects(dispose(() => {
        renameSync(marker, marker + '-old')
        mkdirSync(marker)
    }))
    assert.ok(existsSync(marker))
})

test('a driver that already exited cannot count as a daemon loss', async t => {
    const { pin } = interrupted(t)
    let signalled = false
    await assert.rejects(interruptSimulator({
        pin,
        daemon: { kill() { signalled = true } },
        checkActive() { throw new Error('driver exited') },
    }), /driver exited/)
    assert.ok(!signalled)
})

for (const part of ['data', 'marker', 'name', 'sibling', 'shutdown']) {
    test('interrupted simulator refuses changed ' + part + ' before destructive cleanup', async t => {
        const swap = path => {
            renameSync(path, path + '-moved')
            mkdirSync(path)
        }
        const { row, marker, set, calls, dispose } = interrupted(t, row => {
            if (part === 'shutdown') swap(row.dataPath)
        })
        if (part === 'data') swap(row.dataPath)
        if (part === 'marker') swap(marker)
        if (part === 'name') row.name = 'other'
        if (part === 'sibling') mkdirSync(join(set, '00000000-0000-0000-0000-000000000003'))
        await assert.rejects(dispose(() => {}))
        assert.deepEqual(calls, part === 'shutdown' ? ['shutdown'] : [])
        assert.ok(existsSync(marker))
    })
}

for (const failure of ['doctor', 'unreadable', 'restart', 'returned', 'none']) {
    test('private host loss requires offline inventory and a fenced restart: ' + failure, async t => {
        const { pin, calls } = interrupted(t)
        let attempts = 0
        const options = {
            pin, directory: '/unused', checkActive() {},
            daemon: { kill: signal => signal === 'SIGKILL', signalCode: 'SIGKILL', done: Promise.resolve() },
            inventoryRows: async () => failure === 'returned' && attempts ? [{}] : [],
            until: async (_, check) => assert.ok(await check()),
            start: () => ({
                exitCode: 1, output: JSON.stringify({ common: [
                    { id: 'simulator_cleanup', status: failure === 'doctor' ? 'ok' : 'fail',
                        message: failure === 'unreadable' ? 'Cannot verify' : 'Simulator work may be active or unfinished.' },
                ] }),
            }),
            startDaemon: () => {
                attempts++
                return { exitCode: 1, output: '', errors: failure === 'restart' ? 'other failure' : 'Unconfirmed Fleet cleanup' }
            },
        }
        if (failure !== 'none') {
            await assert.rejects(interruptSimulator(options))
            assert.deepEqual(calls, [])
            return
        }
        const dispose = await interruptSimulator(options)
        assert.equal(attempts, 1)
        await dispose()
        assert.equal(attempts, 2)
        assert.deepEqual(calls, ['shutdown', 'delete'])
    })
}
