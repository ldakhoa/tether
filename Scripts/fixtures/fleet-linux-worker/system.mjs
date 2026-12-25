// The hub and the workers as hardened system units with accounts of their own, installed the way
// the first lines of `service print --system` say, and what an app on a leased device reaches of
// the machine.
import assert from 'node:assert/strict'
import { randomBytes, randomUUID } from 'node:crypto'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { networkInterfaces } from 'node:os'
import { join } from 'node:path'
import { EMAIL, healthy } from './account.mjs'
import * as customer from './customer.mjs'
import { APP, capture } from './fleet.mjs'
import { measure } from './machine.mjs'
import { commandsInUnit, emulatorHelper, firewallTable, until } from './steps.mjs'

const HUB = 'tether-hub.service'
const WORKERS = 'tether-fleet-workers.service'
const UNITS = '/etc/systemd/system'
const PROGRAMS = '/usr/local/bin'
const SHARED = '/usr/local/share/fleet-check'
const GUIDE = new URL('../../../docs/fleet-configuration.md', import.meta.url)

export async function system(fleet, steps, { slots, abi, port, apk, foreignApk, foreignAbi, liveTest }) {
    const run = steps.run.bind(steps)
    const password = fleet.scrubber.add(randomBytes(18).toString('hex'))
    const built = fleet.programs
    fleet.origin = `http://127.0.0.1:${port}`
    fleet.cleanUp = () => removeAll(fleet)

    const show = async (unit, ...properties) => {
        const { stdout } = await fleet.run(['systemctl', 'show', unit, ...properties.flatMap(name => ['-p', name])])
        const lines = stdout.trim().split('\n').map(line => line.split(/=(.*)/s, 2))
        // A unit has one DeviceAllow line for each device.
        return Object.fromEntries(properties.map(name => [name, lines.filter(([key]) => key === name).map(([, value]) => value).join('; ')]))
    }
    /// Does what the comment at the top of a unit says, with this text as the unit.
    const install = async (unit, text) => {
        for (const command of commandsInUnit(text)) {
            if (command.startsWith('systemctl') || command.startsWith('sudo')) continue
            await fleet.root(['sh', '-c', command])
        }
        const file = join(fleet.folder, unit)
        writeFileSync(file, text)
        await fleet.root(['install', '-m', '0644', file, join(UNITS, unit)])
        const verify = await fleet.run(['systemd-analyze', 'verify', join(UNITS, unit)], { status: null })
        assert.equal(verify.status, 0, verify.text)
        // systemd only warns about a directive it does not know.
        assert.ok(!verify.text.includes(unit), `systemd says about the unit: ${verify.text}`)
    }
    const enable = async (unit, text) => {
        const command = commandsInUnit(text).find(line => line.startsWith('systemctl'))
        assert.ok(command, 'the unit does not say how to start it')
        await fleet.root(['sh', '-c', command])
        await until(`${unit} to run`, 30, async () => (await show(unit, 'ActiveState')).ActiveState === 'active')
    }

    await run('programs', 'the programs are where a system unit may run them', {}, async () => {
        for (const name of ['hub', 'fleet']) {
            await fleet.root(['install', '-m', '0755', built[name], join(PROGRAMS, `tether-${name}`)])
        }
        fleet.programs = { hub: join(PROGRAMS, 'tether-hub'), fleet: join(PROGRAMS, 'tether-fleet') }
        await fleet.root(['install', '-D', '-m', '0644', fleet.workerEnv.TETHER_ANDROID_AGENT_DEX, join(SHARED, 'TetherAndroidAgent.dex')])
        fleet.workerEnv.TETHER_ANDROID_AGENT_DEX = join(SHARED, 'TetherAndroidAgent.dex')
        return (await fleet.run([fleet.programs.fleet, '--version'])).text
    })

    // --- The hub ---

    let unitText
    await run('hub-installed', 'the hub\'s system unit is valid, and its first lines install it', { needs: ['programs'] }, async () => {
        unitText = (await fleet.run([fleet.programs.hub, 'service', 'print', 'hub', '--system',
            '--listen', `127.0.0.1:${port}`, '--load-limit', 'off'], { env: { PATH: process.env.PATH, HOME: process.env.HOME } })).stdout
        await install(HUB, unitText)
    })
    await run('hub-administrator', 'the first administrator is made before the first start, as those lines say', { needs: ['hub-installed'] }, async () => {
        const command = commandsInUnit(unitText).find(line => line.startsWith('sudo'))
        assert.ok(command, 'the unit does not say how to create an administrator')
        const answers = join(fleet.folder, 'answers.json')
        writeFileSync(answers, JSON.stringify([['Administrator email:', EMAIL], ['characters):', password]]), { mode: 0o600 })
        const { text } = await fleet.run(['python3', new URL('terminal.py', import.meta.url).pathname, answers, '--', 'sh', '-c', command],
            { cwd: '/', seconds: 60 })
        assert.match(text, /Administrator created/)
    })
    await run('hub-runs', 'the hub answers from inside its unit', { needs: ['hub-administrator'] }, async () => {
        await enable(HUB, unitText)
        await healthy(fleet)
        // The journal may be a moment behind the hub.
        await until('the hub to say where it listens', 15, async () =>
            /the hub listens on/.test((await fleet.root(['journalctl', '--no-pager', '-u', HUB, '-n', '20'])).text))
    })
    await run('hub-hardened', 'the hub\'s limits hold: one folder to write in, no home folders, no devices', { needs: ['hub-runs'] }, async () => {
        const seen = await show(HUB, 'User', 'NoNewPrivileges', 'ProtectSystem', 'ProtectHome', 'PrivateDevices', 'PrivateTmp',
            'CapabilityBoundingSet', 'MainPID')
        assert.deepEqual({ ...seen, MainPID: '' }, {
            User: 'tether-hub', NoNewPrivileges: 'yes', ProtectSystem: 'strict', ProtectHome: 'yes',
            PrivateDevices: 'yes', PrivateTmp: 'yes', CapabilityBoundingSet: '', MainPID: '',
        })
        const inside = command => fleet.root(['nsenter', '-t', seen.MainPID, '-m', '--', 'sh', '-c', command], { status: null })
        for (const folder of ['/etc', '/usr/local/bin', '/var/lib', '/opt']) {
            const tried = await inside(`touch ${folder}/fleet-check`)
            assert.match(tried.text, /Read-only file system/, `${folder}: ${tried.text}`)
        }
        assert.equal((await inside('touch /var/lib/tether-hub/fleet-check && rm /var/lib/tether-hub/fleet-check')).status, 0, 'its own folder')
        assert.equal((await inside('ls -A /home /root')).stdout.replace(/\/(home|root):|\s/g, ''), '', 'home folders are visible')
        assert.notEqual((await inside('test -e /dev/kvm')).status, 0, '/dev/kvm is visible')
        const status = await fleet.root(['cat', `/proc/${seen.MainPID}/status`])
        assert.match(status.stdout, /^CapEff:\s+0+$/m)
        assert.match(status.stdout, /^Seccomp:\s+2$/m)
        return 'read-only outside /var/lib/tether-hub, /home and /root empty, no /dev/kvm, no capability, a system call filter'
    })
    await run('tokens', 'the hub gives out its tokens', { needs: ['hub-runs'] }, async () => {
        await fleet.signIn(EMAIL, password)
        fleet.hostTokens = []
        for (let slot = 1; slot <= slots; slot++) fleet.hostTokens.push(await fleet.addHost(`slot-${slot}`))
    })

    // --- The workers ---

    await run('workers-installed', 'the workers\' system unit is valid, and its first lines install it', { needs: ['programs'] }, async () => {
        unitText = (await fleet.run([fleet.programs.fleet, 'service', 'print', '--system', fleet.file],
            { env: { PATH: process.env.PATH, HOME: process.env.HOME, ANDROID_HOME: fleet.sdk, TETHER_ANDROID_AGENT_DEX: fleet.workerEnv.TETHER_ANDROID_AGENT_DEX } })).stdout
        await install(WORKERS, unitText)
    })
    await run('setup', 'doctor, setup, a baseline and check, as the account of the workers', { needs: ['workers-installed', 'tokens'] }, async () => {
        const { text } = await fleet.worker(['doctor', 'android', '--serve'])
        await fleet.root(['install', '-d', '-m', '0700', '-o', 'tether-fleet', '-g', 'tether-fleet', fleet.tokens])
        for (const [index, token] of fleet.hostTokens.entries()) await fleet.write(join(fleet.tokens, String(index + 1)), token)
        await fleet.setUp({ hub: fleet.origin, slots, abi })
        return text
    })
    await run('ready', `${slots} emulators start inside the unit and can be booked`, { needs: ['setup'] }, async () => {
        await enable(WORKERS, unitText)
        await fleet.ready(slots, 900)
        return measure(fleet)
    })
    await run('workers-hardened', 'the workers\' limits hold: of all devices they open /dev/kvm alone', { needs: ['ready'] }, async () => {
        const seen = await show(WORKERS, 'User', 'DevicePolicy', 'DeviceAllow', 'NoNewPrivileges', 'ProtectSystem', 'ProtectHome',
            'KillMode', 'CapabilityBoundingSet', 'ControlGroup', 'MainPID')
        const { ControlGroup, MainPID, ...rest } = seen
        assert.deepEqual(rest, {
            User: 'tether-fleet', DevicePolicy: 'closed', DeviceAllow: '/dev/kvm rw', NoNewPrivileges: 'yes',
            ProtectSystem: 'strict', ProtectHome: 'yes', KillMode: 'process', CapabilityBoundingSet: '',
        })
        // Root itself, moved into the unit's group, opens only what the group may.
        const open = (device, inside) => fleet.root(['sh', '-c',
            `${inside ? `echo $$ > /sys/fs/cgroup${ControlGroup}/cgroup.procs && ` : ''}exec 3<>${device}`], { status: null })
        assert.equal((await open('/dev/kvm', true)).status, 0, '/dev/kvm does not open inside')
        let other
        for (const device of ['/dev/net/tun', '/dev/fuse', '/dev/loop-control']) {
            if ((await open(device, false)).status === 0) { other = device; break }
        }
        assert.ok(other, 'this machine has no other device to try')
        const refused = await open(other, true)
        assert.match(refused.text, /not permitted/, `${other} opens inside: ${refused.text}`)
        const inside = command => fleet.root(['nsenter', '-t', MainPID, '-m', '--', 'sh', '-c', command], { status: null })
        assert.match((await inside('touch /etc/fleet-check')).text, /Read-only file system/)
        const security = await fleet.run(['systemd-analyze', 'security', '--no-pager', WORKERS], { status: null })
        return `/dev/kvm opens inside, ${other} does not; ${security.text.trim().split('\n').at(-1).trim()}`
    })

    // --- A lease, and what its app reaches ---

    await run('login', 'a customer signs in', { needs: ['tokens'] }, () => fleet.client(['login', fleet.origin]).then(() => ''))
    await run('build', 'the library takes the app', { needs: ['tokens'] }, async () => {
        writeFileSync(join(fleet.folder, 'sign-in.yaml'), customer.SIGN_IN)
        fleet.build = String((await fleet.json(fleet.client(['builds', 'upload', apk, '--json'], { token: fleet.writer }))).id)
        return `build ${fleet.build}`
    })
    await customer.lease(fleet, steps, { foreignApk, foreignAbi, needs: ['ready', 'login'] })
    await reach(fleet, steps, { slots, port })

    let released
    await run('released', 'the release takes the emulator and its folder, and the slot fills again', { needs: ['clean'] }, async () => {
        released = await fleet.slotOf('one')
        await fleet.client(['device', 'disconnect', 'one'])
        await until('the worker to end', 120, async () => (await fleet.record(released.slot)).generation !== released.generation)
        assert.equal(await fleet.emulator(released.device), null, 'its emulator still runs')
        // How long the neighbour takes to answer while the start uses every processor: the worker
        // ends a device that is silent for five looks in a row.
        let started = false
        let slowest = 0
        let silent = 0
        const other = released.slot === 1 ? 2 : 1
        const neighbour = slots > 1 && { slot: other, ...await fleet.record(other) }
        const asking = (async () => {
            while (neighbour && !started) {
                const began = Date.now()
                const answer = await fleet.shell(neighbour, 'su 0 iptables -w 5 -t raw -S >/dev/null; echo here').catch(() => '')
                if (!answer.endsWith('here')) silent++
                slowest = Math.max(slowest, (Date.now() - began) / 1000)
                await new Promise(resolve => setTimeout(resolve, 1000))
            }
        })()
        await fleet.ready(slots).finally(() => { started = true })
        await asking
        const next = await fleet.record(released.slot)
        assert.notEqual(next.device, released.device)
        return `${released.device}, then ${next.device}` + (neighbour ? `\nthe neighbour took ${slowest.toFixed(1)} s at most to answer meanwhile, and did not answer ${silent} times` : '')
    })

    // --- The unit stops and starts ---

    await run('supervisor-killed', 'the supervisor is killed: systemd starts it again and the devices stay', { needs: ['ready'] }, async () => {
        const before = (await fleet.status()).pid
        const kept = await fleet.record(1)
        await fleet.root(['kill', '-KILL', String(before)])
        const after = await until('another supervisor', 60, async () => {
            const { running, pid } = await fleet.status()
            return running && pid !== before && pid
        })
        await fleet.ready(slots, 120)
        assert.equal((await fleet.record(1)).generation, kept.generation, 'the worker was replaced')
        return `supervisor ${before}, then ${after}`
    })
    await run('stopped', 'systemctl stop drains: no emulator and no folder of a device is left', { needs: ['ready'] }, async () => {
        await fleet.root(['systemctl', 'stop', WORKERS], { seconds: 600 })
        const { Result, ActiveState } = await show(WORKERS, 'Result', 'ActiveState')
        assert.deepEqual([Result, ActiveState], ['success', 'inactive'])
        const note = await nothingRuns(fleet, 'tether-fleet')
        for (let slot = 1; slot <= slots; slot++) {
            assert.ok(!await fleet.exists(join(fleet.state, `slots/${slot}/daemon/FleetWorld`)), `slot ${slot} left its FleetWorld`)
        }
        return note
    })
    await run('blocked', 'a device leased without a network is kept off by the emulator itself', { needs: ['stopped'] }, async () => {
        assert.ok(liveTest, 'the live test was not built')
        const world = join(fleet.folder, 'live')
        for (const folder of [world, join(world, 'avd'), join(fleet.logs, 'blocked')]) mkdirSync(folder, { mode: 0o700 })
        // Another address of this machine stands for everything outside the device.
        const address = Object.values(networkInterfaces()).flat().find(entry => entry.family === 'IPv4' && !entry.internal)?.address
        assert.ok(address, 'this machine has no address besides its loopback')
        const outside = createServer(socket => socket.on('error', () => {}).end())
        await new Promise((resolve, reject) => outside.once('error', reject).listen(0, address, resolve))
        const { text } = await fleet.run([liveTest, '--ignored', '--nocapture'], {
            seconds: 600,
            env: {
                HOME: process.env.HOME, PATH: process.env.PATH, LANG: 'C.UTF-8', ANDROID_HOME: fleet.sdk, ANDROID_AVD_HOME: join(world, 'avd'),
                TETHER_LIVE_WORLD: world, TETHER_LIVE_APK: apk, TETHER_LIVE_DEX: process.env.CHECK_DEX,
                TETHER_EMULATOR_AVD: `TetherTest-Fleet-CI-${randomUUID()}`, TETHER_EMULATOR_CONSOLE_PORT: '5670', TETHER_EMULATOR_GRPC_PORT: '8670',
                TETHER_LIVE_BLOCK_NETWORK: '1', TETHER_LIVE_EVIDENCE: join(fleet.logs, 'blocked'),
                TETHER_LIVE_OUTSIDE: `${address}:${outside.address().port}`,
            },
        }).finally(() => outside.close())
        assert.match(text, /isolation: Machine/)
        assert.match(text, /test result: ok\. 1 passed/)
        return 'isolation: Machine; Metro\'s port, other ports and adbd stay closed over Wi-Fi and mobile data, and so does the machine\'s own address'
    })
    await run('started', 'systemctl start fills the slots again', { needs: ['stopped'] }, async () => {
        await fleet.root(['systemctl', 'start', WORKERS])
        await fleet.ready(slots, 900)
        return `starts took ${fleet.starts.join(', ')} s`
    })
    await run('removed', 'without the units nothing runs any more, and the state is still there', { needs: ['hub-installed', 'workers-installed'] }, async () => {
        for (const unit of [WORKERS, HUB]) {
            await fleet.root(['systemctl', 'disable', '--now', unit], { seconds: 600 })
            await fleet.root(['rm', join(UNITS, unit)])
        }
        await fleet.root(['systemctl', 'daemon-reload'])
        const notes = []
        for (const name of ['tether-fleet', 'tether-hub']) notes.push(`${name}: ${await nothingRuns(fleet, name)}`)
        assert.ok(await fleet.exists(fleet.pool) && await fleet.exists('/var/lib/tether-hub/hub.json'))
        return notes.join('\n')
    })
}

/// No emulator, worker or adb server of the account is left at once, and the emulator program's
/// own helpers are gone within the 20 seconds its watchdog takes at most.
async function nothingRuns(fleet, account) {
    const began = Date.now()
    const left = async () => (await fleet.run(['ps', '-o', 'args=', '-ww', '-u', account], { status: null }))
        .stdout.split('\n').map(line => line.trim()).filter(Boolean)
    const helpers = await left()
    const others = helpers.filter(line => !emulatorHelper(line))
    assert.deepEqual(others, [], `a process of ${account} is left`)
    if (!helpers.length) return 'no process is left'
    await until(`the emulator's helpers to end (${helpers.join('; ')})`, 25, async () => !(await left()).length, 250)
    return `no process is left; ${helpers.length} helpers of the emulator ended ${((Date.now() - began) / 1000).toFixed(1)} s later:\n${helpers.join('\n')}`
}

/// From the app's own user on a leased device: the neighbour's ports, the machine's, and its own
/// adb daemon. Each closed door is also tried with the rules taken away, to show that the probe
/// would have seen it open.
export async function reach(fleet, steps, { slots, port }) {
    const run = steps.run.bind(steps)
    const listeners = []
    const accepted = { 9999: 0, 8081: 0 }
    let mine, neighbour
    const inApp = command => fleet.shell(mine, `run-as ${APP} sh -c '${command}'`)
    /// Whether the app's connection was accepted; toybox says so with its exit status.
    const opens = async (host, to) => (await inApp(`echo hello | nc -w 3 ${host} ${to} >/dev/null 2>&1; echo status $?`)).endsWith('status 0')
    /// Whether something that listens on the machine's loopback heard the app.
    const arrives = async (host, to) => {
        const before = accepted[to]
        await inApp(`echo hello | nc -w 3 ${host} ${to}; true`)
        return accepted[to] > before
    }
    const takeRulesAway = () => fleet.shell(mine, 'su 0 sh -c \'for t in iptables ip6tables; do $t -w 5 -t raw -F OUTPUT; $t -w 5 -t raw -F PREROUTING; done; echo gone\'')
    const closedAgain = () => until('the worker to set the rules again', 60, async () => !await arrives('10.0.2.2', 9999))

    await run('reach-setup', 'the app is a user of its own, and reaches what is meant to be open', { needs: ['typed'] }, async () => {
        mine = await fleet.slotOf('one')
        for (const [to, hosts] of [[9999, ['127.0.0.1', '::1']], [8081, ['127.0.0.1']]]) {
            for (const host of hosts) {
                await new Promise((resolve, reject) => {
                    const server = createServer(socket => { accepted[to]++; socket.on('error', () => {}).end('hello\n') })
                    listeners.push(server.on('error', reject).listen(to, host, resolve))
                })
            }
        }
        const who = await inApp('id')
        assert.match(who, /uid=1\d{4}\(u0_a\d+\)/, who)
        const began = Date.now()
        try {
            await until('port 8081, which is meant to be open', 30, () => arrives('10.0.2.2', 8081))
        } catch (error) {
            const said = await inApp('echo hello | nc -w 3 10.0.2.2 8081; echo status $?')
            const network = await fleet.shell(mine, 'ip -o addr; ip rule; ip route show table all; for t in iptables ip6tables; do su 0 $t -w 5 -t raw -S; done')
            throw new Error(`${error.message}\nnc: ${said}\n${network}`)
        }
        return `${who}\nport 8081 open after ${Math.round((Date.now() - began) / 1000)} s`
    })
    const doors = async () => {
        const found = {}
        for (const host of ['10.0.2.2', 'fec0::2']) found[`${host}:9999`] = await arrives(host, 9999)
        for (const host of ['127.0.0.1', '::1']) found[`its own adbd, ${host}:5555`] = await opens(host, 5555)
        if (neighbour) {
            for (const kind of ['console', 'adb', 'grpc']) found[`the neighbour's ${kind}, 10.0.2.2`] = await opens('10.0.2.2', neighbour[kind])
        }
        return found
    }
    const words = found => Object.entries(found).map(([door, open]) => `${door} ${open ? 'open' : 'closed'}`).join('\n')

    await run('reach-closed', 'an app reaches neither the machine\'s loopback nor the next emulator nor its own adbd', { needs: ['reach-setup'] }, async () => {
        if (slots > 1) {
            const other = await fleet.record(mine.slot === 1 ? 2 : 1)
            neighbour = await fleet.emulator(other.device)
            assert.ok(neighbour?.console && neighbour.grpc, 'no neighbour runs')
        }
        const found = await doors()
        assert.ok(!Object.values(found).includes(true), words(found))
        return words(found)
    })
    await run('reach-probe', 'without the rules in Android the same probe gets through, and the worker closes them again', { needs: ['reach-closed'] }, async () => {
        assert.match(await takeRulesAway(), /gone/)
        const found = await doors()
        const began = Date.now()
        await closedAgain()
        assert.ok(found['10.0.2.2:9999'], `the probe does not see an open port:\n${words(found)}`)
        return `${words(found)}\nclosed again after ${Math.round((Date.now() - began) / 1000)} s`
    })
    await run('reach-firewall', 'with the firewall table the machine itself refuses its loopback without those rules, and leases go on', { needs: ['reach-probe'] }, async () => {
        const table = join(fleet.folder, 'fleet.nft')
        writeFileSync(table, firewallTable(readFileSync(GUIDE, 'utf8'), [port]) + '\n')
        await fleet.root(['nft', '-f', table])
        assert.match(await takeRulesAway(), /gone/)
        const before = accepted[9999]
        const found = await doors()
        assert.equal(accepted[9999], before, words(found))
        // The machine's own users are not concerned.
        const direct = await capture(['bash', '-c', 'exec 3<>/dev/tcp/127.0.0.1/9999'])
        assert.equal(direct.status, 0, 'the table also stops other users')
        await fleet.device('one', ['elements'])
        await customer.runFlow(fleet, 'one', join(fleet.folder, 'sign-in.yaml'))
        await fleet.ready(slots - 1, 60)
        // The table lets the workers' account reach every emulator's ports, as the worker has to.
        return `${words(found)}\na flow still passes; the emulators' own ports are the business of the rules in Android`
    })
    for (const server of listeners) server.close()
}

/// Takes away what this check made. run.sh starts only on a machine that had none of it.
async function removeAll(fleet) {
    const quiet = { status: null, seconds: 300 }
    await fleet.client(['device', 'disconnect', '--all'], quiet)
    for (const unit of [WORKERS, HUB]) {
        await fleet.root(['systemctl', 'disable', '--now', unit], quiet)
        await fleet.root(['rm', '-f', join(UNITS, unit)], quiet)
    }
    await fleet.root(['systemctl', 'daemon-reload'], quiet)
    await fleet.root(['nft', 'delete', 'table', 'inet', 'tether_fleet'], quiet)
    for (const name of ['tether-fleet', 'tether-hub']) {
        await fleet.root(['pkill', '-KILL', '-u', name], quiet)
        await fleet.root(['userdel', name], quiet)
        await fleet.root(['rm', '-rf', join('/var/lib', name), join(PROGRAMS, name)], quiet)
    }
    await fleet.root(['rm', '-rf', SHARED], quiet)
}
