// The fleet as services of the account that installs them: systemd user units on Linux. Anywhere
// else, and when a unit does not work, the same programs run in the foreground, so that the steps
// after it still show something.
import assert from 'node:assert/strict'
import { createHash, randomBytes } from 'node:crypto'
import { readFileSync, renameSync, writeFileSync } from 'node:fs'
import { userInfo } from 'node:os'
import { join } from 'node:path'
import * as customer from './customer.mjs'
import { LINUX } from './fleet.mjs'
import { measure } from './machine.mjs'
import { until } from './steps.mjs'

const HUB = 'tether-hub.service'
const WORKERS = 'tether-workers.service'
export const EMAIL = 'admin@example.com'

export async function healthy(fleet, seconds = 30) {
    await until('the hub to answer', seconds, async () =>
        (await fetch(`${fleet.origin}/healthz`, { signal: AbortSignal.timeout(5000) })).ok)
}

const show = async (fleet, unit, ...properties) => {
    const { stdout } = await fleet.run(['systemctl', '--user', 'show', unit, ...properties.flatMap(name => ['-p', name])], { env: fleet.workerEnv })
    return Object.fromEntries(stdout.trim().split('\n').map(line => line.split(/=(.*)/s, 2)))
}

export async function account(fleet, steps, { slots, abi, port, apk, foreignApk, foreignAbi }) {
    const run = steps.run.bind(steps)
    const password = fleet.scrubber.add(randomBytes(18).toString('hex'))
    const passwordFile = join(fleet.folder, 'password')
    writeFileSync(passwordFile, password + '\n', { mode: 0o600 })
    fleet.origin = `http://127.0.0.1:${port}`
    let foregroundHub, foregroundWorkers
    fleet.cleanUp = async () => {
        await fleet.client(['device', 'disconnect', '--all'], { status: null, seconds: 60 })
        if (foregroundWorkers?.exitCode === null) {
            foregroundWorkers.kill('SIGTERM')
            await Promise.race([foregroundWorkers.gone, new Promise(resolve => setTimeout(resolve, 300_000).unref())])
        }
        if (LINUX) {
            await fleet.worker(['service', 'remove', '--force'], { status: null, seconds: 300 })
            await fleet.hub(['service', 'remove', '--force'], { status: null, seconds: 60 })
        }
        foregroundHub?.kill('SIGTERM')
    }

    await run('doctor', 'doctor finds the SDK, an image and the processor\'s virtualization', {}, async () => {
        const { text } = await fleet.worker(['doctor', 'android', '--serve'])
        return text
    })

    // --- The hub as a service ---

    const init = ['init', '--yes', '--admin-email', EMAIL, '--admin-password-file', passwordFile,
        '--listen', `127.0.0.1:${port}`, '--load-limit', 'off']
    if (LINUX) {
        await run('hub-unit', 'tether-hub init --service leaves a hub that answers', {}, async () => {
            await fleet.hub([...init, '--service'])
            await healthy(fleet)
            const linger = await fleet.run(['loginctl', 'show-user', userInfo().username, '-p', 'Linger'])
            assert.match(linger.text, /Linger=yes/)
            return 'a user unit, with linger'
        })
        await run('hub-unit-state', 'systemd finds the unit valid; status, doctor and logs know it', { needs: ['hub-unit'] }, async () => {
            const { FragmentPath, ActiveState, MainPID } = await show(fleet, HUB, 'FragmentPath', 'ActiveState', 'MainPID')
            assert.equal(ActiveState, 'active')
            const verify = await fleet.run(['systemd-analyze', '--user', 'verify', FragmentPath], { env: fleet.workerEnv })
            const status = await fleet.hub(['service', 'status', '--json'])
            assert.match(status.text, /running/)
            await fleet.hub(['health'])
            const doctor = await fleet.worker(['doctor', 'service', '--json'], { status: null })
            const { text } = await fleet.hub(['service', 'logs', '--lines', '20'])
            assert.match(text, /the hub listens on/)
            return `pid ${MainPID}; verify: ${verify.text.trim() || 'nothing to say'}; doctor service: exit ${doctor.status}`
        })
    }
    if (!steps.passed('hub-unit')) {
        await run('hub-foreground', 'the hub runs in the foreground', {}, async () => {
            if (LINUX) await fleet.hub(['service', 'remove', '--force'], { status: null })
            await fleet.hub([...init, ...LINUX ? ['--force'] : []], { status: LINUX ? null : 0 })
            foregroundHub = fleet.start('hub', [fleet.programs.hub, 'serve'], fleet.hubEnv)
            await healthy(fleet)
        })
    }

    await run('tokens', 'the hub gives out a token for each slot, for bookings and for builds', {}, async () => {
        await fleet.hub(['config', 'set', 'queue-wait-max', '30m'])
        await fleet.signIn(EMAIL, password)
        fleet.hostTokens = []
        for (let slot = 1; slot <= slots; slot++) fleet.hostTokens.push(await fleet.addHost(`slot-${slot}`))
    })
    await run('setup', 'worker setup, a baseline and worker check find nothing wrong', { needs: ['tokens'] }, async () => {
        await fleet.run(['install', '-d', '-m', '0700', fleet.tokens])
        for (const [index, token] of fleet.hostTokens.entries()) await fleet.write(join(fleet.tokens, String(index + 1)), token)
        await fleet.setUp({ hub: fleet.origin, slots, abi })
    })

    // --- The workers as a service ---

    if (LINUX) {
        await run('workers-unit', 'tether-fleet service install starts the supervisor', { needs: ['setup'] }, async () => {
            const { text } = await fleet.worker(['service', 'install', fleet.file])
            const { FragmentPath, KillMode } = await show(fleet, WORKERS, 'FragmentPath', 'KillMode')
            const verify = await fleet.run(['systemd-analyze', '--user', 'verify', FragmentPath], { env: fleet.workerEnv })
            await fleet.worker(['service', 'status', '--json'])
            return `${text.trim()}\nKillMode=${KillMode}; verify: ${verify.text.trim() || 'nothing to say'}`
        })
    }
    const foreground = () => {
        foregroundWorkers = fleet.start('supervisor', [fleet.programs.fleet, 'worker', 'run', fleet.file, '--json'], fleet.workerEnv)
    }
    if (!steps.passed('workers-unit')) {
        await run('workers-foreground', 'the supervisor runs in the foreground', { needs: ['setup'] }, async () => {
            if (LINUX) await fleet.worker(['service', 'remove', '--force'], { status: null })
            foreground()
        })
    }

    await run('ready', `${slots} emulators start one after the other and can be booked`, { needs: ['setup'] }, async () => {
        await fleet.ready(slots, 900)
        assert.ok(fleet.mostStarts <= 1, `${fleet.mostStarts} started at once`)
        return measure(fleet)
    })
    if (LINUX && process.env.CHECK_UPDATES === '1') {
        await run('updates', 'the hub follows permission changes for all workers of one user service', { needs: ['workers-unit', 'ready'] }, async () => {
            const names = Array.from({ length: slots }, (_, i) => `slot-${i + 1}`)
            const config = JSON.parse(await fleet.read(fleet.file))
            const change = async file => {
                await fleet.write(fleet.file + '.next', JSON.stringify(file))
                renameSync(fleet.file + '.next', fleet.file)
            }
            const check = async allowed => {
                const local = await fleet.json(fleet.worker(['worker', 'check', fleet.file, '--json']))
                assert.equal(local.hub_updates, allowed)
                return until(`the hub to report takes_updates=${allowed}`, 40, async () => {
                    const { hosts } = await fleet.json(fleet.hub(['status', '--json']))
                    const rows = hosts.filter(h => names.includes(h.name) && h.connected)
                    const machine = rows[0]?.update_machine
                    return rows.length === slots && typeof machine === 'string' && machine.length > 0 &&
                        rows.every(h => h.update_machine === machine && h.takes_updates === allowed) && rows
                }, 2000)
            }
            const before = await check(false)
            try {
                await change({ ...config, hub_updates: true })
                const current = await check(true)
                assert.equal(current[0].update_machine, before[0].update_machine)
                // Ask for the version already installed. No download or service restart is needed.
                const version = current[0].tether_version
                assert.ok(version && current.every(h => h.tether_version === version))
                const result = await fleet.json(fleet.hub(['host', 'update', names[0], '--version', version, '--json']))
                assert.equal(result.settled, true)
                assert.deepEqual(result.hosts.map(h => h.result), ['current'])
                assert.deepEqual(result.hosts[0].workers.map(h => h.name).sort(), names.sort())
                const next = process.env.CHECK_LOCAL_UPGRADE
                if (next) {
                    const previous = await show(fleet, WORKERS, 'MainPID')
                    assert.ok(Number(previous.MainPID) > 0)
                    const request = () => fleet.hub(['host', 'update', names[0], '--version', next, '--json'], { seconds: 600, status: null })
                    const hash = () => createHash('sha256').update(readFileSync(fleet.programs.fleet)).digest('hex')
                    const original = hash()
                    const bad = await request()
                    const rejected = JSON.parse(bad.stdout)
                    assert.equal(bad.status, 1)
                    assert.equal(rejected.settled, true)
                    assert.deepEqual(rejected.hosts.map(h => [h.result, h.reason]), [['failed', 'invalid_release']])
                    assert.equal(hash(), original)
                    assert.equal((await show(fleet, WORKERS, 'MainPID')).MainPID, previous.MainPID)
                    assert.ok((await check(true)).every(h => h.tether_version === version))
                    console.log('Wrong checksum rejected with original program, supervisor PID and all workers intact.')
                    const answer = await request()
                    assert.ok(answer.stdout.trim(), fleet.scrubber.clean(answer.stderr || '').slice(-400))
                    const update = JSON.parse(answer.stdout)
                    assert.equal(update.settled, true)
                    assert.deepEqual(update.hosts.map(h => h.result), ['updated'], update.hosts[0]?.reason)
                    assert.equal(answer.status, 0)
                    assert.deepEqual(update.hosts[0].workers.map(h => h.name).sort(), names.sort())
                    // The hub waits for one worker per target. These two slots have
                    // the same target and boot strictly one after the other.
                    await fleet.ready(slots, 900)
                    assert.ok(fleet.mostStarts <= 1)
                    const after = await check(true)
                    assert.ok(after.every(h => h.tether_version === next && h.update_machine === current[0].update_machine))
                    const now = await show(fleet, WORKERS, 'ActiveState', 'MainPID')
                    assert.equal(now.ActiveState, 'active')
                    assert.ok(Number(now.MainPID) > 0)
                    assert.notEqual(now.MainPID, previous.MainPID)
                    assert.notEqual(hash(), original)
                    assert.equal((await fleet.worker(['--version'])).stdout.trim(), 'tether-fleet ' + next)
                    console.log('Service restarted and every slot reconnected on the requested test version.')
                }
            } finally {
                await change(config)
            }
            await check(false)
        })
    }
    if (process.env.CHECK_WSL_UPGRADE === '1') {
        assert.ok(steps.passed('updates'))
        assert.equal(slots, 1)
        return
    }
    await run('listed', 'the list says what the machine is, and nothing that belongs to it', { needs: ['ready'] }, async () => {
        const { stdout } = await fleet.client(['devices', 'list', '--platform', 'android', '--capabilities', 'single_use', '--json'],
            { env: { TETHER_HUB_URL: fleet.origin } })
        writeFileSync(join(fleet.logs, 'devices.json'), fleet.scrubber.clean(stdout))
        const { hostname } = await import('node:os')
        for (const word of [fleet.folder, process.env.HOME, hostname(), userInfo().username]) {
            assert.ok(!stdout.includes(word), 'the list names a path, an account or this machine')
        }
        const [{ hostSystem, capabilities, traits }] = JSON.parse(stdout).items
        const says = LINUX ? `${hostSystem}, gpu ${traits.gpu}` : capabilities.find(name => name === 'abi_arm64')
        assert.equal(says, LINUX ? `${abi === 'x86_64' ? 'linux-x86_64' : 'linux-arm64'}, gpu software` : 'abi_arm64')
        const abis = await fleet.abis()
        assert.ok(abis.startsWith(abi), abis)
        // The guide says that a request for hardware graphics gets no such device.
        const explained = async gpu => (await fleet.json(fleet.client(['devices', 'explain', '--platform', 'android',
            '--require', `gpu=${gpu}`, '--json'], { status: null, env: { TETHER_HUB_URL: fleet.origin } }))).items.map(item => item.status)
        if (LINUX) {
            assert.deepEqual(await explained('software'), Array(slots).fill('ready'))
            assert.deepEqual(await explained('hardware'), Array(slots).fill('incompatible'))
        }
        return `${says}; runs ${abis}`
    })

    // --- What a customer does ---

    await customer.flows(fleet, steps, { apk })
    await customer.lease(fleet, steps, { foreignApk, foreignAbi })
    await customer.queue(fleet, steps, { more: slots > 1 ? ['two'] : [] })

    await run('supervisor-killed', 'the supervisor is killed: its leases go on and the next one follows them', { needs: ['queue-served'] }, async () => {
        const victim = fleet.held
        await fleet.answers(victim)
        const { pid } = await fleet.status()
        const before = await fleet.slotOf(victim)
        process.kill(pid, 'SIGKILL')
        if (foregroundWorkers) {
            await foregroundWorkers.gone
            foreground()
        }
        const next = await until('another supervisor', 60, async () => {
            const status = await fleet.status()
            return status.running && status.pid !== pid && status.pid
        })
        await fleet.answers(victim)
        const after = await fleet.slotOf(victim)
        assert.equal(after.generation, before.generation, 'the worker was replaced')
        return `supervisor ${pid}, then ${next}; the lease still answers`
    })
    let lost
    await run('worker-killed', 'a worker is killed in a lease: the client is told and the slot is parked', { needs: ['queue-served'] }, async () => {
        const victim = fleet.held
        // The hold has to be alive here, or its end says nothing about the worker.
        await fleet.answers(victim)
        lost = await fleet.slotOf(victim)
        assert.ok(lost.device, 'the slot of the hold has no device')
        const { stdout } = await fleet.run(['ps', '-o', 'args=', '-ww', '-p', String(lost.pid)])
        assert.match(stdout, /worker serve/)
        process.kill(lost.pid, 'SIGKILL')
        await until('the slot to be parked', 120, async () => (await fleet.slot(lost.slot)).state === 'parked')
        const ended = await until('the hold to end', 120, async () => {
            const tried = await fleet.device(victim, ['elements'], { status: null })
            return tried.status !== 0 && tried
        })
        assert.equal(ended.status, 8, ended.text)
        assert.doesNotMatch(ended.text, /No action came/, 'the hold ended because nobody used it')
        return `client: exit 8, ${ended.text.trim()}\nslot: ${(await fleet.slot(lost.slot)).reason}`
    })
    await run('recovered', 'worker recover only shows what is left; with --apply it frees the slot', { needs: ['worker-killed'] }, async () => {
        const recover = ['worker', 'recover', fleet.file, String(lost.slot)]
        const seen = await fleet.worker(recover)
        assert.ok(seen.text.includes(lost.device), `recover does not name ${lost.device}: ${seen.text}`)
        assert.equal((await fleet.slot(lost.slot)).state, 'parked', 'it changed something')
        await fleet.worker([...recover, '--apply'])
        // The supervisor looks at its slots every few seconds.
        await until('the slot to be used again', 60, async () => (await fleet.slot(lost.slot)).state !== 'parked')
        assert.equal(await fleet.emulator(lost.device), null, 'its emulator still runs')
        return seen.text
    })
    await customer.revoked(fleet, steps)
    await customer.abandoned(fleet, steps)

    // --- The end ---

    await run('removed', 'the workers stop: no emulator, no folder of a device and no unit is left, the state stays', { needs: ['setup'] }, async () => {
        await fleet.client(['device', 'disconnect', '--all'], { status: null })
        if (foregroundWorkers) {
            foregroundWorkers.kill('SIGTERM')
            const left = new Promise(resolve => setTimeout(resolve, 600_000, 'still running').unref())
            assert.equal(await Promise.race([foregroundWorkers.gone, left]), 0)
        } else {
            await fleet.worker(['service', 'remove'], { seconds: 900 })
            const { LoadState } = await show(fleet, WORKERS, 'LoadState')
            assert.equal(LoadState, 'not-found')
        }
        const { stdout } = await fleet.run(['ps', '-axww', '-o', 'pid=,args='])
        const left = stdout.split('\n').filter(line => line.includes(fleet.state) && !line.includes('check.mjs'))
        assert.deepEqual(left.map(line => line.trim().slice(0, 200)), [], 'a process of the workers is left')
        for (let slot = 1; slot <= slots; slot++) {
            const world = join(fleet.state, `slots/${slot}/daemon/FleetWorld`)
            if (!await fleet.exists(world)) continue
            const { stdout: files } = await fleet.run(['find', world, '-printf', '%P %TT\\n'], { status: null })
            assert.fail(`slot ${slot} left its FleetWorld:\n${files.slice(0, 2000)}`)
        }
        assert.ok(await fleet.exists(fleet.pool) && await fleet.exists(fleet.file), 'the pool and the workers file stay')
    })
    if (LINUX) {
        // One command does what the steps above did by hand.
        const joined = { env: { ...fleet.workerEnv, XDG_STATE_HOME: fleet.folder } }
        const folder = join(fleet.folder, 'tether-joined')
        await run('joined', 'tether-fleet join takes a link, starts a service and lends an emulator', { needs: ['removed'] }, async () => {
            const { stdout } = await fleet.hub(['host', 'add', 'joined'])
            const link = /tether-fleet join '([^']+)'/.exec(stdout)?.[1]
            assert.ok(link, 'host add printed no link')
            fleet.scrubber.add(link.split('#')[1])
            const updates = process.env.CHECK_UPDATES === '1'
            const allow = updates ? ['--allow', 'installs,updates'] : []
            await fleet.worker(['join', link, '--android', '35', ...allow, '--yes', '--json'], joined)
            const status = await until('the joined machine to have a device', 600, async () => {
                const status = await fleet.json(fleet.worker(['join', 'status', '--json'], { ...joined, status: null }))
                assert.equal(status.running, true, 'it does not run')
                return status.ready === 1 && status
            }, 2000)
            assert.equal(status.allowed.includes('updates'), updates)
            await fleet.connect('from-join')
            await fleet.answers('from-join')
            await fleet.client(['device', 'disconnect', 'from-join'])
            const again = await fleet.worker(['join', link, '--yes'], { ...joined, status: 1 })
            assert.match(again.text, /does not work any more/)
            return `lends ${status.android.join(', ')}; allowed: ${status.allowed.join(', ')}`
        })
        await run('left', 'tether-fleet join leave takes the service and its files away', { needs: ['joined'] }, async () => {
            await fleet.worker(['join', 'leave', '--yes'], { ...joined, seconds: 900 })
            const { LoadState } = await show(fleet, WORKERS, 'LoadState')
            assert.equal(LoadState, 'not-found')
            assert.ok(!await fleet.exists(folder), 'its folder stays')
        })
    }
    if (steps.passed('hub-unit')) {
        await run('hub-removed', 'the hub\'s unit goes and its state stays', {}, async () => {
            await fleet.hub(['service', 'remove'])
            const { LoadState } = await show(fleet, HUB, 'LoadState')
            assert.equal(LoadState, 'not-found')
            await assert.rejects(fetch(`${fleet.origin}/healthz`))
            assert.ok(await fleet.exists(join(fleet.hubEnv.XDG_STATE_HOME, 'tether-hub/hub.json')), 'the hub lost its state')
        })
    }
}
