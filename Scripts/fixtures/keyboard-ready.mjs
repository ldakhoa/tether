// A newly booted iPhone simulator can take tens of seconds to answer simctl. Probe
// the guest before starting the live tests. Never retry an edit or reset a test timer.
import { execFileSync } from 'node:child_process'
import { realpathSync } from 'node:fs'
import { cpus } from 'node:os'
import { setTimeout as sleep } from 'node:timers/promises'
import { pathToFileURL } from 'node:url'
import { readSimulatorInventory, simulatorSet } from './fleet-simulator.mjs'

const hostBudget = 20 * 60_000
const sampleInterval = 5000
const requiredSamples = 5
const finalCheckMs = requiredSamples * sampleInterval

export async function waitForKeyboardGuest(name, env, {
    run = execFileSync, now = () => performance.now(), wait = sleep, sample = cpuSample,
    settleBeforeProbes = false, local = false,
} = {}) {
    const id = env.TETHER_SIM_UDID
    const hosted = env.GITHUB_ACTIONS === 'true' && env.RUNNER_ENVIRONMENT === 'github-hosted'
    if ((local ? hosted || settleBeforeProbes : !hosted) ||
        env.TETHER_ISOLATED_TEST_DEVICES !== '1' || env.TETHER_SIM_KEYBOARD_TESTS !== '1' ||
        env.TETHER_HEAVY_HELD !== '1' || env.TETHER_SIM_HELD !== '1' || !id || env.TETHER_SIM_UDIDS !== id) {
        throw new Error('Expected one disposable keyboard simulator under both locks in the selected runner environment')
    }
    // On a staged build the Mac can still be busy after bootstatus. Wait without
    // querying the simulator and reserve five fresh intervals for the final check.
    let hostRemaining = hostBudget
    if (settleBeforeProbes) {
        const before = now()
        await waitForKeyboardHost(sample, now, wait, hostBudget - finalCheckMs)
        const elapsed = now() - before
        hostRemaining -= elapsed
        if (hostRemaining <= finalCheckMs) throw new Error('No spare CPU for the keyboard simulator')
        console.log(`The Mac had spare CPU after ${Math.round(elapsed)} ms. Starting the guest probes.`)
    }
    const start = now()
    const remaining = () => Math.ceil(420_000 - (now() - start))
    const bounded = (command, args, options) => {
        const timeout = Math.min(options.timeout, remaining())
        if (timeout <= 0) throw new Error('Keyboard simulator readiness timed out')
        return run(command, args, { ...options, timeout })
    }
    let set
    function verify(command) {
        const inventory = readSimulatorInventory(command, true, now)
        const current = simulatorSet(inventory, { id, name, firstBoot: false })
        set ??= current
        if (set !== current) throw new Error('Keyboard simulator set changed')
    }
    let quick = 0
    let retriedInventory = false
    while (remaining() > 0) {
        try {
            verify(bounded)
        } catch (error) {
            // A cold CoreSimulator can stall before the guest responds. Discard
            // partial output and require a new listing of the same device set.
            if (error.code !== 'ETIMEDOUT') throw error
            const left = remaining()
            console.log(`Inventory timeout after ${Math.round(now() - start)} ms of guest checks and ${quick} quick probes.`)
            if (retriedInventory) throw error
            if (left <= 0) break
            retriedInventory = true
            quick = 0
            console.log('Keyboard simulator inventory timed out. Waiting for one fresh listing.')
            await wait(Math.min(4000, left))
            continue
        }
        if (remaining() <= 0) break
        const began = now()
        try {
            // A fast launchctl reply does not mean the guest can answer a
            // preference request. Exercise defaults without changing a setting.
            bounded('/usr/bin/xcrun', ['simctl', 'spawn', id, 'defaults', 'domains'],
                { timeout: 15_000, killSignal: 'SIGKILL', stdio: 'ignore' })
            quick = now() - began < 1000 ? quick + 1 : 0
        } catch (error) {
            if (error.code !== 'ETIMEDOUT') throw new Error('Cannot check keyboard simulator responsiveness')
            quick = 0
        }
        if (remaining() <= 0) break
        if (quick === 3) {
            const guestMs = Math.round(now() - start)
            if (local) {
                verify(bounded)
                if (remaining() <= 0) break
                return { guestMs }
            }
            const hostMs = await waitForKeyboardHost(sample, now, wait, hostRemaining)
            verify(run)
            return { guestMs, hostMs }
        }
        await wait(Math.min(4000, remaining()))
    }
    throw new Error('Keyboard simulator readiness timed out')
}

// A booted guest can answer defaults while first-boot work still consumes the VM.
// Observe host CPU only. Do not send input, change a simulator or restart a test.
function cpuSample() {
    const slots = cpus()
    let idle = 0, total = 0
    for (const { times } of slots) {
        idle += times.idle
        total += times.idle + times.user + times.sys + times.nice + times.irq
    }
    return { count: slots.length, idle, total }
}

export function spareCores(before, after) {
    const idle = after.idle - before.idle
    const total = after.total - before.total
    if (!after.count || after.count !== before.count) return 0
    return total > 0 && idle >= 0 && idle <= total ? idle * after.count / total : 0
}

export async function waitForKeyboardHost(
    sample = cpuSample, now = () => performance.now(), wait = sleep, budget = hostBudget,
) {
    const start = now()
    const deadline = start + budget
    let previous = sample()
    let ready = 0
    while (true) {
        // A fractional remainder can round down in the timer. Never count a
        // shortened interval as the last sample.
        if (deadline - now() < sampleInterval) break
        await wait(sampleInterval)
        const current = sample()
        const end = now()
        if (end >= deadline) break
        ready = spareCores(previous, current) >= 1 ? ready + 1 : 0
        if (ready === requiredSamples) return Math.round(end - start)
        previous = current
    }
    throw new Error('No spare CPU for the keyboard simulator')
}

if (import.meta.main ?? (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href)) {
    const local = process.argv[3] === 'local'
    const { guestMs, hostMs } = await waitForKeyboardGuest(process.argv[2], process.env, { local })
    console.log(`Keyboard simulator answered three consecutive probes in under a second each after ${guestMs} ms.`)
    if (!local) console.log(`The Mac had one spare CPU across five consecutive samples after another ${hostMs} ms.`)
}
