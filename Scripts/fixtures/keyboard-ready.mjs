// A newly booted hosted iPhone can take tens of seconds to answer simctl. Probe
// the guest before starting the live tests. Never retry an edit or reset a test timer.
import { execFileSync } from 'node:child_process'
import { cpus, loadavg } from 'node:os'
import { setTimeout as sleep } from 'node:timers/promises'
import { readSimulatorInventory, simulatorSet } from './fleet-simulator.mjs'

function cpu() {
    let idle = 0
    let total = 0
    const cores = cpus()
    for (const { times } of cores) {
        idle += times.idle
        total += times.idle + times.user + times.sys + times.nice + times.irq
    }
    return { idle, total, count: cores.length }
}

export async function waitForKeyboardGuest(name, env, run = execFileSync, now = () => performance.now(), wait = sleep, sample = cpu) {
    const id = env.TETHER_SIM_UDID
    if (env.GITHUB_ACTIONS !== 'true' || env.RUNNER_ENVIRONMENT !== 'github-hosted' ||
        env.TETHER_ISOLATED_TEST_DEVICES !== '1' || env.TETHER_SIM_KEYBOARD_TESTS !== '1' ||
        env.TETHER_HEAVY_HELD !== '1' || env.TETHER_SIM_HELD !== '1' || !id || env.TETHER_SIM_UDIDS !== id) {
        throw new Error('Expected one disposable keyboard simulator under both locks on a hosted runner')
    }
    const start = now()
    const remaining = () => Math.ceil(1_200_000 - (now() - start))
    const bounded = (command, args, options) => {
        const timeout = Math.min(options.timeout, remaining())
        if (timeout <= 0) throw new Error('Keyboard simulator readiness timed out')
        return run(command, args, { ...options, timeout })
    }
    let set
    let quick = 0
    let before = sample()
    while (remaining() > 0) {
        const inventory = readSimulatorInventory(bounded, true, now)
        const current = simulatorSet(inventory, { id, name, firstBoot: false })
        set ??= current
        if (set !== current) throw new Error('Keyboard simulator set changed')
        const began = now()
        let latency
        try {
            bounded('/usr/bin/xcrun', ['simctl', 'spawn', id, 'launchctl', 'list'],
                { timeout: 15_000, killSignal: 'SIGKILL', stdio: 'ignore' })
            latency = now() - began
        } catch (error) {
            if (error.code !== 'ETIMEDOUT') throw new Error('Cannot check keyboard simulator responsiveness')
            latency = Infinity
        }
        const after = sample()
        const idles = (after.idle - before.idle) * after.count / (after.total - before.total)
        before = after
        quick = latency < 1000 && idles >= 1 ? quick + 1 : 0
        if (import.meta.main) console.log(`Keyboard guest after ${Math.round(now() - start)} ms: ${Math.round(latency)} ms, ${idles.toFixed(2)} of ${after.count} cores idle, ${quick}/3. Host load ${loadavg()[0].toFixed(1)}.`)
        if (remaining() <= 0) break
        if (quick === 3) return Math.round(now() - start)
        await wait(Math.min(4000, remaining()))
    }
    throw new Error('Keyboard simulator readiness timed out')
}

if (import.meta.main) {
    const elapsed = await waitForKeyboardGuest(process.argv[2], process.env)
    console.log(`Keyboard simulator answered three consecutive probes in under a second each after ${elapsed} ms.`)
}
