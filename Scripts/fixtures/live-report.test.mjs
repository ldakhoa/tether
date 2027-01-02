import assert from 'node:assert/strict'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { liveTitle, verifyLiveReport } from './live-report.mjs'

const pair = { TETHER_LIVE_FRAME: 'ios', TETHER_FRAME_MODE: 'private-suite' }
const loss = { ...pair, TETHER_TEST_PRIVATE_COMMAND_LOSS: '1' }
const imported = { ...pair, TETHER_FRAME_MODE: 'import-suite' }

test('a Swift import needs separate iPhones and its own report', () => {
    assert.match(liveTitle(imported), /two reviewed Swift methods on separate private iPhones/)
    assert.throws(() => liveTitle({ ...imported, TETHER_LIVE_FRAME: 'android' }))
    assert.throws(() => liveTitle({ ...imported, TETHER_TEST_PRIVATE_COMMAND_LOSS: '1' }))
})

test('live report distinguishes cold, warm, frame, private pair and interruption', () => {
    const android = { TETHER_LIVE_FRAME: 'android', TETHER_FRAME_MODE: 'suite' }
    assert.equal(liveTitle(pair), 'live device sends a watch frame across two private iOS leases')
    assert.equal(liveTitle(loss), 'live device sends a watch frame before private iOS daemon loss')
    assert.equal(liveTitle(android), 'live device sends a watch frame during a cold external suite')
    assert.equal(liveTitle({ ...android, TETHER_TEST_FLEET_WORKER: '1', TETHER_TEST_FLEET_WARM: '1' }),
        'live device sends a watch frame during a warm external suite')
    assert.equal(liveTitle({ ...android, TETHER_FRAME_MODE: 'frame' }), 'live device sends its first watch frame through the hub')
    assert.throws(() => liveTitle({ ...loss, TETHER_FRAME_MODE: 'suite' }))
    assert.throws(() => liveTitle({ ...android, TETHER_TEST_FLEET_WARM: '1' }))
    assert.throws(() => liveTitle({ ...pair, TETHER_LIVE_FRAME: 'android' }))
})

test('keyboard reports cannot pass with another platform, a basic frame or a skipped handoff', () => {
    const env = { TETHER_LIVE_FRAME: 'ios', TETHER_FRAME_MODE: 'frame',
        TETHER_TEST_FLEET_KEYBOARD: '1', TETHER_TEST_FLEET_INPUT: '1', TETHER_TEST_FLEET_RACE: '1' }
    assert.match(liveTitle(env), /ios.*keyboard readback after owner handoff/)
    const browser = { ...env, TETHER_TEST_FLEET_BROWSER_WIRE: '1', TETHER_TEST_FLEET_WIRE: '1' }
    assert.match(liveTitle(browser), /after owner handoff and Web Remote resume$/)
    for (const flag of ['TETHER_TEST_FLEET_WIRE', 'TETHER_TEST_FLEET_KEYBOARD', 'TETHER_TEST_FLEET_INPUT']) {
        assert.throws(() => liveTitle({ ...browser, [flag]: '0' }))
    }
    assert.throws(() => liveTitle({ ...browser, TETHER_TEST_FLEET_HTTPS: '1' }))
    assert.notEqual(liveTitle(env), liveTitle({ ...env, TETHER_LIVE_FRAME: 'android' }))
    assert.notEqual(liveTitle(env), liveTitle({ ...env, TETHER_TEST_FLEET_RACE: '0' }))
    assert.notEqual(liveTitle(env), liveTitle({ ...env, TETHER_TEST_FLEET_KEYBOARD: '0' }))
    assert.throws(() => liveTitle({ ...env, TETHER_FRAME_MODE: 'suite' }))
    assert.throws(() => liveTitle({ ...env, TETHER_TEST_FLEET_INPUT: '0' }))
    assert.throws(() => liveTitle({ ...env, TETHER_HANDOFF_SAMPLES: '3' }))
})

test('private JUnit reports require exactly one success for the requested drill', t => {
    const root = mkdtempSync(join(tmpdir(), 'live-report-'))
    t.after(() => rmSync(root, { recursive: true, force: true }))
    const file = join(root, 'report.xml')
    const single = 'live device sends a passing result for a reviewed Swift import on a private iPhone'
    writeFileSync(file, `<testsuite><testcase name="${single}"/></testsuite>`)
    assert.throws(() => verifyLiveReport(imported, file), /Expected one completed/)
    for (const [env, other] of [[pair, loss], [loss, pair], [imported, pair], [pair, imported]]) {
        const result = child => `<testcase name="${liveTitle(env)}">${child}</testcase>`
        const write = cases => writeFileSync(file, `<testsuite>${cases}</testsuite>`)
        write(result(''))
        verifyLiveReport(env, file)
        assert.throws(() => verifyLiveReport(other, file), /Expected one completed/)
        for (const invalid of ['', '<skipped/>', '<failure/>', '<error/>']) {
            if (invalid) {
                write(result(invalid))
                assert.throws(() => verifyLiveReport(env, file), /Expected one completed/)
            }
            write(result('') + result(invalid))
            assert.throws(() => verifyLiveReport(env, file), /Expected one completed/)
        }
    }
})

test('a sustained run has its own title and refuses a mix with another drill', () => {
    const env = { TETHER_LIVE_FRAME: 'android', TETHER_FRAME_MODE: 'frame', TETHER_SUSTAINED_SECONDS: '1800' }
    assert.equal(liveTitle(env), 'live device sends watch frames through sustained shared use and interruptions')
    assert.notEqual(liveTitle(env), liveTitle({ ...env, TETHER_SUSTAINED_SECONDS: undefined }))
    for (const changed of [{ TETHER_LIVE_FRAME: 'ios' }, { TETHER_FRAME_MODE: 'suite' }, { TETHER_TEST_FLEET_HTTPS: '1' },
        { TETHER_TEST_FLEET_KEYBOARD: '1' }, { TETHER_HANDOFF_SAMPLES: '3' }]) {
        assert.throws(() => liveTitle({ ...env, ...changed }))
    }
})
