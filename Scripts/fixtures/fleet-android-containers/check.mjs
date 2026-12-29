// The check itself; run.sh builds what it needs and starts it. What a customer does is the same as
// on emulators, so those steps come from the check of the Linux worker.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { hostname, userInfo } from 'node:os'
import { join } from 'node:path'
import * as customer from '../fleet-linux-worker/customer.mjs'
import { APP, Fleet } from '../fleet-linux-worker/fleet.mjs'
import { collect, needFile, publish } from '../fleet-linux-worker/machine.mjs'
import { Scrubber, Steps, until } from '../fleet-linux-worker/steps.mjs'
import { checkNoScreen, markLease, released, checkReplacement } from './leases.mjs'

const LABEL = 'label=dev.tether.fleet.device=1'
const EMAIL = 'admin@example.com'
const image = process.env.CHECK_IMAGE
const slots = Number(process.env.CHECK_SLOTS || 2)
const abi = process.arch === 'arm64' ? 'arm64-v8a' : 'x86_64'

class Containers extends Fleet {
    docker(args, options) {
        return this.run(['docker', ...args], { env: process.env, seconds: 60, ...options })
    }

    /// Everything the engine keeps for a worker, by its kind.
    async kept() {
        const list = async (kind, format) =>
            (await this.docker([kind, 'ls', ...kind === 'container' ? ['--all'] : [], '--filter', LABEL, '--format', format]))
                .stdout.trim().split('\n').filter(Boolean)
        return {
            containers: await list('container', '{{.Names}}'), networks: await list('network', '{{.Name}}'),
            volumes: await list('volume', '{{.Name}}'),
        }
    }

    /// As root in the container, past everything that holds an app in.
    async inside(device, script, { user } = {}) {
        return (await this.docker(['exec', ...user ? ['--user', user] : [], device, '/system/bin/sh', '-c', `PATH=/system/bin:/system/xbin; ${script}`],
            { status: null })).text.trim()
    }

    /// Through the worker's own adb server, which has the key.
    adb(slot, args) {
        const socket = join(this.state, 'slots', String(slot), 'daemon/FleetWorld/adb.sock')
        return this.run(['adb', '-L', `localfilesystem:${socket}`, ...args], { env: this.workerEnv, status: null, seconds: 30 })
    }

    async serial(slot) {
        const { text } = await this.adb(slot, ['devices'])
        const serial = /^(127\.0\.0\.1:\d+)\s+device$/m.exec(text)?.[1]
        assert.ok(serial, `the worker's adb server has no device: ${text}`)
        return serial
    }

    async setUp({ hub }) {
        await this.write(this.file, JSON.stringify({
            version: 1, hub, pool: this.pool, state: this.state, tokens: this.tokens,
            limits: {
                total: slots, ios: 0, android: slots, boots: 1, reserve_gb: 4, android_gb: 4,
                free_disk_gb: 5, drain_grace: '1m', approve: ['install_app'], offer: ['screen'],
            },
            targets: [{ baseline: 'box@1', ready: slots, started: slots }],
        }, null, 2))
        await this.worker(['worker', 'setup', this.file])
        await this.worker(['baseline', 'create', this.pool, 'box@1', '--android', `phone@container/${image}`])
        const { problems } = await this.json(this.worker(['worker', 'check', this.file, '--json']))
        assert.deepEqual(problems, [])
    }
}

/// What Android would change of the machine it runs on: the kernel's settings with their values, and
/// who may use what in /sys.
function machine() {
    const seen = new Map()
    // Its exit status is that of folders only root reads.
    const lines = (...find) => spawnSync('find', find, { encoding: 'utf8', maxBuffer: 64 << 20 }).stdout.split('\n').filter(Boolean)
    // These count something, or the kernel changes them by itself.
    const moving = /\/(random|fs\/quota|sched_domain)\/|-nr$|-state$|ns_last_pid|perf_event_max_sample_rate/
    for (const file of lines('/proc/sys/kernel', '/proc/sys/vm', '/proc/sys/fs', '/proc/sys/dev', '/proc/sys/debug', '/proc/sys/net/core', '-type', 'f')) {
        if (moving.test(file)) continue
        try {
            seen.set(file, readFileSync(file, 'utf8').trim())
        } catch {
            // Only root reads this one.
        }
    }
    for (const line of lines('/sys', '-xdev', '(', '-type', 'f', '-o', '-type', 'd', ')', '-not', '-path', '*/block/loop*', '-printf', '%p\t%m %U:%G\n')) {
        const [file, rights] = line.split('\t')
        seen.set(`${file} (rights)`, rights)
    }
    assert.ok(seen.has('/proc/sys/kernel/modprobe') && seen.size > 1000, `only ${seen.size} settings can be read`)
    return { seen, clock: Date.now() - performance.now() }
}

function changes(before, after) {
    const changed = [...before.seen].filter(([name, value]) => after.seen.has(name) && after.seen.get(name) !== value)
        .map(([name, value]) => `${name}: ${value} -> ${after.seen.get(name)}`)
    const moved = Math.abs(after.clock - before.clock)
    return moved > 5000 ? [...changed, `the clock moved by ${Math.round(moved / 1000)} s`] : changed
}

async function check(fleet, steps, { apk, port }) {
    const run = steps.run.bind(steps)
    const password = fleet.scrubber.add(randomBytes(18).toString('hex'))
    const passwordFile = join(fleet.folder, 'password')
    writeFileSync(passwordFile, password + '\n', { mode: 0o600 })
    fleet.origin = `http://127.0.0.1:${port}`
    let hub
    fleet.cleanUp = async () => {
        await fleet.client(['device', 'disconnect', '--all'], { status: null, seconds: 60 })
        await fleet.worker(['service', 'remove', '--force'], { status: null, seconds: 300 })
        hub?.kill('SIGTERM')
    }

    await run('tokens', 'a hub gives out a token for each slot, for bookings and for builds', {}, async () => {
        await fleet.hub(['init', '--yes', '--admin-email', EMAIL, '--admin-password-file', passwordFile,
            '--listen', `127.0.0.1:${port}`, '--load-limit', 'off'])
        hub = fleet.start('hub', [fleet.programs.hub, 'serve'], fleet.hubEnv)
        await until('the hub to answer', 30, async () => (await fetch(`${fleet.origin}/healthz`)).ok)
        await fleet.hub(['config', 'set', 'queue-wait-max', '30m'])
        await fleet.signIn(EMAIL, password)
        await fleet.run(['install', '-d', '-m', '0700', fleet.tokens])
        for (let slot = 1; slot <= slots; slot++) {
            await fleet.write(join(fleet.tokens, String(slot)), await fleet.addHost(`slot-${slot}`))
        }
    })
    await run('setup', 'a baseline names a container image, and worker check finds nothing wrong', { needs: ['tokens'] }, async () =>
        fleet.setUp({ hub: fleet.origin }))
    await run('refused', 'worker check names an image that is not there, and refuses adb for agents', { needs: ['setup'] }, async () => {
        const other = join(fleet.folder, 'other.json')
        const digest = '0'.repeat(64)
        await fleet.worker(['baseline', 'create', fleet.pool, 'missing@1', '--android', `phone@container/example.com/android@sha256:${digest}`])
        const file = JSON.parse(await fleet.read(fleet.file))
        file.limits.offer = ['adb']
        file.targets = [{ baseline: 'missing@1', ready: 1 }]
        await fleet.write(other, JSON.stringify(file))
        const { stdout } = await fleet.worker(['worker', 'check', other, '--json'], { status: null })
        const said = JSON.parse(stdout).problems.join('\n')
        assert.match(said, /docker pull example\.com\/android@sha256:0{64}/)
        assert.match(said, /adb is not offered on Android in a container/)
        assert.doesNotMatch(said, /kvm|SDK/i)
        return said
    })
    const before = machine()
    await run('workers-unit', 'the supervisor runs as a user unit', { needs: ['setup'] }, async () =>
        (await fleet.worker(['service', 'install', fleet.file])).text)
    await run('ready', `${slots} devices start one after the other and can be booked`, { needs: ['workers-unit'] }, async () => {
        await fleet.ready(slots, 400)
        assert.ok(fleet.mostStarts <= 1, `${fleet.mostStarts} started at once`)
        const { containers } = await fleet.kept()
        assert.equal(containers.length, slots)
        const { stdout } = await fleet.docker(['stats', '--no-stream', '--format', '{{.MemUsage}}, {{.CPUPerc}} of a processor', ...containers])
        return `starts took ${fleet.starts?.join(', ')} s\n${stdout.trim()}`
    })
    let listed
    await run('listed', 'the list says what the device is, and nothing that belongs to the machine', { needs: ['ready'] }, async () => {
        const { stdout } = await fleet.client(['devices', 'list', '--platform', 'android', '--capabilities', 'single_use', '--json'],
            { env: { TETHER_HUB_URL: fleet.origin } })
        writeFileSync(join(fleet.logs, 'devices.json'), fleet.scrubber.clean(stdout))
        for (const word of [fleet.folder, process.env.HOME, hostname(), userInfo().username, image, image.split('@')[1]]) {
            assert.ok(!stdout.includes(word), 'the list names a path, an account, the image or this machine')
        }
        listed = JSON.parse(stdout).items
        assert.equal(listed.length, slots)
        const [item] = listed
        assert.equal(item.traits.gpu, 'software')
        assert.match(stdout, /container\)/)
        const abis = await fleet.abis()
        assert.ok(abis.startsWith(abi), abis)
        return `runs ${abis}`
    })
    await run('no-screen', 'the hub reports both live screen features missing even when enabled', { needs: ['listed'] }, () =>
        checkNoScreen(fleet, listed))

    await customer.flows(fleet, steps, { apk })
    await customer.lease(fleet, steps, {})
    await run('touch', 'a long press and swipes arrive, also on a turned screen', { needs: ['typed'] }, async () => {
        const { device } = await fleet.slotOf('one')
        // A swipe from the upper edge opens the notifications: only one at the right place does.
        const pullDown = async length => {
            const shade = async () => /mCurrentFocus=.*NotificationShade/.test(await fleet.inside(device, 'dumpsys window | grep mCurrentFocus'))
            assert.ok(!await shade(), 'the notifications are open already')
            await fleet.device('one', ['swipe', '--from', '120,0', '--to', `120,${length}`, '--duration', '400'])
            await until('the notifications to open', 15, shade)
            await fleet.device('one', ['button', 'home'])
            await until('the notifications to close', 15, async () => !await shade())
        }
        await fleet.device('one', ['launch', APP])
        await fleet.device('one', ['tap', '--x', '190', '--y', '400', '--hold-ms', '800'])
        await pullDown(600)
        await fleet.device('one', ['launch', APP])
        await fleet.device('one', ['rotate', 'landscape_left'])
        const [turned] = await until('the screen to turn', 20, async () =>
            /ROTATION_(90|270)/.exec(await fleet.inside(device, 'dumpsys window displays | grep mCurrentRotation')))
        await fleet.device('one', ['screenshot', join(fleet.logs, 'turned.png'), '--force'])
        await pullDown(300)
        await fleet.device('one', ['rotate', 'portrait'])
        return turned
    })
    await run('closed', 'no way to root for an app or a shell, and no other key for adb', { needs: ['typed'] }, async () => {
        const { slot, device } = await fleet.slotOf('one')
        const uid = await fleet.inside(device, `stat -c %u /data/data/${APP}`)
        assert.match(uid, /^10\d{3}$/)
        assert.doesNotMatch(await fleet.inside(device, 'su 0 id', { user: uid }), /uid=0/)
        assert.doesNotMatch(await fleet.inside(device, 'su 0 id', { user: '2000' }), /uid=0/)
        assert.equal(await fleet.inside(device, 'getprop ro.debuggable; getprop ro.adb.secure'), '0\n1')
        const serial = await fleet.serial(slot)
        assert.equal((await fleet.adb(slot, ['-s', serial, 'shell', 'id -u'])).stdout.trim(), '2000')
        const root = await fleet.adb(slot, ['-s', serial, 'root'])
        assert.match(root.text, /cannot run as root in production builds/)
        // Another program of this machine finds the port and has a key of its own.
        const home = join(fleet.folder, 'stranger')
        mkdirSync(home, { mode: 0o700 })
        const env = { ...fleet.workerEnv, HOME: home, ANDROID_USER_HOME: home, ADB_MDNS: '0' }
        const stranger = args => fleet.run(['adb', '-L', `localfilesystem:${home}/s`, ...args], { env, status: null, seconds: 20 })
        try {
            await stranger(['connect', serial])
            const { stdout, text } = await stranger(['-s', serial, 'shell', 'id -u'])
            assert.doesNotMatch(stdout, /^\d+$/m, 'a stranger has a shell')
            const { text: window } = await fleet.device('one', ['elements'])
            assert.doesNotMatch(window, /Allow USB debugging|debugging\?/i, 'the screen offers to accept the key')
            return `app ${uid}; adb root: ${root.text.trim()}; stranger: ${text.trim().split('\n')[0]}`
        } finally {
            await stranger(['kill-server'])
        }
    })
    await run('hardware', 'no disk, memory or setting of the machine is open to an app, and no program makes it root', { needs: ['typed'] }, async () => {
        const { slot, device } = await fleet.slotOf('one')
        const lines = text => text.split('\n').map(line => line.trim()).filter(Boolean)
        // As root, because an app sees less than there is. The one setting is open on every Linux,
        // and the kernel itself refuses who may not write it.
        const found = async words => lines(await fleet.inside(device, `find ${words} 2>/dev/null`))
        const setuid = await found('/system /system_ext /vendor /product /odm /apex -xdev -type f \\( -perm -4000 -o -perm -2000 \\)')
        const settings = await found('/proc/sys /sys /proc/sysrq-trigger -type f -perm -0002')
        const tracing = await fleet.inside(device, 'ls -A /sys/kernel; grep -E " (tracefs|debugfs) " /proc/mounts')
        assert.equal(tracing, '', 'the kernel\'s own folder is there')
        const open = await found('/dev \\( -type c -o -type b \\) -perm -0002')
        // With the app's own groups too.
        const disks = [...await found('/dev -type b'), '/dev/mem', '/dev/kmem', '/dev/port', '/dev/kvm', '/proc/kcore']
        await fleet.device('one', ['launch', APP])
        const script = `for f in ${disks.join(' ')}; do if [ -r $f ] || [ -w $f ]; then echo $f; fi; done`
        const { stdout } = await fleet.adb(slot, ['-s', await fleet.serial(slot), 'shell', `run-as ${APP} sh -c '${script}; echo done'`])
        const note = `${disks.length} disks and the like; open to all: ${open.join(' ')}; settings: ${settings.join(' ') || 'none'}; setuid: ${setuid.join(' ') || 'none'}`
        assert.deepEqual([lines(stdout), settings, setuid], [['done'], ['/proc/sys/kernel/ns_last_pid'], []], note)
        return note
    })
    await run('machine', 'the machine keeps its settings and its clock, and Android sees none of its hardware', { needs: ['typed'] }, async () => {
        const { device } = await fleet.slotOf('one')
        // As root, who may do more than whoever holds the device.
        const said = await fleet.inside(device, `cmd alarm set-time ${Date.now() + 500_000}`)
        for (const root of ['', '/proc/$(pidof system_server)/root']) {
            const found = await fleet.inside(device, `for f in input snd dri bus; do ls -A ${root}/dev/$f; done`)
            assert.equal(found, '', 'Android sees hardware of the machine')
        }
        // Android hides the kernel's addresses better than most machines do, before its init reads
        // what the worker gave it.
        const changed = changes(before, machine()).filter(line => !/kptr_restrict: [01] -> 2$/.test(line))
        assert.deepEqual(changed, [])
        return `${before.seen.size} settings and rights are as before; setting the clock: ${said || 'no answer'}`
    })
    await run('network', 'an app reaches the internet, not the machine\'s loopback nor another device', { needs: ['typed'] }, async () => {
        const { slot, device } = await fleet.slotOf('one')
        const server = createServer((_, reply) => reply.end('machine')).listen(0, '127.0.0.1')
        const all = createServer((_, reply) => reply.end('machine')).listen(0, '0.0.0.0')
        await Promise.all([server, all].map(each => each.listening || new Promise(resolve => each.once('listening', resolve))))
        const { stdout } = await fleet.docker(['inspect', '--format', '{{range .NetworkSettings.Networks}}{{.Gateway}}{{end}}', device])
        const gateway = stdout.trim()
        const others = (await fleet.kept()).containers.filter(name => name !== device)
        const [neighbour] = others.length ? (await fleet.docker(['inspect', '--format', '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}', others[0]])).stdout.trim().split('\n') : []
        // run-as gives the app's own account; the sample app is a debug build. Android 15 lets an
        // app that nobody looks at reach nothing, so it has to be on the screen.
        await fleet.device('one', ['launch', APP])
        const reaches = async (host, number) => /open/.test((await fleet.adb(slot, ['-s', await fleet.serial(slot), 'shell',
            `run-as ${APP} sh -c 'nc -z -w 4 ${host} ${number} </dev/null && echo open'`])).stdout)
        try {
            const seen = {
                internet: await reaches('github.com', 443), open: await reaches(gateway, all.address().port), loopback: await reaches(gateway, server.address().port),
                neighbour: neighbour ? await reaches(neighbour, 5555) : false,
            }
            assert.deepEqual(seen, { internet: true, open: true, loopback: false, neighbour: false })
        } finally {
            server.close()
            all.close()
        }
        return 'opens: the internet, what listens on all of the machine\'s addresses; closed: its loopback, the neighbour'
    })
    await customer.queue(fleet, steps, { more: slots > 1 ? ['two'] : [] })

    let lost
    await run('worker-killed', 'a worker is killed in a lease: the client is told and the slot is parked', { needs: ['queue-served'] }, async () => {
        const victim = fleet.held
        await fleet.device(victim, ['elements'])
        lost = await fleet.slotOf(victim)
        process.kill(lost.pid, 'SIGKILL')
        await until('the slot to be parked', 120, async () => (await fleet.slot(lost.slot)).state === 'parked')
        const ended = await until('the hold to end', 120, async () => {
            const tried = await fleet.device(victim, ['elements'], { status: null })
            return tried.status !== 0 && tried
        })
        assert.equal(ended.status, 8, ended.text)
        assert.ok((await fleet.kept()).containers.includes(lost.device), 'there is nothing left to recover')
        return ended.text
    })
    await run('recovered', 'worker recover --apply deletes the container, its network and its data', { needs: ['worker-killed'] }, async () => {
        const recover = ['worker', 'recover', fleet.file, String(lost.slot)]
        const seen = await fleet.worker(recover)
        assert.ok(seen.text.includes(lost.device), seen.text)
        assert.ok((await fleet.kept()).containers.includes(lost.device), 'it changed something without --apply')
        await fleet.worker([...recover, '--apply'])
        for (const [kind, names] of Object.entries(await fleet.kept())) {
            assert.ok(!names.includes(lost.device), `one of the ${kind} is left`)
        }
        // The supervisor looks at its slots every few seconds.
        await until('the slot to be used again', 60, async () => (await fleet.slot(lost.slot)).state !== 'parked')
        return seen.text
    })
    await run('container-killed', 'a container ends in a lease: the client is told and the next lease gets another', { needs: ['recovered'] }, async () => {
        await fleet.ready(1)
        const lost = await markLease(fleet)
        await fleet.device('ended', ['elements'])
        await fleet.docker(['kill', lost.device])
        const ended = await until('the client to be told', 60, async () => {
            const tried = await fleet.device('ended', ['elements'], { status: null })
            return tried.status === 8 && tried
        })
        await fleet.client(['device', 'disconnect', 'ended'], { status: null })
        await until('the container, network and volume to be deleted', 120, async () => released(await fleet.kept(), lost.device))
        await fleet.ready(slots)
        await checkReplacement(fleet, lost)
        return ended.text
    })
    await run('removed', 'the workers stop and the engine keeps nothing of them', { needs: ['setup'] }, async () => {
        await fleet.client(['device', 'disconnect', '--all'], { status: null })
        await fleet.worker(['service', 'remove'], { seconds: 600 })
        assert.deepEqual(await fleet.kept(), { containers: [], networks: [], volumes: [] })
        const { stdout } = await fleet.run(['ps', '-axww', '-o', 'pid=,args='])
        const left = stdout.split('\n').filter(line => line.includes(fleet.state) && !line.includes('check.mjs'))
        assert.deepEqual(left, [], 'a process of the workers is left')
        for (let slot = 1; slot <= slots; slot++) {
            assert.ok(!await fleet.exists(join(fleet.state, `slots/${slot}/daemon/FleetWorld`)), `slot ${slot} left its FleetWorld`)
        }
    })
}

const out = process.env.CHECK_OUT
if (!out || !image) throw new Error('Start this check with run.sh.')
const scrubber = new Scrubber()
const lines = []
const say = line => {
    lines.push(scrubber.clean(line))
    console.log(lines.at(-1))
}
const steps = new Steps({
    say, deadline: Date.now() + Number(process.env.CHECK_MINUTES || 15) * 60_000, annotate: process.env.GITHUB_ACTIONS === 'true',
})
const folder = mkdtempSync(join(process.env.HOME, '.fleet-check-'))
chmodSync(folder, 0o700)
const fleet = new Containers({
    folder, scrubber, dex: needFile('CHECK_DEX'),
    programs: { hub: needFile('CHECK_HUB'), fleet: needFile('CHECK_FLEET') },
})
// These workers need no Android SDK, also where the machine has one.
delete fleet.workerEnv.ANDROID_HOME
const keep = async name => {
    await collect(fleet, name)
    for (const device of (await fleet.kept()).containers) {
        const log = join(fleet.logs, name, `${device}.logcat.txt`)
        writeFileSync(log, (await fleet.inside(device, 'logcat -d -t 3000')).slice(-1_000_000))
    }
}
const run = steps.run.bind(steps)
steps.run = (id, title, options, work) => run(id, title, { onFailure: () => keep(`failed-${id}`), ...options }, work)
for (const signal of ['SIGINT', 'SIGTERM']) {
    process.once(signal, () => {
        say(`Stopped by ${signal}.`)
        steps.deadline = 0
    })
}
try {
    await check(fleet, steps, { apk: needFile('CHECK_APK'), port: 48640 })
} catch (error) {
    await steps.run('check', 'the check itself runs to its end', {}, () => { throw error })
}
await collect(fleet, 'end').catch(error => say(`Collecting the logs failed: ${error.message}`))
await fleet.cleanUp?.().catch(error => say(`Cleaning up failed: ${error.message}`))
const count = state => steps.results.filter(result => result.state === state).length
say(`${steps.failed ? 'FAILED' : 'PASSED'}: ${count('ok')} ok, ${count('FAIL')} failed, ${count('skip')} skipped`)
writeFileSync(join(fleet.logs, 'steps.log'), lines.join('\n') + '\n')
publish(fleet.logs, out, scrubber)
steps.writeSummary(process.env.GITHUB_STEP_SUMMARY, `Android containers, ${process.arch}`, text => scrubber.clean(text))
rmSync(folder, { recursive: true, force: true })
process.exit(steps.failed ? 1 : 0)
