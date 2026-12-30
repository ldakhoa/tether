import assert from 'node:assert/strict'
import { test } from 'node:test'
import { exerciseTyping, fieldVisible, receipt, selectRuntimes } from './fleet-installed.mjs'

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
    const read = (...children) => fieldVisible({ root: { children } }, '1234', marker.identifier, true)
    assert.equal(read(field, marker), true)
    assert.equal(read(field), false)
    assert.equal(read(marker), false)
    assert.throws(() => read({ ...field, value: '' }, marker), /changed/)
    assert.throws(() => read(field, field, marker), /ambiguous/)
    assert.throws(() => read(field, marker, { identifier: 'unexpectedPaste' }), /paste/)
    assert.throws(() => fieldVisible({ root: field, omitted: 1 }, '1234'), /incomplete/)
})

test('each edit is checked before proceeding and a failed observation never replays it', async () => {
    const calls = []
    const observe = []
    const call = (tool, args, refusal) => calls.push([tool, args.typing, args.clear, Boolean(refusal)])
    await exerciseTyping(false, call, (value, _, preserved) => observe.push([value, preserved]))
    assert.deepEqual(calls.slice(2), [
        ['type_text', 'keys', true, true], ['type_text', 'auto', true, true],
        ['type_text', 'direct', true, true], ['fill', undefined, undefined, true],
    ])
    assert.deepEqual(observe.slice(2), Array(4).fill(['1234', true]))
    calls.length = 0
    await assert.rejects(exerciseTyping(true, call, (_, marker) => {
        if (marker === 'refusedReplacement') throw new Error('lost original value')
    }), /lost original/)
    assert.deepEqual(calls.slice(1), [
        ['type_text', 'keys', false, true], ['type_text', 'keys', false, false],
        ['type_text', 'direct', true, true],
    ])
    const values = []
    await exerciseTyping(true, call, value => values.push(value))
    assert.deepEqual(values, ['', '', '1234', '1234', 'đổi', '東京🙂'])
})
