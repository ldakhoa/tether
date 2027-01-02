import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'

// The Node test and its post-run JUnit check must agree on the exact drill.
export function liveTitle(env) {
    const platform = env.TETHER_LIVE_FRAME
    const mode = env.TETHER_FRAME_MODE
    const warm = env.TETHER_TEST_FLEET_WARM === '1'
    const loss = env.TETHER_TEST_PRIVATE_COMMAND_LOSS === '1'
    assert.ok(['ios', 'android'].includes(platform))
    assert.ok(['frame', 'suite', 'private-suite', 'import-suite'].includes(mode))
    if (warm) assert.ok(platform === 'android' && mode === 'suite' && env.TETHER_TEST_FLEET_WORKER === '1')
    if (loss) assert.equal(mode, 'private-suite')
    const browser = env.TETHER_TEST_FLEET_BROWSER_WIRE === '1'
    if (browser) {
        assert.equal(env.TETHER_TEST_FLEET_KEYBOARD, '1')
        assert.equal(env.TETHER_TEST_FLEET_WIRE, '1')
        assert.notEqual(env.TETHER_TEST_FLEET_HTTPS, '1')
    }
    if (env.TETHER_SUSTAINED_SECONDS !== undefined) {
        assert.equal(mode, 'frame')
        assert.equal(platform, 'android')
        for (const flag of ['TETHER_TEST_FLEET_KEYBOARD', 'TETHER_TEST_FLEET_INPUT', 'TETHER_TEST_FLEET_HTTPS']) {
            assert.notEqual(env[flag], '1', flag)
        }
        assert.equal(env.TETHER_HANDOFF_SAMPLES, undefined)
        return 'live device sends watch frames through sustained shared use and interruptions'
    }
    if (env.TETHER_TEST_FLEET_KEYBOARD === '1') {
        assert.equal(mode, 'frame')
        assert.equal(env.TETHER_TEST_FLEET_INPUT, '1')
        assert.equal(env.TETHER_HANDOFF_SAMPLES, undefined)
        const race = env.TETHER_TEST_FLEET_RACE === '1' ? ' after owner handoff' : ''
        return `live device sends verified ${platform} tap frames and keyboard readback${race}${browser ? ' and Web Remote resume' : ''}`
    }
    if (mode === 'import-suite') {
        assert.equal(platform, 'ios')
        return 'live device sends passing results for two reviewed Swift methods on separate private iPhones'
    }
    if (mode === 'private-suite') {
        assert.equal(platform, 'ios')
        return loss ? 'live device sends a watch frame before private iOS daemon loss'
            : 'live device sends a watch frame across two private iOS leases'
    }
    if (mode === 'frame') return 'live device sends its first watch frame through the hub'
    return `live device sends a watch frame during a ${warm ? 'warm' : 'cold'} external suite`
}

export function verifyLiveReport(env, file) {
    const title = liveTitle(env)
    const match = `//testcase[@name='${title}']`
    const query = `count(${match}) = 1 and count(${match}[not(skipped or failure or error)]) = 1`
    const result = execFileSync('xmllint', ['--nonet', '--xpath', query, file], { encoding: 'utf8' })
    assert.equal(result.trim(), 'true', 'Expected one completed live frame test for ' + title)
}
