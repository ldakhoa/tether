// The programs of a fleet as this check runs them: the hub, the supervisor of the workers and the
// command a customer uses, each with an environment and, for a system unit, an account of its own.
import { spawn } from 'node:child_process'
import assert from 'node:assert/strict'
import { closeSync, mkdirSync, openSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { final, until } from './steps.mjs'

export const APP = 'com.example.lakeside'
export const LINUX = process.platform === 'linux'
const SYSTEM_PATH = '/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin'

// An unlaunchable app can still be installed. Require a working package
// manager on this slot and keep the device's inventory out of the logs.
export async function checkPackages(fleet, { slot, device }, installed) {
    const serial = await fleet.serial(slot, device)
    const { status, stdout, stderr } = await fleet.adb(slot,
        ['-s', serial, 'shell', 'pm', 'list', 'packages'], { logOutput: false })
    assert.ok(status === 0 && !stderr?.trim(), 'could not list the packages')
    const packages = stdout.trimEnd().split(/\r?\n/)
    assert.ok(packages.every(line => /^package:\S+$/.test(line)) && packages.includes('package:android'),
        'missing Android system package or invalid package list')
    assert.equal(packages.includes(`package:${APP}`), installed, 'unexpected sample app installation')
}

/// Runs a program to its end and gives back what it said. Does not judge the exit status.
export function capture(command, { env, input, seconds = 300, cwd } = {}) {
    return new Promise(resolve => {
        const [program, ...args] = command
        const child = spawn(program, args, { env, cwd, stdio: [input === undefined ? 'ignore' : 'pipe', 'pipe', 'pipe'] })
        const done = { stdout: '', stderr: '' }
        const timer = setTimeout(() => {
            done.stderr += `\n(stopped after ${seconds} s)`
            child.kill('SIGKILL')
        }, seconds * 1000)
        child.stdout.setEncoding('utf8').on('data', data => { done.stdout += data })
        child.stderr.setEncoding('utf8').on('data', data => { done.stderr += data })
        child.stdin?.on('error', () => {}).end(input)
        const finish = (status, signal) => {
            clearTimeout(timer)
            child.stdout.destroy()
            child.stderr.destroy()
            resolve({ ...done, status, signal, text: done.stdout + done.stderr })
        }
        child.on('error', error => {
            done.stderr += error.message
            finish(null)
        })
        child.on('close', finish)
        // What a program leaves behind may keep its pipes open.
        child.on('exit', (code, signal) => setTimeout(finish, 2000, code, signal))
    })
}

export class Fleet {
    /// `folder` is private and holds everything of this run. `account` is the one that runs the
    /// workers, when it is not the caller's.
    constructor({ folder, programs, sdk, dex, scrubber, account, hubAccount, testNames }) {
        Object.assign(this, { folder, programs, sdk, scrubber, account, hubAccount })
        this.logs = join(folder, 'logs')
        this.home = account ? '/var/lib/tether-fleet' : folder
        this.file = join(this.home, 'workers.json')
        this.pool = join(this.home, 'pool')
        this.state = join(this.home, 'state')
        this.tokens = join(this.home, 'tokens')
        const common = { HOME: process.env.HOME, PATH: SYSTEM_PATH, LANG: 'C.UTF-8' }
        this.hubEnv = {
            ...common, ...this.#session(), XDG_STATE_HOME: join(folder, 'hub-state'),
            ...hubAccount && { HOME: '/var/lib/tether-hub', TETHER_HUB_STATE_DIR: '/var/lib/tether-hub' },
        }
        this.workerEnv = {
            ...common, ...this.#session(), ANDROID_HOME: sdk, TETHER_ANDROID_AGENT_DEX: dex,
            ...account && { HOME: '/var/lib/tether-fleet' },
            ...testNames && { TETHER_FLEET_TEST_NAMES: '1' },
        }
        this.clientEnv = {
            ...common,
            XDG_CONFIG_HOME: join(folder, 'client/config'), XDG_STATE_HOME: join(folder, 'client/state'),
        }
        for (const part of ['logs', 'client', 'client/config', 'client/state', 'hub-state']) {
            mkdirSync(join(folder, part), { recursive: true, mode: 0o700 })
        }
    }

    #session() {
        return LINUX && !this.account && process.env.XDG_RUNTIME_DIR
            ? { XDG_RUNTIME_DIR: process.env.XDG_RUNTIME_DIR } : {}
    }

    /// `status` is the exit status the step expects, null for any.
    async run(command, { status = 0, account, env, logOutput = true, ...options } = {}) {
        const words = account
            ? ['sudo', '-n', '-u', account, 'env', '-i', ...Object.entries(env ?? {}).map(([k, v]) => `${k}=${v}`), ...command]
            : command
        // An account of its own may not enter the caller's folder.
        const done = await capture(words, { env: account ? undefined : env, cwd: account ? '/' : undefined, ...options })
        const output = logOutput ? done.text : ''
        const shown = command.map(word => /^[\w@%+=:,./;-]+$/.test(word) ? word : `'${word}'`).join(' ')
        writeFileSync(join(this.logs, 'commands.log'), this.scrubber.clean(
            `${new Date().toISOString()} ${account ? `(${account}) ` : ''}$ ${shown}\n${output}exit ${done.status ?? done.signal}\n\n`), { flag: 'a' })
        if (status !== null && done.status !== status) {
            throw new Error(`${shown.slice(0, 200)}: exit ${done.status ?? done.signal}, expected ${status}\n${output.slice(-1500)}`)
        }
        return done
    }

    async json(done) {
        const { stdout } = await done
        return JSON.parse(stdout)
    }

    hub(args, options) {
        return this.run([this.programs.hub, ...args], { env: this.hubEnv, account: this.hubAccount, ...options })
    }

    worker(args, options) {
        return this.run([this.programs.fleet, ...args], { env: this.workerEnv, account: this.account, ...options })
    }

    client(args, { token = this.control, env, ...options } = {}) {
        return this.run([this.programs.fleet, ...args],
            // A flow that fails leaves its picture in the folder it ran in.
            { cwd: join(this.folder, 'client'), ...options, env: { ...this.clientEnv, TETHER_HUB_API_TOKEN: token, ...env } })
    }

    device(name, args, options) {
        return this.client(['device', ...args, '--name', name], options)
    }

    /// Waits until a held device answers with its screen. On a slow machine Android itself can stand
    /// still for a while, and a single request then fails.
    answers(name, options) {
        return until(`the device of ${name} to answer`, 120, () => this.device(name, ['elements'], options))
    }

    connect(name, { seconds = 1200, wait = 120, more = [], ...options } = {}) {
        return this.client(['device', 'connect', name, '--platform', 'android', '--capabilities', 'single_use',
            '--boot', '--wait', String(wait), '--lease-seconds', String(seconds),
            '--allow-screenshots', '--allow-installs', ...more], { seconds: wait + 180, ...options })
    }

    /// As root, on Linux.
    root(command, options) {
        return this.run(['sudo', '-n', ...command], options)
    }

    /// Reads a file of the account that runs the workers.
    async read(path) {
        return this.account ? (await this.root(['cat', path])).stdout : readFileSync(path, 'utf8')
    }

    async exists(path) {
        return (await this.run([...this.account ? ['sudo', '-n'] : [], 'test', '-e', path], { status: null })).status === 0
    }

    /// Writes a private file for the account that runs the workers.
    async write(path, text) {
        if (!this.account) return writeFileSync(path, text, { mode: 0o600 })
        await this.run(['sudo', '-n', '-u', this.account, 'sh', '-c', 'umask 077; cat > "$0"', path], { input: text, cwd: '/' })
    }

    // --- The hub ---

    /// Signs in as a member's browser does and makes the tokens a customer has: one that books
    /// devices and one that uploads builds and records runs.
    async signIn(email, password) {
        let cookie = ''
        const act = async body => {
            const reply = await fetch(`${this.origin}/api/account`, {
                method: 'POST', headers: { origin: this.origin, cookie, 'content-type': 'application/json' },
                body: JSON.stringify(body), signal: AbortSignal.timeout(30_000),
            })
            const value = await reply.json().catch(() => ({}))
            if (!reply.ok) throw new Error(`account ${body.action}: ${reply.status} ${value.error ?? ''}`)
            cookie = reply.headers.get('set-cookie')?.split(';')[0] ?? cookie
            return value
        }
        await act({ action: 'sign_in', email, password })
        this.createToken = async (name, use) => {
            const { token } = await act({ action: 'token', name, host: false, ...use })
            return this.scrubber.add(token)
        }
        this.control = await this.createToken('Device control', { write: false, devices: true })
        this.writer = await this.createToken('Builds', { write: true })
    }

    /// Adds one Mac or machine to the hub and gives back its token.
    async addHost(name) {
        const { stdout } = await this.hub(['host', 'add', name])
        const token = /^ {2}(thub_host_[\w-]{43})$/m.exec(stdout)?.[1]
        if (!token) throw new Error(`host add ${name} printed no token`)
        return this.scrubber.add(token)
    }

    /// The holds and waiting requests, by the name of their token or label.
    async holds() {
        return (await this.json(this.hub(['holds', '--json']))).holds
    }

    // --- The workers ---

    async setUp({ hub, slots, abi, drain = '1m' }) {
        await this.write(this.file, JSON.stringify({
            version: 1, hub, pool: this.pool, state: this.state, tokens: this.tokens,
            // On a Mac the program has to be named; on Linux it is the supervisor's own.
            ...!LINUX && { daemon: this.programs.fleet },
            limits: {
                total: slots, ios: 0, android: slots, boots: 1, reserve_gb: 6, android_gb: 4,
                free_disk_gb: LINUX ? 5 : 10, drain_grace: drain, approve: ['install_app'],
            },
            targets: [{ baseline: 'pixel@1', ready: slots, started: slots }],
        }, null, 2))
        await this.worker(['worker', 'setup', this.file])
        const profile = process.env.CHECK_PROFILE || 'phone'
        const tag = process.env.CHECK_AOSP === '1' ? 'default' : 'google_apis'
        await this.worker(['baseline', 'create', this.pool, 'pixel@1', '--android',
            `${profile}@system-images/android-35/${tag}/${abi}/`])
        const baselines = await this.worker(['baseline', 'list', this.pool])
        if (!baselines.text.includes('pixel@1')) throw new Error(`baseline list: ${baselines.text}`)
        const report = await this.json(this.worker(['worker', 'check', this.file, '--json']))
        if (report.problems.length) throw new Error(`worker check: ${JSON.stringify(report.problems)}`)
    }

    async status() {
        return this.json(this.worker(['worker', 'status', this.file, '--json']))
    }

    async slot(number) {
        return (await this.status()).slots[number - 1]
    }

    /// What the supervisor wrote down about a slot: its `device`, `generation` and `pid`.
    async record(number) {
        return JSON.parse(await this.read(join(this.state, 'slots', String(number), 'slot.json')))
    }

    /// Waits until `count` slots offer a started device. Notes how long each start took and how
    /// many slots started at once.
    async ready(count, seconds = 600) {
        const seen = new Map()
        return until(`${count} started devices that can be booked`, seconds, async () => {
            const { running, slots } = await this.status()
            if (!running) throw new Error('the supervisor does not run')
            const starting = slots.filter(slot => ['provisioning', 'starting'].includes(slot.state))
            this.mostStarts = Math.max(this.mostStarts ?? 0, starting.length)
            for (const slot of starting) if (!seen.has(slot.slot)) seen.set(slot.slot, Date.now())
            const ready = slots.filter(slot => slot.state === 'ready' && slot.bookable)
            for (const slot of ready) {
                if (!seen.has(slot.slot)) continue
                this.starts = [...this.starts ?? [], Math.round((Date.now() - seen.get(slot.slot)) / 1000)]
                seen.delete(slot.slot)
            }
            const parked = slots.find(slot => slot.state === 'parked')
            if (parked) throw final(`slot ${parked.slot} is parked: ${parked.reason}`)
            if (ready.length >= count) return ready
            throw new Error(slots.map(slot => `slot ${slot.slot} ${slot.state}${slot.reason ? ` (${slot.reason})` : ''}`).join(', '))
        }, 2000)
    }

    /// The ABIs of the workers' devices, their own first, as the hub lists them.
    async abis() {
        const { items } = await this.json(this.client(['devices', 'list', '--platform', 'android', '--capabilities', 'single_use', '--json'],
            { env: { TETHER_HUB_URL: this.origin } }))
        const found = [...new Set(items.map(item => (item.traits?.abi ?? []).join(' or ')))]
        if (found.length !== 1 || !found[0]) throw new Error(`the devices name these ABIs: ${JSON.stringify(found)}`)
        return found[0]
    }

    /// The slot whose device the hold `name` has. Each slot joined the hub as `slot-<number>`.
    async slotOf(name) {
        const { host, state, sessionId, revision, bookingId } = await this.json(this.client(['device', 'status', name, '--json']))
        const slot = Number(/^slot-(\d+)$/.exec(host)?.[1])
        if (!slot) throw new Error(`the hold ${name} is not on a known worker slot`)
        return { ...await this.record(slot), slot, hold: { host, state, sessionId, revision, bookingId } }
    }

    /// The emulator's process for a device: its pid and the ports it was started with.
    async emulator(device) {
        const { stdout } = await this.run(['ps', '-axww', '-o', 'pid=,rss=,args='], { logOutput: false })
        const line = stdout.split('\n').filter(line => line.includes(device) && /qemu-system/.test(line))
            .sort((a, b) => Number(b.trim().split(/\s+/)[1]) - Number(a.trim().split(/\s+/)[1]))[0]
        if (!line) return null
        const [pid, rss] = line.trim().split(/\s+/).map(Number)
        const [, console, adb] = /\s-ports? (\d+)(?:,(\d+))?/.exec(line) ?? []
        return {
            pid, memoryMb: Math.round(rss / 1024),
            console: Number(console), adb: Number(adb ?? Number(console) + 1), grpc: Number(/\s-grpc (\d+)/.exec(line)?.[1]),
        }
    }

    /// Each worker has a private adb server. Containers use the system adb and their own serial.
    adb(slot, args, options) {
        const socket = join(this.state, 'slots', String(slot), 'daemon/FleetWorld/adb.sock')
        const program = this.sdk ? join(this.sdk, 'platform-tools/adb') : 'adb'
        return this.run([program, '-L', `localfilesystem:${socket}`, ...args],
            { env: this.workerEnv, account: this.account, status: null, seconds: this.sdk ? 60 : 30, ...options })
    }

    async serial(slot, device) {
        const { console } = await this.emulator(device) ?? {}
        if (!console) throw new Error(`no emulator runs in slot ${slot}`)
        return `emulator-${console}`
    }

    /// Runs a command in a shell of the device, through the worker's own adb server.
    async shell({ slot, device }, command) {
        const serial = await this.serial(slot, device)
        return (await this.adb(slot, ['-s', serial, 'shell', command], { status: 0 })).text.trim()
    }

    /// Starts a program that this check keeps running, with its output in a log.
    start(name, command, env) {
        const file = join(this.logs, `${name}.log`)
        const log = openSync(file, 'a', 0o600)
        const child = spawn(command[0], command.slice(1), { env, stdio: ['ignore', log, log] })
        closeSync(log)
        child.gone = new Promise(resolve => {
            child.on('exit', (code, signal) => resolve(code ?? signal))
            child.on('error', error => resolve(error.message))
        })
        child.read = () => readFileSync(file, 'utf8')
        return child
    }
}
