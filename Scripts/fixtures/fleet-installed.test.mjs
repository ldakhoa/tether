import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { daemonEnvironment, exerciseTyping, fieldVisible, receipt, selectRuntimes } from './fleet-installed.mjs'

function run(args, input) {
    return spawnSync(process.execPath, [fileURLToPath(new URL('./fleet-installed.mjs', import.meta.url)), ...args],
        { encoding: 'utf8', timeout: 5000, input })
}

const helper = (...args) => run(args)
const current = ['installed-current', 'installed-current-27']

test('the staged Release uses either the original candidate or the full dispatched commit', () => {
    const revision = 'ab'.repeat(20)
    const original = '473c632b9b60fe5fab95f54ce30f1bbf5029f916'
    const select = (suite, sha) => helper('revision', suite, sha)
    for (const [suite, expected] of [['installed', original], ...current.map(suite => [suite, revision])]) {
        const result = select(suite, revision)
        assert.equal(result.status, 0, result.stderr)
        assert.equal(result.stdout, expected + '\n')
    }
    for (const [suite, sha] of [
        ['frame', revision], ['keyboard', revision], ['installed-old', revision],
        ['installed-current', 'main'], ['installed-current', revision.slice(1)],
        ['installed', ''], ['installed-current', revision + '\n'], ['installed-current-27', 'main'],
    ]) {
        const result = select(suite, sha)
        assert.equal(result.status, 1)
        assert.equal(result.stdout, '')
    }
})

test('only the current Release adds the three demo host checks to the two dashboard cases', () => {
    const source = readFileSync(new URL('../test-flow-fleet.mjs', import.meta.url), 'utf8')
    const titles = [...source.matchAll(/^\s*test\('([^']+)',/gm)].map(match => match[1])
    const dashboard = ['tablet workspace', 'phone tabs']
    const demos = ['an offline Mac', 'browser cold boot', 'two browser accounts']
    for (const [suite, prefixes] of [['installed', dashboard], ...current.map(suite => [suite, [...dashboard, ...demos]])]) {
        const result = helper('browser', suite)
        assert.equal(result.status, 0, result.stderr)
        const names = result.stdout.trim().split('|')
        assert.equal(names.length, prefixes.length)
        for (const [i, prefix] of prefixes.entries()) {
            assert.ok(names[i].startsWith(prefix))
            assert.equal(titles.filter(title => title === names[i]).length, 1)
        }
    }
    const invalid = helper('browser', 'frame')
    assert.equal(invalid.status, 1)
    assert.equal(invalid.stdout, '')
})

test('both installed daemons use the selected Xcode without inheriting unrelated settings', () => {
    const base = { HOME: '/fixture', PATH: '/bin', TMPDIR: '/scratch' }
    const selected = '/Applications/Xcode Beta.app/Contents/Developer'
    for (const approved of [false, true]) {
        const expected = {
            ...base,
            TETHER_VIEWPROBE_LIBRARY: '/bin/TetherViewProbe.dylib',
            TETHER_SIMULATOR_TEXT_APPS: approved ? 'dev.tether.a11yfixture' : 'dev.tether.webfixture',
        }
        const env = { ...base, UNRELATED: 'ignored', TETHER_SIMULATOR_TEXT_APPS: 'other' }
        assert.deepEqual(daemonEnvironment('/bin', approved, env), expected)
        assert.deepEqual(daemonEnvironment('/bin', approved, { ...env, DEVELOPER_DIR: selected }),
            { ...expected, DEVELOPER_DIR: selected })
    }
})

function runtime(version, extra = {}) {
    return {
        version, identifier: 'com.apple.CoreSimulator.SimRuntime.iOS-' + version.replaceAll('.', '-'),
        isAvailable: true, supportedDeviceTypes: [{ identifier: 'com.apple.CoreSimulator.SimDeviceType.iPhone-17' }],
        ...extra,
    }
}

test('checks both named runtimes when installed and reports the real version of a fallback', () => {
    const older = runtime('26.3.1', { identifier: runtime('26.3').identifier })
    const newer = runtime('27.0')
    const next = runtime('27.1')
    const selected = runtimes => selectRuntimes({ runtimes }).map(row => row.version)
    assert.deepEqual(selected([next, newer, older]), ['26.3.1', '27.0'])
    assert.deepEqual(selected([next, older]), ['26.3.1'])
    assert.deepEqual(selected([runtime('26.9'), runtime('26.10')]), ['26.10'])
})

test('the iOS 27 check requires exactly 27.0 on iPhone 17 even when other runtimes work', () => {
    const select = (suite, runtimes) => run(['select', suite], JSON.stringify({ runtimes }))
    const suite = 'installed-current-27'
    const target = runtime('27.0')
    const others = [runtime('26.3.1'), runtime('27.2')]
    const result = select(suite, [...others, target])
    assert.equal(result.status, 0, result.stderr)
    assert.equal(result.stdout, target.identifier + ' 27.0\n')
    assert.equal(result.stderr, '')
    for (const rows of [others, [runtime('27.0.1')], [...others, runtime('27.0', { isAvailable: false })],
        [...others, runtime('27.0', { supportedDeviceTypes: [] })]]) {
        const refused = select(suite, rows)
        assert.equal(refused.status, 1)
        assert.equal(refused.stdout, '')
        assert.match(refused.stderr, /requires iOS 27\.0/)
    }
    assert.equal(select('other', others).status, 1)
    for (const legacy of ['installed', 'installed-current']) {
        const fallback = select(legacy, [runtime('26.5')])
        assert.equal(fallback.status, 0, fallback.stderr)
        assert.equal(fallback.stdout, runtime('26.5').identifier + ' 26.5\n')
        assert.match(fallback.stderr, /Requested iOS 27\.0 is absent/)
    }
})

test('an absent, unsupported, ambiguous or inconsistent runtime never reaches simctl', () => {
    const valid = runtime('27.0')
    const skipped = [runtime('25.4'), runtime('26.3.1', { isAvailable: false }),
        runtime('27.0', { supportedDeviceTypes: [] }), runtime('26.3', { identifier: 'not-iOS' })]
    assert.throws(() => selectRuntimes({ runtimes: skipped }), /No installed/)
    assert.throws(() => selectRuntimes({ runtimes: [valid, valid] }), /ambiguous/)
    assert.throws(() => selectRuntimes({ runtimes: [{ ...valid, version: '26.3.1' }] }), /mismatch/)
    assert.throws(() => selectRuntimes({ runtimes: [{ ...valid, version: '27.0 extra' }] }))
})

test('an unrelated failure, transport error or success cannot satisfy an expected refusal', () => {
    const reply = (status, isError, text) => ({
        status, stdout: JSON.stringify({ isError, content: [{ type: 'text', text }] }),
    })
    const refused = response => receipt('fill', response, 'field refused')
    assert.equal(refused(reply(1, true, 'field refused')), 'field refused')
    for (const result of [reply(0, false, 'field refused'), reply(1, false, 'field refused'),
        reply(1, true, 'unavailable'), reply(null, true, 'field refused'), { status: 1, stdout: '' }]) {
        assert.throws(() => refused(result))
    }
})

test('readback requires one unchanged field and the actual delegate marker, with no paste', () => {
    const field = { identifier: 'codeField', value: '1234' }
    const marker = { identifier: 'refusedReplacement' }
    const read = (...children) => fieldVisible({ root: { children } }, '1234', { marker: marker.identifier, preserved: true })
    assert.equal(read(field, marker), true)
    assert.equal(read(field), false)
    assert.equal(read(marker), false)
    assert.throws(() => read({ ...field, value: '' }, marker), /changed/)
    assert.throws(() => read(field, field, marker), /ambiguous/)
    assert.throws(() => read(field, marker, { identifier: 'unexpectedPaste' }), /paste/)
    assert.throws(() => fieldVisible({ root: field, omitted: 1 }, '1234'), /incomplete/)
})

test('seeing an empty field is not enough to send the first key', async () => {
    const field = {
        identifier: 'codeField', enabled: true, frame: { width: 80, height: 20 },
        traits: ['focused', 'nonSecure'],
    }
    const ready = (node, ...others) => fieldVisible({ root: { children: [node, ...others] } }, '', { focus: true })
    assert.equal(ready(field), true)
    for (const change of [
        { traits: [] }, { traits: ['focused'] }, { traits: ['nonSecure'] },
        { traits: ['focused', 'nonSecure', 'secure'] }, { value: '1234' },
        { enabled: false }, { frame: { width: 0, height: 20 } },
    ]) assert.equal(ready({ ...field, ...change }), false)
    assert.equal(ready(field, { identifier: 'other', traits: ['focused'] }), false)

    for (const approved of [false, true]) {
        const calls = []
        await assert.rejects(exerciseTyping(approved, tool => calls.push(tool), (value, options) => {
            assert.equal(value, '')
            if (options.beforeTap) return
            assert.equal(options.focus, true)
            throw new Error('focus unavailable')
        }), /focus unavailable/)
        assert.deepEqual(calls, approved ? ['launch_app', 'tap'] : ['launch_app'])
    }
})

test('the approved profile taps only the ready code field, then waits for keyboard focus', async () => {
    const empty = { identifier: 'codeField', enabled: true, frame: { width: 80, height: 20 } }
    const ready = root => fieldVisible({ root }, '', { beforeTap: true })
    assert.ok(ready(empty))
    for (const change of [{ enabled: false }, { frame: { width: 0, height: 20 } },
        { value: 'old' }, { traits: ['secure'] }, { traits: ['focused'] }]) {
        assert.equal(ready({ ...empty, ...change }), false)
    }
    const seen = []
    await assert.rejects(exerciseTyping(true, (tool, args) => {
        seen.push([tool, args])
        if (tool === 'tap') throw new Error('tap uncertain')
    }, (value, options) => seen.push([value, options])), /tap uncertain/)
    assert.deepEqual(seen, [
        ['launch_app', { bundle_id: 'dev.tether.a11yfixture', arguments: ['--check-typing'], terminate_running: true }],
        ['', { beforeTap: true }], ['tap', { identifier: 'codeField' }],
    ])
})

test('a false success observes the delegate without sending another key or logging the reply', async () => {
    for (const rejected of [true, false]) {
        const edits = []
        let checked = 0
        await assert.rejects(exerciseTyping(true, (tool, args, refusal) => {
            if (tool !== 'type_text') return
            edits.push(args.text)
            return receipt(tool, { status: 0, stdout: 'private reply' }, refusal)
        }, (expected, options) => {
            if (!options.marker) return
            checked++
            assert.equal(expected, '')
            assert.equal(options.marker, 'rejectedZeros4')
            if (!rejected) throw new Error('private observation')
        }), error => {
            assert.doesNotMatch(error.message, /private/)
            return error.message.includes(rejected ? 'delegate rejected all four' : 'could not confirm all four')
        })
        assert.equal(checked, 1)
        assert.deepEqual(edits, ['0000'])
    }
})

test('each edit is checked before proceeding and a failed observation never replays it', async () => {
    const calls = []
    const observe = []
    const call = (tool, args, refusal) => calls.push([tool, args.typing, args.clear, Boolean(refusal)])
    await exerciseTyping(false, call, (value, options) => observe.push([value, options?.preserved]))
    assert.deepEqual(calls.slice(2), [
        ['type_text', 'keys', true, true], ['type_text', 'auto', true, true],
        ['type_text', 'direct', true, true], ['fill', undefined, undefined, true],
    ])
    assert.deepEqual(observe.slice(2), Array(4).fill(['1234', true]))
    calls.length = 0
    await assert.rejects(exerciseTyping(true, call, (_, { marker } = {}) => {
        if (marker === 'refusedReplacement') throw new Error('lost original value')
    }), /lost original/)
    assert.deepEqual(calls.slice(2), [
        ['type_text', 'keys', false, true], ['type_text', 'keys', false, false],
        ['type_text', 'direct', true, true],
    ])
    const values = []
    await exerciseTyping(true, call, value => values.push(value))
    assert.deepEqual(values, ['', '', '', '1234', '1234', 'đổi', '東京🙂'])
})
