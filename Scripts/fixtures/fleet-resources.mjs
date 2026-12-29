// Darwin ps reports cumulative process CPU time, rounded to centiseconds,
// and resident memory in KiB. Capture only verified harness-owned PIDs.
import assert from 'node:assert/strict'
import { cpus } from 'node:os'
import { execFile } from 'node:child_process'
import { setTimeout as delay } from 'node:timers/promises'
import { promisify } from 'node:util'

const execFileAsync = promisify(execFile)

// ps lists processes through the kernel's process table (sysctl). On a Mac that is booting
// simulators, and so creating and ending many processes at once, that call can wait inside the
// kernel for several seconds without using any CPU, whichever pids were asked for, and the wait
// grows with the load. Wait for it asynchronously, so the harness keeps serving the Watch
// socket and its children's pipes meanwhile, and give it a limit that only a host that has
// stopped answering reaches.
export const PS_TIMEOUT_MS = 30000

async function readTable(pids) {
    assert.equal(process.platform, 'darwin', 'Darwin ps is required to read the process table')
    const { stdout } = await execFileAsync('/bin/ps', ['-p', pids, '-o', 'pid=,ppid=,time=,rss='], {
        encoding: 'utf8', timeout: PS_TIMEOUT_MS, env: { LC_ALL: 'C' },
    })
    return stdout
}

export function readProcesses(table, processes) {
    const byPid = new Map()
    const parents = new Map()
    for (const row of table.trim().split('\n')) {
        const match = /^\s*(\d+)\s+(\d+)\s+(\d+):(\d{2})\.(\d{2})\s+(\d+)\s*$/.exec(row)
        assert.ok(match && Number(match[4]) < 60, 'unexpected Darwin ps output')
        const [, pid, parent, minutes, seconds, fraction, rss] = match.map(Number)
        assert.ok(!byPid.has(pid) && rss > 0, 'duplicate or empty process sample')
        parents.set(pid, parent)
        byPid.set(pid, { cpuMs: minutes * 60000 + seconds * 1000 + fraction * 10, rssKiB: rss })
    }
    return Object.fromEntries(Object.entries(processes).map(([name, child]) => {
        assert.ok(byPid.has(child.pid), name + ' missing')
        if (child.expectedParent !== undefined) {
            assert.equal(parents.get(child.pid), child.expectedParent, name + ' no longer belongs to this daemon')
        } else {
            assert.ok(child.exitCode === null && child.signalCode === null, name + ' exited')
        }
        return [name, byPid.get(child.pid)]
    }))
}

export async function sampleWindow(processes, check = () => {}, { read = readTable, interval = 1000 } = {}) {
    const pids = Object.values(processes).map(child => child.pid).join(',')
    const samples = []
    for (let index = 0; index <= 10; index++) {
        if (index) await delay(interval)
        check()
        const table = await read(pids)
        samples.push({ at: performance.now(), ...readProcesses(table, processes) })
    }
    const first = samples[0]
    const last = samples.at(-1)
    const elapsedMs = Math.round(last.at - first.at)
    const result = { elapsedMs }
    for (const name of Object.keys(processes)) {
        const cpuMs = last[name].cpuMs - first[name].cpuMs
        assert.ok(cpuMs >= 0)
        const rssKiB = samples.map(row => row[name].rssKiB)
        result[name] = { cpuMs, rssKiB }
    }
    return result
}

// Context for slow hosted boots. The timer is in the Node harness, not the
// supervised CLI. CPU counters include every process on this runner.
export function monitorRunner({ now = () => performance.now(), read = cpus, schedule = setInterval } = {}) {
    const start = now()
    let previous = start
    let samples = 0
    let maxGapMs = 0
    let maxGapEndMs = 0
    let gapsOver5s = 0
    function counters() {
        try {
            const cores = read()
            if (!cores.length) return
            let active = 0, idle = 0
            for (const { times } of cores) {
                active += times.user + times.nice + times.sys + times.irq
                idle += times.idle
            }
            if ([active, idle].every(n => Number.isSafeInteger(n) && n >= 0)) {
                return { active, idle, cores: cores.length }
            }
        } catch {
            // Diagnostics must not replace the original suite failure.
        }
    }
    const initial = counters()
    function sample() {
        const at = now()
        const gap = at - previous
        previous = at
        if (gap > maxGapMs) {
            maxGapMs = gap
            maxGapEndMs = Math.round(at - start)
        }
        if (gap > 5000) gapsOver5s++
    }
    const timer = schedule(() => {
        samples++
        sample()
    }, 1000)
    timer.unref()
    return () => {
        clearInterval(timer)
        sample()
        const final = counters()
        const result = { elapsedMs: Math.round(previous - start), samples, maxGapMs: Math.round(maxGapMs), maxGapEndMs, gapsOver5s }
        if (initial && final && initial.cores === final.cores) {
            const busy = final.active - initial.active
            const idle = final.idle - initial.idle
            if (busy >= 0 && idle >= 0 && busy + idle > 0) {
                result.cores = initial.cores
                result.hostBusyPercent = Math.round(1000 * busy / (busy + idle)) / 10
            }
        }
        return result
    }
}
