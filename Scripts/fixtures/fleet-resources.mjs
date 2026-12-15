// Darwin ps reports cumulative process CPU time, rounded to centiseconds,
// and resident memory in KiB. Capture only verified harness-owned PIDs.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { setTimeout as delay } from 'node:timers/promises'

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

export async function sampleWindow(processes, check = () => {}) {
    assert.equal(process.platform, 'darwin')
    const pids = Object.values(processes).map(child => child.pid).join(',')
    const samples = []
    for (let index = 0; index <= 10; index++) {
        if (index) await delay(1000)
        check()
        const table = execFileSync('/bin/ps', ['-p', pids, '-o', 'pid=,ppid=,time=,rss='], {
            encoding: 'utf8', timeout: 2000, env: { LC_ALL: 'C' },
        })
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
