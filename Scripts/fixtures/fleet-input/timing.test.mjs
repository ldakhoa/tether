import assert from 'node:assert/strict'
import test from 'node:test'
import { exerciseAndRelease, measureTaps } from './session.mjs'
import { fixtureBuildLimit, iosPreparationBudget, prepare, probe } from './timing.mjs'

const name = 'TetherTest-Flow-abcdef12-123'
const env = {
    TETHER_ISOLATED_TEST_DEVICES: '1', TETHER_SIM_HELD: '1', TETHER_FRAME_MODE: 'frame',
    TETHER_EMULATOR_AVD: name, TETHER_EMULATOR_SERIAL: 'emulator-5554', TETHER_EMULATOR_PID: '123',
    ANDROID_HOME: '/tmp/sdk', TETHER_SIM_UDIDS: '12345678-1234-1234-1234-123456789abc',
}

const listing = 'emulator-5554 device model:pixel transport_id:21\n'
function withEmulator(run) {
    return (tool, args) => {
        if (args[0] === 'devices') return 'other device transport_id:12\n' + listing
        if (args.includes('get-serialno')) return env.TETHER_EMULATOR_SERIAL
        if (tool.endsWith('/adb') && !args.includes('emu')) assert.deepEqual(args.slice(0, 2), ['-t', '21'])
        return run(tool, args)
    }
}

test('requires one online Android transport before installing or changing the test guest', () => {
    for (const devices of ['', listing + listing, listing.replace('device ', 'offline '),
        'emulator-5554 device', listing.replace(':21', ':0'), listing.trim() + ' transport_id:2']) {
        const commands = []
        assert.throws(() => prepare('/', 'android', name, env, (_, args) => {
            commands.push(args[0])
            return devices
        }), /ambiguous test emulator|invalid adb transport/)
        assert.deepEqual(commands, ['Scripts/fixtures/fleet-input/build.sh', 'devices'])
    }
    const actions = []
    assert.throws(() => prepare('/', 'android', name, env, (_, args) => {
        if (args.includes('devices')) return listing
        if (args.includes('emu')) return name
        if (args.includes('get-serialno')) return 'emulator-5600'
        if (args.includes('install') || args.includes('shell')) actions.push(args)
    }), /test emulator changed/)
    assert.deepEqual(actions, [])
})

test('requires isolated frame mode before any command', () => {
    for (const key of ['TETHER_ISOLATED_TEST_DEVICES', 'TETHER_SIM_HELD', 'TETHER_FRAME_MODE']) {
        let commands = 0
        assert.throws(() => prepare('/', 'android', name, { ...env, [key]: '' }, () => commands++))
        assert.equal(commands, 0)
    }
})

test('refuses mismatched virtual devices before installation', () => {
    for (const platform of ['ios', 'android']) {
        const commands = []
        assert.throws(() => prepare('/', platform, name, env, withEmulator((_, args) => {
            commands.push(args)
            return platform === 'ios' ? JSON.stringify({ devices: { os: [{ name, udid: 'different' }] } }) : 'different'
        })))
        assert.equal(commands.length, 2)
        assert.ok(!commands.flat().includes('install'))
    }
})

test('rechecks Android identity after install before launch', () => {
    let reads = 0
    let launch = false
    assert.throws(() => prepare('/', 'android', name, env, withEmulator((_, args) => {
        if (args.includes('emu')) return ++reads === 1 ? name : 'changed'
        if (args.includes('shell')) launch = true
        return 'Success'
    })))
    assert.equal(reads, 2)
    assert.equal(launch, false)
})

test('only the isolated keyboard AVD can change handwriting settings and launch after readback', () => {
    for (const scenario of ['non-keyboard', 'before put', 'before get', 'before launch', 'ignored', 'confirmed']) {
        const actions = []
        const checks = ['initial', 'before put', 'before get', 'before launch']
        const keyboard = scenario === 'non-keyboard' ? '0' : '1'
        const run = (_, args) => {
            if (args.includes('emu')) return checks.shift() === scenario ? 'wrong device' : name
            if (args.includes('install')) return 'Success'
            if (args.includes('settings')) {
                const method = actions.length ? 'get' : 'put'
                assert.deepEqual(args, ['-t', '21', 'shell', 'settings', method,
                    'secure', 'stylus_handwriting_enabled', ...(method === 'get' ? [] : ['0'])])
                actions.push(method)
                return scenario === 'ignored' ? '1' : '0\n'
            }
            if (args.includes('am')) { actions.push('launch'); return 'Status: ok' }
        }
        const start = () => prepare('/', 'android', name, { ...env, TETHER_TEST_FLEET_KEYBOARD: keyboard }, withEmulator(run))
        if (scenario === 'non-keyboard' || scenario === 'confirmed') start()
        else assert.throws(start)
        assert.deepEqual(actions, {
            'non-keyboard': ['launch'], 'before put': [], 'before get': ['put'],
            'before launch': ['put', 'get'], ignored: ['put', 'get'], confirmed: ['put', 'get', 'launch'],
        }[scenario])
    }
})

test('reads only fixed Pulse events from the same Android test device and process', () => {
    let changed = false
    const decode = prepare('/', 'android', name, env, withEmulator((_, args) => {
        if (args.includes('emu')) return changed ? 'reused' : name
        if (args.includes('install')) return 'Success'
        if (args.includes('am')) return 'Status: ok'
        if (args.includes('pidof')) return '421'
        if (args.includes('logcat')) {
            assert.ok(args.includes('--pid=421'))
            return 'front\nfocus\neditor\npreIme\nkey\nupdated\nprivate entry\nkey 7\nclick\nback\n'
        }
        return ''
    }))
    assert.deepEqual(decode.keyboardEvents(), ['front', 'focus', 'editor', 'preIme', 'key', 'updated', 'back'])
    assert.equal(decode.clicks(), 1)
    changed = true
    assert.throws(() => decode.keyboardEvents())
})

const iosTarget = { name, udid: env.TETHER_SIM_UDIDS, state: 'Booted' }
const inventory = (...targets) => JSON.stringify({ devices: { os: targets } })

test('rechecks the one exact booted iOS target before launching', () => {
    for (const bad of ['', inventory(), inventory(iosTarget, iosTarget),
        inventory({ ...iosTarget, name: 'another' }), inventory({ ...iosTarget, state: 'Shutdown' }),
        inventory(iosTarget, { ...iosTarget, udid: 'another' })]) {
        const calls = []
        assert.throws(() => prepare('/', 'ios', name, env, (tool, args) => {
            if (tool === 'bash') return
            calls.push(args[1])
            return calls.length === 1 ? inventory(iosTarget) : bad
        }), { message: 'Pulse iOS identity unconfirmed' })
        assert.deepEqual(calls, ['list', 'install', 'list'])
    }
})

test('shares a bounded iOS preparation deadline and pins each mutation', () => {
    let elapsed = 0
    const calls = []
    prepare('/', 'ios', name, env, (tool, args, options) => {
        if (tool === 'bash') { elapsed += 20_000; return }
        assert.equal(options.stdio, 'pipe')
        assert.equal(options.killSignal, 'SIGKILL')
        const stage = args[1]
        calls.push([stage, options.timeout])
        if (stage !== 'list') assert.equal(args[2], iosTarget.udid)
        elapsed += stage === 'list' ? 25_000 : 110_000
        return inventory(iosTarget)
    }, () => elapsed)
    assert.deepEqual(calls, [['list', 120_000], ['install', 120_000], ['list', 120_000], ['launch', 150_000]])
})

test('the fixture build gets up to two minutes of the preparation budget, device commands 30 s', () => {
    const calls = []
    assert.throws(() => prepare('/', 'android', name, env, (tool, args, options) => {
        calls.push([tool, args[0], options.timeout])
        return ''
    }), /missing or ambiguous test emulator/)
    assert.deepEqual(calls, [['bash', 'Scripts/fixtures/fleet-input/build.sh', fixtureBuildLimit],
        [env.ANDROID_HOME + '/platform-tools/adb', 'devices', 30000]])
    // What is left of the budget bounds the build; with nothing left, nothing runs.
    for (const [spent, limit] of [[iosPreparationBudget - 45_000, 45_000], [iosPreparationBudget, 0]]) {
        const clock = [0, spent]
        const builds = []
        assert.throws(() => prepare('/', 'ios', name, env, (tool, args, options) => {
            builds.push(options.timeout)
            throw new Error('stopped after the build')
        }, () => clock.shift() ?? spent), limit ? /stopped after the build/ : /Pulse fixture build deadline/)
        assert.deepEqual(builds, limit ? [limit] : [])
    }
})

test('one slow list after installation still verifies the pinned guest before launch', () => {
    const calls = []
    let ms = 0
    const decode = prepare('/', 'ios', name, env, (tool, args, options) => {
        if (tool === 'bash') return
        const stage = args[1]
        calls.push(stage)
        if (stage === 'list') {
            assert.deepEqual(args.slice(2), ['devices', 'booted', '-j'])
            const duration = calls.length === 1 ? 500 : 75_000
            if (duration >= options.timeout) throw Object.assign(new Error(), { code: 'ETIMEDOUT' })
            ms += duration
            return inventory(iosTarget)
        }
        assert.equal(args[2], iosTarget.udid)
        if (stage === 'install') ms += 80_000
        if (stage === 'launch') assert.equal(options.timeout, 174_500)
    }, () => ms)
    assert.deepEqual(calls, ['list', 'install', 'list', 'launch'])
    assert.deepEqual(decode.inventory, { checks: 2, beforeInstallMs: 500, beforeLaunchMs: 75_000, maxMs: 75_000 })
})

test('post-install inventory has both a command cap and the remaining preparation deadline', () => {
    for (const busy of [false, true]) for (const fault of ['late', 'timeout', 'replaced']) {
        const calls = []
        let ms = 0, limit
        const run = (tool, args, options) => {
            if (tool === 'bash') { ms += 20_000; return }
            calls.push(args[1])
            if (calls.length <= 2) {
                ms += busy ? 110_000 : 1000
                return inventory(iosTarget)
            }
            limit = options.timeout
            if (fault === 'timeout') {
                ms += limit + 20
                throw Object.assign(new Error('private'), { code: 'ETIMEDOUT' })
            }
            ms += limit - (fault === 'late' ? 0 : 1)
            return inventory({ ...iosTarget, name: 'private' })
        }
        const cap = busy ? 90_000 : 120_000
        const message = {
            late: `list deadline before launch (${cap} ms of ${cap} ms)`,
            timeout: `list timeout before launch (${cap + 20} ms of ${cap} ms)`,
            replaced: 'identity unconfirmed',
        }[fault]
        assert.throws(() => prepare('/', 'ios', name, env, run, () => ms), { message: 'Pulse iOS ' + message })
        assert.equal(limit, cap)
        assert.deepEqual(calls, ['list', 'install', 'list'])
    }
})

test('stops on timeout or late success without leaking paths or replaying iOS input setup', () => {
    for (const stage of ['install', 'launch']) for (const late of [true, false]) {
        const calls = []
        let elapsed = 0
        assert.throws(() => prepare('/private', 'ios', name, env, (tool, args, options) => {
            if (tool === 'bash') return
            calls.push(args[1])
            if (args[1] === stage) {
                if (!late) throw Object.assign(new Error('/private'), { code: 'ETIMEDOUT' })
                elapsed += options.timeout
            }
            return inventory(iosTarget)
        }, () => elapsed), { message: 'Pulse iOS ' + stage + (late ? ' deadline' : ' timeout') })
        assert.deepEqual(calls, stage === 'install' ? ['list', 'install'] : ['list', 'install', 'list', 'launch'])
    }
})

test('an iOS keyboard trial needs responsive guest preferences after launch, inside setup time', () => {
    // Simulate a stalled read between two fast ones on a fresh runtime.
    const calls = []
    const durations = [300, 82000, 300, 300]
    let elapsed = 0
    const decode = prepare('/', 'ios', name, { ...env, TETHER_TEST_FLEET_KEYBOARD: '1' }, (tool, args, options) => {
        if (tool === 'bash') return
        const stage = args[1]
        calls.push(stage)
        if (stage !== 'spawn') return inventory(iosTarget)
        assert.equal(calls.at(-2), 'list')
        assert.deepEqual(args, ['simctl', 'spawn', iosTarget.udid, 'defaults', 'domains'])
        assert.equal(options.stdio, 'pipe')
        assert.ok(options.timeout <= 120000)
        elapsed += durations.shift()
        return 'private domains'
    }, () => elapsed)
    assert.deepEqual(calls, ['list', 'install', 'list', 'launch', 'list', 'spawn', 'list', 'spawn',
        'list', 'spawn', 'list', 'spawn'])
    assert.deepEqual(decode.preferenceTimes, [300, 82000, 300, 300])
})

test('late, failed or unpinned preference checks cannot launch twice or disclose guest data', () => {
    for (const fault of ['identity', 'late', 'error', 'empty', 'busy']) {
        let elapsed = 0
        const calls = []
        const run = (tool, args, options) => {
            if (tool === 'bash') return
            const stage = args[1]
            if (stage === 'list' && calls.includes('launch') && fault === 'identity') return inventory()
            calls.push(stage)
            if (stage !== 'spawn') return inventory(iosTarget)
            if (fault === 'late') elapsed += options.timeout
            if (fault === 'error') throw new Error('private error')
            if (fault === 'busy') elapsed += 50000
            return fault === 'empty' ? '  ' : 'private domains'
        }
        assert.throws(() => prepare('/', 'ios', name, { ...env, TETHER_TEST_FLEET_KEYBOARD: '1' }, run, () => elapsed),
            error => {
                assert.match(error.message, /Pulse iOS/)
                assert.doesNotMatch(error.message, /private/)
                return true
            })
        assert.deepEqual(calls.filter(stage => ['install', 'launch'].includes(stage)), ['install', 'launch'])
        assert.equal(calls.filter(stage => stage === 'spawn').length, fault === 'identity' ? 0 : fault === 'busy' ? 7 : 1)
    }
})

function hostedKeyboard(fault) {
    const commands = []
    let ms = 0, waits = 0, samples = 0
    const run = (tool, args, options) => {
        if (tool === 'bash') return
        const stage = args[1]
        const last = commands.at(-1)
        commands.push(stage)
        if (stage === 'list') {
            if (fault === 'replaced' && waits) return inventory({ ...iosTarget, name: 'private-replacement' })
            // Only the second pair, immediately before the notification check.
            if (waits === 1 && commands.filter(c => c === 'spawn').length === 5) {
                if (fault === 'inventory') ms += 57_715
                if (fault === 'boundary') ms += 9900
                if (fault === 'timely') ms += 9899
            }
            return inventory(iosTarget)
        }
        assert.equal(args[2], iosTarget.udid)
        if (stage !== 'spawn') return 'ok'
        assert.equal(last, 'list')
        assert.equal(options.stdio, 'pipe')
        if (args[3] === 'defaults') return 'private domains'
        assert.deepEqual(args.slice(3), ['notifyutil', '-g', 'com.apple.accessibility.cache.ax'])
        samples++
        if (fault === 'timeout') throw Object.assign(new Error('private failure'), { code: 'ETIMEDOUT' })
        if (fault === 'missing') return ''
        ms += fault === 'slow' && samples === 2 ? 2500 : 100
        return 'com.apple.accessibility.cache.ax 0'
    }
    const sleep = async interval => {
        assert.equal(interval, 10_000)
        waits++
        ms += interval
        if (fault === 'stall' && waits === 2) ms += 4000
        if (fault === 'deadline') ms = 330_000
    }
    const decode = prepare('/', 'ios', name, { ...env, TETHER_TEST_FLEET_KEYBOARD: '1' }, run, () => ms)
    return { commands, settle: () => decode.settle(sleep), snapshot: () => ({ ms, waits, samples }) }
}

test('hosted iOS readiness spans 30 seconds and restarts on a late guest read or host wake', async () => {
    for (const fault of ['none', 'slow', 'stall']) {
        const { commands, settle, snapshot } = hostedKeyboard(fault)
        const report = await settle()
        const { ms, waits, samples } = snapshot()
        assert.ok(ms >= 30_000)
        assert.equal(samples, fault === 'none' ? 4 : 6)
        assert.equal(waits, samples - 1)
        assert.equal(report.samples, samples)
        assert.equal(report.elapsedMs, ms)
        assert.doesNotMatch(JSON.stringify(report), /private|accessibility|12345678/)
        assert.deepEqual(commands.filter(c => ['install', 'launch'].includes(c)), ['install', 'launch'])
    }
})

test('both fresh identity checks count towards each hosted readiness sample', async () => {
    for (const [fault, expectedMs, expectedCount] of [
        ['inventory', 57_815, 6], ['boundary', 10_000, 6], ['timely', 9999, 4],
    ]) {
        const { commands, settle, snapshot } = hostedKeyboard(fault)
        const report = await settle()
        assert.equal(snapshot().samples, expectedCount)
        assert.equal(report.maxPairMs, expectedMs)
        assert.equal(report.maxReadMs, 100)
        assert.equal(report.elapsedMs, snapshot().ms)
        assert.deepEqual(commands.filter(c => ['install', 'launch'].includes(c)), ['install', 'launch'])
    }
})

test('hosted iOS readiness aborts on lost identity, failed read or elapsed setup budget', async () => {
    for (const fault of ['timeout', 'missing', 'replaced', 'deadline']) {
        const { commands, settle, snapshot } = hostedKeyboard(fault)
        await assert.rejects(settle, error => {
            assert.match(error.message, /Pulse iOS/)
            assert.doesNotMatch(error.message, /private|12345678/)
            return true
        })
        assert.equal(snapshot().samples, 1)
        assert.deepEqual(commands.filter(c => ['install', 'launch'].includes(c)), ['install', 'launch'])
    }
})

function fake() {
    let ms = 0
    const advance = step => { ms += step }
    const timing = probe(data => { advance(5); return data.toString() }, () => ms, advance)
    return { advance, ...timing, receive: value => timing.receive(Buffer.from(value)) }
}
const check = () => {}

test('uses first matching arrival before decode or acknowledgement', async () => {
    const { receive, measure, advance } = fake()
    receive('blue')
    let i = 0
    const samples = await measure(check, () => {
        advance(11)
        receive('other')
        const expected = i++ % 2 ? 'blue' : 'red'
        receive(expected)
        advance(2)
        receive(expected)
        advance(90)
    })
    assert.deepEqual(samples, Array(10).fill(16))
})

test('a missed iOS tap reports only Watch counts and releases without starting a cold tree read', async () => {
    for (const [frames, blue, other] of [[[], 0, 0], [['blue', 'private response', 'blue'], 2, 1]]) {
        const input = fake()
        input.receive('blue')
        const calls = [], notes = []
        const run = () => measureTaps(input, check, 10, {
            platform: 'ios', keyboard: true, diagnostic: line => notes.push(line),
            call(name, fields) {
                calls.push(name)
                if (name !== 'tap') throw Error('tree still running after client timeout')
                assert.deepEqual(fields, { x: 120, y: 240 })
                for (const frame of frames) input.receive(frame)
            },
        })
        await assert.rejects(exerciseAndRelease(run, () => calls.push('disconnect')),
            { message: 'Missing red Watch frame after tap 1' })
        assert.deepEqual(calls, ['tap', 'disconnect'])
        assert.deepEqual(notes, ['Pulse Watch ' + JSON.stringify({
            tap: 1, expected: 'red', acknowledged: true, blue, red: 0, other,
        })])
    }
})

test('a matching Watch frame cannot turn a lost iOS tap reply into success', async () => {
    const input = fake()
    input.receive('blue')
    const lost = Error('lost reply')
    const notes = [], calls = []
    const run = () => measureTaps(input, check, 10, {
        platform: 'ios', keyboard: true, diagnostic: line => notes.push(line),
        call(name) {
            calls.push(name)
            if (calls.length === 1) {
                input.receive('red')
                return
            }
            input.receive('blue')
            throw lost
        },
    })
    await assert.rejects(exerciseAndRelease(run, () => calls.push('disconnect')), error => error === lost)
    assert.deepEqual(calls, ['tap', 'tap', 'disconnect'])
    assert.deepEqual(notes, ['Pulse Watch ' + JSON.stringify({
        tap: 2, expected: 'blue', acknowledged: false, blue: 1, red: 0, other: 0,
    })])
})

test('an Android tap failure still reports the fixture controls without the tree', async () => {
    const input = fake()
    input.receive('blue')
    const calls = [], notes = []
    await assert.rejects(measureTaps(input, check, 10, {
        platform: 'android', keyboard: true, diagnostic: line => notes.push(line),
        call(name) {
            calls.push(name)
            if (name === 'query_ui_tree') return 'Pulse input Fleet timing target Pulse keyboard hidden private'
        },
    }), /Missing red Watch frame after tap 1/)
    assert.deepEqual(calls, ['tap', 'query_ui_tree'])
    assert.deepEqual(notes, ['Pulse controls ' + JSON.stringify({
        field: true, target: true, hidden: true, shown: false,
    })])
})

test('no replay on missing color, closed Watch, invalid frame or ambiguous reply', async () => {
    for (const reason of ['missing', 'closed', 'invalid', 'ambiguous']) {
        const { receive, measure } = fake()
        receive('blue')
        let calls = 0
        await assert.rejects(measure(() => {
            if (calls && reason === 'closed') throw Error('closed')
        }, () => {
            calls++
            if (reason === 'invalid') receive(Buffer.alloc(1024 * 1024 + 1))
            else if (reason === 'ambiguous') { receive('red'); throw Error('ambiguous') }
            else receive('blue')
        }), new RegExp(reason, 'i'))
        assert.equal(calls, 1)
    }
})

test('long samples vary cadence deterministically and reject invalid counts before tapping', async () => {
    const gaps = []
    const timing = probe(data => data.toString(), () => 0, gap => gaps.push(gap))
    timing.receive(Buffer.from('blue'))
    let taps = 0
    const tap = () => timing.receive(Buffer.from(taps++ % 2 ? 'blue' : 'red'))
    for (const count of [0, 1, 50, 101, NaN]) await assert.rejects(timing.measure(check, tap, count))
    assert.equal(taps, 0)
    assert.equal((await timing.measure(check, tap, 100)).length, 100)
    assert.equal(taps, 100)
    assert.equal(new Set(gaps).size, 100)
    assert.equal(Math.min(...gaps), 251)
    assert.equal(Math.max(...gaps), 449)
    assert.equal(gaps.reduce((a, b) => a + b), 35000)
})

test('a missing response reports the failed tap and only synthetic click counts', async () => {
    for (const available of [true, false]) {
        const decode = bytes => bytes.toString()
        decode.clicks = () => {
            if (!available) throw Error('private device diagnostic')
            return 1
        }
        let ms = 0
        const timing = probe(decode, () => ms, wait => { ms += wait })
        timing.receive(Buffer.from('blue'))
        let taps = 0
        await assert.rejects(timing.measure(check, () => {
            if (++taps === 1) timing.receive(Buffer.from('red'))
        }), { message: 'Missing blue Watch frame after tap 2' + (available ? ', app reported 1 clicks' : '') })
        assert.equal(taps, 2)
    }
})
