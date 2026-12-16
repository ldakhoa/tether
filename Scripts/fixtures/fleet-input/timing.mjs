import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

export function prepare(directory, platform, name, env = process.env, run = execFileSync) {
    assert.equal(env.TETHER_ISOLATED_TEST_DEVICES, '1')
    assert.equal(env.TETHER_SIM_HELD, '1')
    assert.equal(env.TETHER_FRAME_MODE, 'frame')
    assert.match(name, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
    const command = (tool, ...args) => run(tool, args, { encoding: 'utf8', timeout: 30000 })
    command('bash', 'Scripts/fixtures/fleet-input/build.sh', platform, directory)
    const decode = input => run(join(directory, 'color'), [], { input, encoding: 'utf8', timeout: 2000 }).trim()
    if (platform === 'android') {
        const serial = env.TETHER_EMULATOR_SERIAL
        assert.match(serial, /^emulator-\d+$/)
        assert.equal(env.TETHER_EMULATOR_AVD, name)
        assert.match(env.TETHER_EMULATOR_PID, /^[1-9]\d*$/)
        const adb = (...args) => command(join(env.ANDROID_HOME, 'platform-tools/adb'), '-s', serial, ...args)
        const verify = () => assert.equal(adb('emu', 'avd', 'name').split(/\r?\n/)[0], name)
        verify()
        assert.match(adb('install', join(directory, 'Pulse.apk')), /Success/)
        verify()
        assert.match(adb('shell', 'am', 'start', '-W', '-n', 'dev.tether.pulse/.Pulse',
            ...(env.TETHER_TEST_FLEET_KEYBOARD === '1' ? ['--ez', 'keyboard', 'true'] : [])), /Status: ok/)
        // Only inspect our synthetic app's click count after a failed trial.
        // Keep device logs out of test output and never replay a tap.
        decode.clicks = () => {
            verify()
            const pid = adb('shell', 'pidof', 'dev.tether.pulse').trim()
            assert.match(pid, /^[1-9]\d*$/)
            return adb('logcat', '-d', '--pid=' + pid, '-v', 'raw', '-s', 'TetherPulse:I')
                .split(/\r?\n/).filter(line => line === 'click').length
        }
    } else {
        assert.equal(platform, 'ios')
        const id = env.TETHER_SIM_UDIDS
        assert.match(id, /^[a-f0-9-]{36}$/i)
        const { devices } = JSON.parse(command('xcrun', 'simctl', 'list', 'devices', 'booted', '-j'))
        assert.deepEqual(Object.values(devices).flat().filter(d => d.name === name).map(d => d.udid), [id])
        command('xcrun', 'simctl', 'install', id, join(directory, 'Pulse.app'))
        command('xcrun', 'simctl', 'launch', id, 'dev.tether.pulse',
            ...(env.TETHER_TEST_FLEET_KEYBOARD === '1' ? ['--check-keyboard'] : []))
    }
    return decode
}

// Retain only the first matching arrival time, even if the MCP reply comes later.
export function probe(decode, now = () => performance.now(), sleep = delay) {
    let expected = 'blue'
    let arrived, failure
    function receive(data) {
        if (arrived !== undefined || failure) return
        const timestamp = now()
        try {
            assert.ok(data.byteLength <= 1024 * 1024)
            if (decode(Buffer.from(data)) === expected) arrived = timestamp
        } catch {
            failure = new Error('Invalid Watch image')
        }
    }
    async function wait(check, start) {
        for (;;) {
            check()
            if (failure) throw failure
            if ((arrived ?? now()) - start >= 10000) throw new Error('Missing ' + expected + ' Watch frame')
            if (arrived !== undefined) return arrived - start
            await sleep(20)
        }
    }
    async function measure(check, tap, count = 10) {
        assert.ok(count === 10 || count === 100, 'expected 10 or 100 tap samples')
        await wait(check, now())
        const samples = []
        for (let index = 0; index < count; index++) {
            // Sweep a deterministic permutation of gaps around 350 ms to
            // reduce phase locking with periodic Watch snapshots.
            await sleep(count === 10 ? 350 : 251 + 2 * ((index * 37) % 100))
            check()
            expected = index % 2 ? 'blue' : 'red'
            arrived = undefined
            const start = now()
            await tap()
            try {
                samples.push(+(await wait(check, start)).toFixed(2))
            } catch (cause) {
                let clicks
                try { clicks = decode.clicks?.() } catch { /* no device diagnostics available */ }
                const measured = clicks === undefined ? '' : ', app reported ' + clicks + ' clicks'
                throw new Error(cause.message + ' after tap ' + (index + 1) + measured, { cause })
            }
        }
        return samples
    }
    return { receive, measure }
}
