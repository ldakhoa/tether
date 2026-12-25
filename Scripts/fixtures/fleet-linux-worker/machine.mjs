// What this check reads of the machine: what a device costs, and the logs to look at afterwards.
import { existsSync, readdirSync, readFileSync, statSync, mkdirSync, writeFileSync } from 'node:fs'
import { join, relative } from 'node:path'
import { capture, LINUX } from './fleet.mjs'

/// What the running devices take, for the numbers in the guide.
export async function measure(fleet) {
    const parts = [`starts took ${(fleet.starts ?? []).join(', ') || '?'} s`]
    const sudo = LINUX && fleet.account ? ['sudo', '-n'] : []
    for (const { slot } of (await fleet.status()).slots) {
        const { device } = await fleet.record(slot)
        const emulator = device && await fleet.emulator(device)
        if (!emulator) continue
        let memory = `${emulator.memoryMb} MB resident`
        if (LINUX) {
            const { stdout } = await capture([...sudo, 'cat', `/proc/${emulator.pid}/smaps_rollup`])
            const pss = /^Pss:\s+(\d+) kB/m.exec(stdout)?.[1]
            if (pss) memory = `${Math.round(pss / 1024)} MB of memory`
        }
        const disk = await capture([...sudo, 'du', '-sk', join(fleet.state, `slots/${slot}/daemon/FleetWorld`)])
        parts.push(`slot ${slot}: ${memory}, ${Math.round(parseInt(disk.stdout) / 1024)} MB on disk`)
    }
    if (LINUX) {
        const info = readFileSync('/proc/meminfo', 'utf8')
        const mb = name => Math.round(new RegExp(`^${name}:\\s+(\\d+)`, 'm').exec(info)[1] / 1024)
        parts.push(`machine: ${mb('MemAvailable')} of ${mb('MemTotal')} MB free`)
    }
    return parts.join('\n')
}

const LOGS = /\.(log|err|out|json|xml|md|txt|ini|png)$|^(current|previous)\./

/// Copies the logs of the hub, the workers, the emulators and the units into the run's own
/// folder. Called when a step fails, because a released device takes its logs with it.
export async function collect(fleet, name) {
    const folder = join(fleet.logs, name)
    mkdirSync(folder, { recursive: true, mode: 0o700 })
    const sudo = LINUX && fleet.account ? ['sudo', '-n'] : []
    const save = async (file, command, options) => {
        const { text } = await capture(command, { seconds: 30, ...options })
        if (text.trim()) writeFileSync(join(folder, file), text.slice(-2_000_000))
    }
    const { stdout } = await capture([...sudo, 'find', join(fleet.state, 'slots'), '-type', 'f', '-size', '-20480k',
        '(', '-name', 'current.*', '-o', '-name', 'previous.*', '-o', '-name', 'slot.json', '-o', '-path', '*/FleetWorld/logs/*', ')'])
    for (const path of stdout.trim().split('\n').filter(Boolean)) {
        await save(relative(fleet.state, path).replaceAll('/', '_').replace(/(\.\w+)?$/, end => end || '.txt'), [...sudo, 'cat', path])
    }
    await save('status.txt', [fleet.programs.fleet, 'worker', 'status', fleet.file], { env: fleet.workerEnv })
    await save('processes.txt', ['ps', '-axww', '-o', 'pid=,ppid=,user=,rss=,etime=,args='])
    await save('disk.txt', ['df', '-h'])
    if (!LINUX) return
    await save('memory.txt', ['cat', '/proc/meminfo', '/proc/pressure/memory', '/proc/loadavg'])
    await save('kernel.txt', ['sudo', '-n', 'dmesg', '--ctime', '--level', 'err,warn'])
    for (const unit of ['tether-hub', 'tether-workers', 'tether-fleet-workers']) {
        await save(`${unit}.journal.txt`, ['sudo', '-n', 'journalctl', '--no-pager', '-o', 'short-iso', '-n', '5000', '-u', unit])
        await save(`${unit}.user-journal.txt`, ['sudo', '-n', 'journalctl', '--no-pager', '-o', 'short-iso', '-n', '5000', `_SYSTEMD_USER_UNIT=${unit}.service`])
    }
}

/// Copies the logs to the folder that is uploaded, without anything that is secret.
export function publish(from, to, scrubber) {
    mkdirSync(to, { recursive: true })
    for (const entry of readdirSync(from)) {
        const [source, target] = [join(from, entry), join(to, scrubber.clean(entry))]
        if (statSync(source).isDirectory()) publish(source, target, scrubber)
        else if (entry.endsWith('.png')) writeFileSync(target, readFileSync(source))
        else if (LOGS.test(entry)) writeFileSync(target, scrubber.clean(readFileSync(source, 'utf8')))
    }
}

export function needFile(name) {
    const path = process.env[name]
    if (!path || !existsSync(path)) throw new Error(`${name} does not name a file. Start this check with run.sh.`)
    return path
}
