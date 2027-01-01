import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { postBootInventoryBudget } from '../fleet-simulator.mjs'

// Cold hosted runtimes can take longer to acknowledge installation than
// to boot. Keep preparation separate from the actual Watch input deadline.
export const iosPreparationBudget = 330_000
// A busy hosted Mac has spent more than 30 s compiling the fixtures with
// no output. The build may use up to two minutes of the preparation budget;
// every command sent to the device keeps its own shorter limit.
export const fixtureBuildLimit = 120_000

export function prepare(directory, platform, name, env = process.env, run = execFileSync, now = () => performance.now()) {
    assert.equal(env.TETHER_ISOLATED_TEST_DEVICES, '1')
    assert.equal(env.TETHER_SIM_HELD, '1')
    assert.equal(env.TETHER_FRAME_MODE, 'frame')
    assert.match(name, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
    const deadline = now() + iosPreparationBudget
    const command = (tool, ...args) => run(tool, args, { encoding: 'utf8', timeout: 30000 })
    const buildTime = Math.min(fixtureBuildLimit, Math.floor(deadline - now()))
    if (buildTime <= 0) throw new Error('Pulse fixture build deadline')
    run('bash', ['Scripts/fixtures/fleet-input/build.sh', platform, directory], { encoding: 'utf8', timeout: buildTime })
    const decode = input => run(join(directory, 'color'), [], { input, encoding: 'utf8', timeout: 2000 }).trim()
    if (platform === 'android') {
        const serial = env.TETHER_EMULATOR_SERIAL
        assert.match(serial, /^emulator-\d+$/)
        assert.equal(env.TETHER_EMULATOR_AVD, name)
        assert.match(env.TETHER_EMULATOR_PID, /^[1-9]\d*$/)
        const tool = join(env.ANDROID_HOME, 'platform-tools/adb')
        // The console port may be reassigned. A mutation must use the
        // original adb transport even if a new guest takes the same serial.
        const rows = command(tool, 'devices', '-l').split(/\r?\n/)
            .map(line => line.trim().split(/\s+/)).filter(row => row[0] === serial)
        assert.ok(rows.length === 1 && rows[0][1] === 'device', 'missing or ambiguous test emulator')
        const ids = rows[0].filter(field => field.startsWith('transport_id:'))
        assert.ok(ids.length === 1 && /^transport_id:[1-9]\d*$/.test(ids[0]), 'invalid adb transport')
        const transport = ids[0].split(':')[1]
        const adb = (...args) => command(tool, '-t', transport, ...args)
        const verify = () => {
            const current = command(tool, '-s', serial, 'emu', 'avd', 'name').split(/\r?\n/)[0]
            assert.ok(current === name && adb('get-serialno').trim() === serial, 'test emulator changed')
        }
        verify()
        assert.match(adb('install', join(directory, 'Pulse.apk')), /Success/)
        verify()
        if (env.TETHER_TEST_FLEET_KEYBOARD === '1') {
            // This fresh, throwaway AVD tests the software keyboard. As in
            // AndroidFrameworkFieldTests, exclude Gboard's first-use stylus lesson.
            const setting = 'stylus_handwriting_enabled'
            adb('shell', 'settings', 'put', 'secure', setting, '0')
            verify()
            assert.equal(adb('shell', 'settings', 'get', 'secure', setting).trim(), '0',
                'Android did not confirm the keyboard fixture setting')
            verify()
        }
        assert.match(adb('shell', 'am', 'start', '-W', '-n', 'dev.tether.pulse/.Pulse',
            ...(env.TETHER_TEST_FLEET_KEYBOARD === '1' ? ['--ez', 'keyboard', 'true'] : [])), /Status: ok/)
        // Only fixed events from this fixture's current process can leave
        // the guest. Never include key codes, typed text or real log lines.
        const events = () => {
            verify()
            const pid = adb('shell', 'pidof', 'dev.tether.pulse').trim()
            assert.match(pid, /^[1-9]\d*$/)
            return adb('logcat', '-d', '--pid=' + pid, '-v', 'raw', '-s', 'TetherPulse:I')
                .split(/\r?\n/).filter(line =>
                    /^(?:create|click|editor|preIme|focus|blur|updated|empty|key|elsewhere|front|back)$/.test(line))
        }
        decode.clicks = () => events().filter(line => line === 'click').length
        decode.keyboardEvents = () => events().filter(line => line !== 'click').slice(-40)
    } else {
        assert.equal(platform, 'ios')
        const id = env.TETHER_SIM_UDIDS
        assert.match(id, /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i)
        function sim(stage, limit, ...args) {
            const start = now()
            const timeout = Math.min(limit, Math.floor(deadline - start))
            function failure(reason) {
                let message = 'Pulse iOS ' + stage + ' ' + reason
                if (stage === 'list') {
                    const phase = inventory.checks === 0 ? 'before install'
                        : inventory.checks === 1 ? 'before launch' : 'during readiness'
                    message += ` ${phase} (${Math.round(now() - start)} ms of ${Math.max(0, timeout)} ms)`
                }
                return new Error(message)
            }
            if (timeout <= 0) throw failure('deadline')
            let result
            try {
                result = run('xcrun', ['simctl', stage, ...args], {
                    encoding: 'utf8', stdio: 'pipe', timeout, killSignal: 'SIGKILL',
                })
            } catch (error) {
                const reason = error.code === 'ETIMEDOUT' ? 'timeout' : 'failed'
                throw failure(reason)
            }
            if (now() - start >= timeout) throw failure('deadline')
            return result
        }
        // A fresh listing can also stall after install. Check the exact
        // guest before each command, sharing the original setup deadline.
        const inventory = decode.inventory = { checks: 0, maxMs: 0 }
        function verify() {
            const start = now()
            const listing = sim('list', postBootInventoryBudget, 'devices', 'booted', '-j')
            try {
                const { devices } = JSON.parse(listing)
                const targets = Object.values(devices).flat().filter(d => d.name === name || d.udid === id)
                assert.equal(targets.length, 1)
                const [target] = targets
                assert.ok(target.name === name && target.udid === id && target.state === 'Booted')
            } catch {
                throw new Error('Pulse iOS identity unconfirmed')
            }
            const elapsed = Math.round(now() - start)
            inventory.checks++
            inventory.maxMs = Math.max(inventory.maxMs, elapsed)
            return elapsed
        }
        inventory.beforeInstallMs = verify()
        sim('install', 120_000, id, join(directory, 'Pulse.app'))
        inventory.beforeLaunchMs = verify()
        sim('launch', 180_000, id, 'dev.tether.pulse',
            ...(env.TETHER_TEST_FLEET_KEYBOARD === '1' ? ['--check-keyboard'] : []))
        if (env.TETHER_TEST_FLEET_KEYBOARD === '1') {
            // bootstatus and a successful launch can precede a responsive
            // preferences service. A first tree can run four guest commands.
            // Require two consecutive reads at a pace that fits four in 10 s.
            // Only read the pinned guest. Discard the names, keep durations.
            decode.preferenceTimes = []
            function measure(...args) {
                verify()
                const start = now()
                const result = sim('spawn', 120_000, id, ...args)
                const elapsed = now() - start
                assert.ok(result.trim(), 'Pulse iOS ' + (args[0] === 'defaults' ? 'preferences' : 'notification state') + ' unavailable')
                return elapsed
            }
            let ready = 0
            while (ready < 2) {
                const elapsed = measure('defaults', 'domains')
                decode.preferenceTimes.push(Math.round(elapsed))
                ready = elapsed < 2500 ? ready + 1 : 0
            }
            // A busy VM answered both reads quickly, then stalled during
            // the first tree. Sample both guest tools for at least 30 s
            // before taking the hold. Never enable AX or post a notification.
            decode.settle = async (sleep = delay) => {
                const start = now()
                const interval = 10_000
                let samples = 0, consecutive = 0, maxReadMs = 0, maxWakeMs = 0, maxPairMs = 0
                while (consecutive < 4) {
                    if (samples) {
                        const wake = now() + interval
                        if (wake >= deadline) throw new Error('Pulse iOS readiness deadline')
                        await sleep(interval)
                        const late = now() - wake
                        if (late >= 2500) consecutive = 0
                        maxWakeMs = Math.max(maxWakeMs, Math.round(late))
                    }
                    // Each read first checks the pinned device. A blocked
                    // inventory can consume an entire observation interval
                    // even when both guest commands then respond quickly.
                    const began = now()
                    const preferences = measure('defaults', 'domains')
                    const notification = measure('notifyutil', '-g', 'com.apple.accessibility.cache.ax')
                    const elapsed = now() - began
                    const slowest = Math.max(preferences, notification)
                    samples++
                    maxPairMs = Math.max(maxPairMs, Math.round(elapsed))
                    maxReadMs = Math.max(maxReadMs, Math.round(slowest))
                    consecutive = elapsed < interval && slowest < 2500 ? consecutive + 1 : 0
                }
                return { samples, maxPairMs, maxReadMs, maxWakeMs, elapsedMs: Math.round(now() - start) }
            }
        }
    }
    return decode
}

// Retain only the first matching arrival time, even if the MCP reply comes later.
export function probe(decode, now = () => performance.now(), sleep = delay) {
    // Count only the frames already decoded while waiting for this transition.
    // Never keep images or arbitrary decoder output in the failure report.
    const observation = (tap, expected) => ({ tap, expected, acknowledged: false, blue: 0, red: 0, other: 0 })
    let sample = observation(0, 'blue')
    let arrived, failure
    function receive(data) {
        if (arrived !== undefined || failure) return
        const timestamp = now()
        try {
            assert.ok(data.byteLength <= 1024 * 1024)
            const color = decode(Buffer.from(data))
            if (color === 'blue') sample.blue++
            else if (color === 'red') sample.red++
            else sample.other++
            if (color === sample.expected) arrived = timestamp
        } catch {
            failure = new Error('Invalid Watch image')
        }
    }
    async function wait(check, start) {
        for (;;) {
            check()
            if (failure) throw failure
            if ((arrived ?? now()) - start >= 10000) throw new Error('Missing ' + sample.expected + ' Watch frame')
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
            sample = observation(index + 1, index % 2 ? 'blue' : 'red')
            arrived = undefined
            const start = now()
            await tap()
            sample.acknowledged = true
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
    return { receive, measure, observation: () => ({ ...sample }), keyboardEvents: decode.keyboardEvents }
}
