// The live screen of an emulator on a Linux machine, on a real one: a hub, the supervisor of the
// workers with "screen" in limits.offer, and a program that holds the device, watches it as H.264
// and as JPEG, touches it with one finger and with two, turns it and gives it back in the middle of
// a drag. It changes nothing outside a private folder in your home folder, which it deletes.
//
//   CHECK_HUB=…/tether-hub CHECK_FLEET=…/tether-fleet CHECK_DEX=…/TetherAndroidAgent.dex \
//     node Scripts/fixtures/fleet-live-screen/check.mjs
//
// It needs Linux with /dev/kvm open to your account, Node 22.18 or newer, ffmpeg, 16 GB of memory
// and an Android SDK (ANDROID_HOME) with platform-tools, emulator and the image
// system-images;android-35;google_apis;<x86_64 or arm64-v8a>. CHECK_OUT names a folder for the logs
// and pictures (default: build/fleet-live-screen); tokens are never written there.
import { intervals, rendered, rendering } from './timing.mjs'
import assert from 'node:assert/strict'
import { execFile, execFileSync, spawn } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { cpus } from 'node:os'
import { join, resolve } from 'node:path'
import { promisify } from 'node:util'
import { attach } from '../../../Fleet/Client/device.ts'
import { bookingId, fleetClient } from '../../../Fleet/Client/fleet.ts'
import { compare, jpegSize, pause, Screen, units } from './screen.mjs'

const run = promisify(execFile)
const file = name => {
    const path = process.env[name]
    if (!path || !existsSync(path)) throw new Error(`${name} does not name a file.`)
    return resolve(path)
}
const [hub, fleet, dex] = ['CHECK_HUB', 'CHECK_FLEET', 'CHECK_DEX'].map(file)
const sdk = process.env.ANDROID_HOME
if (process.platform !== 'linux' || !sdk) throw new Error('This check needs Linux and ANDROID_HOME.')
const out = resolve(process.env.CHECK_OUT || 'build/fleet-live-screen')
mkdirSync(out, { recursive: true })
// Not in /tmp, which may keep no extended attributes. Short, because adb's socket is in it.
const folder = mkdtempSync(join(process.env.HOME, '.live-'))
const [pool, state, tokens, workers] = ['pool', 'state', 'tokens', 'workers.json'].map(name => join(folder, name))
const origin = 'http://127.0.0.1:48641'
const abi = process.arch === 'arm64' ? 'arm64-v8a' : 'x86_64'
const env = {
    HOME: folder, PATH: '/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin', LANG: 'C.UTF-8',
    ANDROID_HOME: sdk, TETHER_ANDROID_AGENT_DEX: dex,
}
const secrets = []
const secret = text => { secrets.push(text); return text }
const clean = text => secrets.reduce((left, one) => left.replaceAll(one, '(secret)'), text)
const lines = []
const say = line => {
    lines.push(clean(line))
    console.log(lines.at(-1))
}
const step = async (name, work) => {
    const began = performance.now()
    const said = await work()
    say(`ok    ${name} (${((performance.now() - began) / 1000).toFixed(1)} s)${said ? `: ${said}` : ''}`)
}
const until = async (what, seconds, look) => {
    for (const limit = Date.now() + seconds * 1000; ;) {
        let reason
        try {
            const found = await look()
            if (found) return found
        } catch (error) {
            reason = error
        }
        if (Date.now() > limit) throw new Error(`${what} took more than ${seconds} s`, { cause: reason })
        await pause(500)
    }
}
const command = async (program, ...args) => {
    try {
        return (await run(program, args, { env, timeout: 120_000 })).stdout
    } catch ({ message, stdout }) {
        throw new Error(`${message}\n${stdout ?? ''}`)
    }
}

const children = []
function start(name, program, ...args) {
    const log = openSync(join(folder, `${name}.log`), 'a', 0o600)
    const child = spawn(program, args, { env, stdio: ['ignore', log, log] })
    closeSync(log)
    child.gone = new Promise(resolve => { child.once('exit', resolve).once('error', resolve) })
    children.push(child)
    return child
}

/// The emulator's process and its console port.
function emulator() {
    for (const pid of readdirSync('/proc').filter(name => /^\d+$/.test(name))) {
        let args
        try { args = readFileSync(`/proc/${pid}/cmdline`, 'utf8').split('\0') } catch { continue }
        if (!args[0].includes('qemu-system') || !args.some(arg => arg.startsWith('@') || arg === '-avd')) continue
        const at = args.findIndex(arg => arg === '-port' || arg === '-ports')
        const port = Number(args[at + 1]?.split(',')[0])
        const mine = readFileSync(`/proc/${pid}/environ`, 'utf8').includes(folder)
        if (at > 0 && mine) return { pid, port, gpu: args.includes('-gpu') ? args[args.indexOf('-gpu') + 1] : null }
    }
    throw new Error('no emulator of this check runs')
}
const adb = (...args) => {
    const { port } = emulator()
    return [join(sdk, 'platform-tools/adb'), '-L', `localfilesystem:${join(state, 'slots/1/daemon/FleetWorld/adb.sock')}`,
        '-s', `emulator-${port}`, ...args]
}
/// The activity in front, without the numbers that Android gives it.
const resumed = async () => {
    const [program, ...args] = adb('exec-out', 'dumpsys activity activities 2>/dev/null | grep -m1 topResumedActivity')
    const said = await command(program, ...args)
    return said.match(/ u0 (\S+)/)?.[1] ?? assert.fail(`no activity in front: ${said}`)
}
/// What Android has in front and how it holds the screen, for the log of a failed step.
const front = async () => {
    const [program, ...args] = adb('exec-out', 'dumpsys activity activities 2>/dev/null | grep -m1 topResumedActivity; ' +
        "dumpsys window displays | grep -E 'Display: |mCurrentRotation|mUserRotation|mLastOrientation|mCurrentFocus|mDisplayFrozen'")
    return (await command(program, ...args)).trim().replace(/\s+/g, ' ')
}
/// Seconds of processor time a process has used.
const processor = pid => {
    const fields = readFileSync(`/proc/${pid}/stat`, 'utf8').replace(/^.*\) /, '').split(' ')
    return (Number(fields[11]) + Number(fields[12])) / 100
}
// Sample only the emulator started by this check. A thread can end between the two reads.
function threads(pid) {
    const sample = new Map()
    for (const id of readdirSync(`/proc/${pid}/task`)) {
        const task = `${pid}/task/${id}`
        try {
            const name = readFileSync(`/proc/${task}/comm`, 'utf8').trim()
            sample.set(id, { name, used: processor(task) })
        } catch (error) {
            if (error.code !== 'ENOENT' && error.code !== 'ESRCH') throw error
        }
    }
    return sample
}

const [WIDE, HIGH] = [90, 200]
/// A small grey copy of the last picture in `data`, however it is encoded.
function small(data, codec, name, turn = '') {
    const format = { jpeg: 'mjpeg', png: 'png_pipe', h264: 'h264' }[codec]
    const ffmpeg = (...args) => execFileSync('ffmpeg', ['-v', 'error', '-f', format, '-i', '-', ...args],
        { input: data, maxBuffer: 1 << 28 })
    if (name) writeFileSync(join(out, `${name}.${codec === 'jpeg' ? 'jpg' : 'h264'}`), data)
    const grey = ffmpeg('-vf', `${turn}scale=${WIDE}:${HIGH},format=gray`, '-f', 'rawvideo', '-')
    return grey.subarray(-WIDE * HIGH)
}
/// What a viewer of this socket sees now.
function shown(screen, name) {
    const last = screen.pictures.at(-1)
    if (last.codec === 'jpeg') return small(last.data, 'jpeg', name)
    const key = screen.pictures.findLastIndex(one => one.key)
    return small(Buffer.concat(screen.pictures.slice(key).map(one => one.data)), 'h264', name)
}
/// What the device itself shows, whatever this socket sends, as its screen is built. `screencap`
/// gives a device that was turned to the left as the person holds it.
function captured({ turned = false } = {}) {
    const [program, ...args] = adb('exec-out', 'screencap -p')
    return small(execFileSync(program, args, { env, maxBuffer: 1 << 26, timeout: 30_000 }), 'png', undefined, turned ? 'transpose=1,' : '')
}
/// Until the screen stands still.
const still = async screen => {
    for (let count = -1, limit = Date.now() + 15_000; count !== screen.pictures.length && Date.now() < limit;) {
        count = screen.pictures.length
        await pause(1500)
    }
}
/// How far apart two pictures from one source are when the page moved between them. Two of a page
/// that stood still are 0.0 apart, and a short scroll of a mostly empty page only 1.9.
const MOVED = 1
const middle = values => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)]

// Decode after timing, without inventing frames to match a fixed playback rate.
function changed(pictures, from, swipes) {
    const index = pictures.slice(0, from).findLastIndex(one => one.key || one.codec === 'jpeg')
    if (index < 0) return null
    const data = pictures.slice(index)
    const grey = execFileSync('ffmpeg', ['-v', 'error', '-f', data[0].codec === 'jpeg' ? 'mjpeg' : 'h264',
        '-i', '-', '-vf', `scale=${WIDE}:${HIGH},format=gray`, '-fps_mode', 'passthrough', '-f', 'rawvideo', '-'],
        { input: Buffer.concat(data.map(one => one.data)), maxBuffer: 1 << 27 })
    const size = WIDE * HIGH
    assert.equal(grey.length, data.length * size)
    const frame = n => grey.subarray(n * size, (n + 1) * size)
    const changedAt = []
    for (let n = from - index; n < data.length; n++) {
        if (compare(frame(n - 1), frame(n)).apart > 0.5) changedAt.push(data[n].at)
    }
    const seen = swipes.flatMap(({ started, ended }) => {
        const first = changedAt.find(at => at >= started && at < ended)
        return first === undefined ? [] : [Math.round(first - started)]
    })
    return { unique: changedAt.length, seen }
}

let device
let screen
let failure
try {
    // --- A hub and one worker ---
    const password = secret(randomBytes(18).toString('hex'))
    let cookie = ''
    let token
    await step('a hub and a worker with a screen to offer', async () => {
        const passwordFile = join(folder, 'password')
        writeFileSync(passwordFile, `${password}\n`, { mode: 0o600 })
        await command(hub, 'init', '--yes', '--admin-email', 'admin@example.com', '--admin-password-file', passwordFile,
            '--listen', '127.0.0.1:48641', '--load-limit', 'off')
        start('hub', hub, 'serve')
        await until('the hub', 30, async () => (await fetch(`${origin}/healthz`)).ok)
        const account = async body => {
            const reply = await fetch(`${origin}/api/account`, {
                method: 'POST', headers: { origin, cookie, 'content-type': 'application/json' }, body: JSON.stringify(body),
            })
            if (!reply.ok) throw new Error(`account ${body.action}: ${reply.status}`)
            cookie = reply.headers.get('set-cookie')?.split(';')[0] ?? cookie
            return reply.json()
        }
        await account({ action: 'sign_in', email: 'admin@example.com', password })
        token = secret((await account({ action: 'token', name: 'Watcher', host: false, write: false, devices: true })).token)
        const added = await command(hub, 'host', 'add', 'live')
        const host = secret(/^ {2}(thub_host_[\w-]{43})$/m.exec(added)?.[1])
        assert.ok(host, 'host add printed no token')
        mkdirSync(tokens, { mode: 0o700 })
        writeFileSync(join(tokens, '1'), host, { mode: 0o600 })
        writeFileSync(workers, JSON.stringify({
            version: 1, hub: origin, pool, state, tokens,
            limits: {
                total: 1, ios: 0, android: 1, boots: 1, reserve_gb: 6, android_gb: 4, free_disk_gb: 5, drain_grace: '1m',
                approve: ['launch_app'], offer: ['screen'],
            },
            targets: [{ baseline: 'pixel@1', ready: 1, started: 1 }],
        }), { mode: 0o600 })
        await command(fleet, 'worker', 'setup', workers)
        await command(fleet, 'baseline', 'create', pool, 'pixel@1', '--android', `${process.env.CHECK_PROFILE || 'phone'}@system-images/android-35/google_apis/${abi}/`)
        const { problems } = JSON.parse(await command(fleet, 'worker', 'check', workers, '--json'))
        assert.deepEqual(problems, [])
        const lines = JSON.parse(await command(fleet, 'doctor', 'android', '--serve', '--json')).android
        assert.equal(lines.find(line => line.id === 'serve_helper')?.status, 'ok')
        start('supervisor', fleet, 'worker', 'run', workers, '--json')
    })

    const client = fleetClient(origin, token)
    const id = bookingId()
    await step('its row lists screen and screen_h264, and a program holds it', async () => {
        const wanted = { platform: 'android', capabilities: 'screen,screen_h264' }
        await until('a started device', 600, async () => (await client.devices(wanted)).length)
        let booking = await client.create(id, { match: wanted, leaseSeconds: 900, waitSeconds: 120 })
        while (booking.status === 'pending' || booking.status === 'preparing') booking = await client.waitForBooking(id, 5)
        assert.equal(booking.status, 'reserved')
        device = await attach(origin, token, id, booking)
        for (const [tool, args] of [['boot_device'], ['launch_app', { bundle_id: 'com.android.settings' }]]) {
            const done = await device.call(tool, args)
            assert.equal(done.status, 'done', `${tool}: ${JSON.stringify(done)}`)
        }
    })

    // Report the selected driver independently of the command line. Names only, never paths.
    if (process.env.GITHUB_EVENT_NAME === 'workflow_dispatch') {
        const { pid, gpu } = emulator()
        const release = readFileSync(join(sdk, 'emulator/source.properties'), 'utf8').match(/Pkg.Revision\s*=\s*([\d.]+)/)?.[1]
        const maps = readFileSync(`/proc/${pid}/maps`, 'utf8')
        const libraries = [...new Set(maps.split('\n').map(line => line.split('/').at(-1))
            .filter(name => /^(lib|vk_)[\w.-]*(vulkan|swiftshader|lvp|lavapipe|angle|gles|egl)[\w.-]*\.so/i.test(name)))]
        const info = await command(...adb('exec-out',
            "dumpsys gfxinfo com.android.settings | grep -i 'Pipeline='; cmd gpu vkjson | grep -i deviceName | head -c 160; nproc; wm size; wm density"))
        const features = readFileSync(join(sdk, 'emulator/lib/advancedFeatures.ini'), 'utf8')
            .split('\n').filter(s => /^(AsyncComposeSupport|HostComposition|Vulkan|GLAsyncSwap)\s*=/.test(s))
        say('      renderer ' + JSON.stringify({ release, gpu, features, profile: process.env.CHECK_PROFILE, libraries }))
        say('      renderer ' + info.trim().split('\n').reverse().join(', '))
    }

    let cachedOffset
    const scroll = async () => {
        const { pid } = emulator()
        const gfx = async suffix => rendered(await command(...adb('exec-out', 'dumpsys gfxinfo com.android.settings' + suffix)))
        await gfx(' reset')
        const before = threads(pid)
        const [began, used, from] = [performance.now(), processor(pid), screen.pictures.length]
        const answers = []
        const delays = []
        const swipes = []
        for (let round = 0; round < 6; round++) {
            const [low, high] = round % 2 ? [0.35, 0.75] : [0.75, 0.35]
            const touched = performance.now()
            const seen = screen.pictures.length
            answers.push(...await screen.drag([0.5, low], [0.5, high]))
            await screen.until('a picture of the scroll', 10, () => screen.pictures.length > seen)
            delays.push(screen.pictures[seen].at - touched)
            await pause(400)
            swipes.push({ started: touched, ended: performance.now() })
        }
        const seconds = (performance.now() - began) / 1000
        const during = screen.pictures.slice(from)
        const emulatorCpu = (processor(pid) - used) / seconds
        const busy = [...threads(pid)].map(([id, { name, used }]) =>
            [name, Math.round(100 * (used - (before.get(id)?.used ?? 0)) / seconds)])
            .sort((a, b) => b[1] - a[1]).slice(0, 12)
        say('      busy threads (% of one CPU) ' + JSON.stringify(busy))
        const stats = await command(...adb('exec-out', 'dumpsys gfxinfo com.android.settings framestats'))
        const frames = rendered(stats)
        const visible = process.env.GITHUB_EVENT_NAME === 'workflow_dispatch'
            ? changed(screen.pictures.slice(0, from + during.length), from, swipes) : undefined
        const jpegMs = cachedOffset && during.length ? Math.round(middle(during.map(frame =>
            frame.at - frame.micros / 1000 - cachedOffset))) : undefined
        say('      scroll ' + JSON.stringify({ codec: screen.hello.codec, ...intervals(during, seconds), ...visible, jpegMs,
            ...rendering(stats), seconds: +seconds.toFixed(2),
            appFrames: frames, pictures: during.length, emulatorCpu: +emulatorCpu.toFixed(2) }))
        if (process.env.GITHUB_EVENT_NAME === 'workflow_dispatch') {
            const cpu = await command(...adb('exec-out', 'dumpsys cpuinfo'))
            const system = [...cpu.matchAll(/^\s*([\d.]+)% \d+\/(com\.android\.settings|mediaserver|media\.swcodec|dex2oat\w*|surfaceflinger|app_process\w*|system_server|com\.google\.android\.gms|com\.android\.systemui|installd):/gm)]
                .map(([, percentage, name]) => [name, +percentage])
            say('      busy threads guest ' + JSON.stringify(system.slice(0, 9)))
        }
        const numbers = `${(during.length / seconds).toFixed(1)} pictures a second, ` +
            `${Math.round(during.reduce((sum, one) => sum + one.data.length, 0) / 1024 / seconds)} KiB/s, ` +
            `a touch is answered in ${middle(answers).toFixed(0)} ms (slowest ${Math.max(...answers).toFixed(0)}), ` +
            `a picture after ${middle(delays).toFixed(0)} ms, ` +
            `the emulator uses ${emulatorCpu.toFixed(1)} of ${cpus().length} processors`
        return numbers
    }
    const calibrate = async () => {
        cachedOffset = undefined
        if (screen.hello.codec === 'jpeg') {
            const samples = []
            for (let j = 0; j < 3; j++) {
                const index = screen.pictures.length
                await screen.accepted({ type: 'keyframe' })
                const echo = await screen.until('a cached JPEG', 5, () => screen.pictures[index])
                samples.push(echo.at - echo.micros / 1000)
            }
            cachedOffset = Math.min(...samples)
        }
    }
    if (process.env.CHECK_PROFILE) {
        await step('scroll with the dashboard codec on the first screen', async () => {
            screen = await Screen.open(origin, token, id, '?codec=jpeg&fps=15')
            await screen.until('a first JPEG', 15, () => screen.pictures.length)
            await still(screen)
            await calibrate()
            const numbers = await scroll()
            await still(screen)
            assert.ok(compare(shown(screen), captured()).apart < 6)
            cachedOffset = undefined
            screen.close()
            await until('the first socket to close', 10, () => screen.closed)
            return numbers
        })
    }

    // --- H.264 ---
    let upright
    const portrait = []
    await step('H.264: whole pictures, a key picture first and one on request', async () => {
        screen = await until('the H.264 socket', 20, () => Screen.open(origin, token, id))
        const { codec, width, height, orientation, fingers } = screen.hello
        assert.deepEqual([codec, orientation, fingers], ['h264', 'portrait', 5])
        assert.ok(width < height && height <= 1280, `${width} × ${height}`)
        portrait.push(width, height)
        await screen.until('the first picture', 15, () => screen.pictures.length)
        const [first] = screen.pictures
        assert.ok(first.key)
        assert.deepEqual([7, 8, 5].filter(unit => !units(first.data).includes(unit)), [])
        await still(screen)
        const before = screen.pictures.length
        await screen.accepted({ type: 'keyframe' })
        await screen.until('a key picture on request', 10, () => screen.pictures.slice(before).some(one => one.key))
        upright = shown(screen, 'portrait')
        const { spread } = compare(upright, upright)
        assert.ok(spread > 3, `a picture of one colour (${spread.toFixed(1)})`)
        return `${width} × ${height}`
    })

    await step('one finger scrolls, and the pictures follow', async () => {
        const numbers = await scroll()
        await screen.drag([0.5, 0.8], [0.5, 0.2])
        await still(screen)
        const scrolled = shown(screen, 'scrolled')
        const { apart } = compare(scrolled, upright)
        assert.ok(apart > MOVED, `the screen did not scroll (${apart.toFixed(1)})`)
        const behind = compare(scrolled, captured()).apart
        assert.ok(behind < 6, `the last picture is ${behind.toFixed(1)} apart from what the device shows`)
        return `${numbers}, the page moved by ${apart.toFixed(1)}, the last picture is ${behind.toFixed(1)} apart from what the device shows`
    })

    await step('two fingers are down at once', async () => {
        const [program, ...args] = adb('exec-out', 'timeout 8 getevent -lt')
        const watched = spawn(program, args, { env, stdio: ['ignore', 'pipe', 'ignore'] })
        let events = ''
        watched.stdout.setEncoding('utf8').on('data', text => { events += text })
        const over = new Promise(resolve => { watched.once('close', resolve) })
        await pause(1500)
        const before = await resumed()
        // Along the list, not across it: a finger that stays on its row clicks it and opens a page.
        await screen.touch('begin', [0.4, 0.4], [0.6, 0.6])
        for (let moved = 1; moved <= 5; moved++) await screen.touch('move', [0.4, 0.4 - moved * 0.03], [0.6, 0.6 - moved * 0.03])
        await screen.touch('end', [0.4, 0.25], [0.6, 0.45])
        await over
        writeFileSync(join(out, 'touches.txt'), events)
        const ids = [...events.matchAll(/ABS_MT_TRACKING_ID\s+([0-9a-f]+)/g)].map(([, id]) => id)
        const firstUp = ids.indexOf('ffffffff')
        assert.ok(firstUp >= 2, `${firstUp} fingers went down before one went up`)
        assert.equal(ids.filter(one => one === 'ffffffff').length, 2)
        assert.equal(await resumed(), before, 'the fingers opened another page')
    })

    // --- Turning ---
    let turned
    await step('H.264 of a turned device stays as the screen is built', async () => {
        const turn = { type: 'orientation', orientation: 'landscape_left' }
        const { type, ms, message } = await screen.send(turn)
        if (type !== 'accepted') {
            say(`      the turn failed after ${ms.toFixed(0)} ms (${message}): ${await front()}`)
            await device.call('launch_app', { bundle_id: 'com.android.settings' })
            const again = await screen.send(turn)
            say(`      with the first page of Settings: ${again.type} after ${again.ms.toFixed(0)} ms: ${await front()}`)
            throw new Error('the device did not turn')
        }
        await screen.until('word of the turn', 15, () => screen.messages.find(one =>
            ['orientation', 'format'].includes(one.type) && one.orientation === 'landscape_left'))
        await still(screen)
        const format = screen.messages.findLast(one => one.type === 'format') ?? screen.hello
        assert.deepEqual([format.width, format.height], portrait)
        turned = shown(screen, 'turned')
        assert.ok(compare(turned, turned).spread > 3)
        return `turned in ${(ms / 1000).toFixed(1)} s: ${await front()}`
    })
    await step('a drag on a turned device goes where the picture shows it', async () => {
        const moved = []
        const itself = []
        const behind = []
        // The list may be at its end already, so the first drag may move nothing. The other two lead
        // away from the end.
        for (const [from, to] of [[0.8, 0.2], [0.2, 0.8], [0.2, 0.8]]) {
            const [before, own] = [shown(screen), captured({ turned: true })]
            await screen.drag([from, 0.5], [to, 0.5])
            await still(screen)
            const [after, now] = [shown(screen), captured({ turned: true })]
            moved.push(compare(after, before).apart)
            itself.push(compare(now, own).apart)
            behind.push(compare(before, own).apart, compare(after, now).apart)
        }
        const numbers = `the pictures moved by ${moved.map(one => one.toFixed(1))}, ` +
            `the device's own screen by ${itself.map(one => one.toFixed(1))}, ` +
            `and at rest they were ${behind.map(one => one.toFixed(1))} apart`
        assert.ok(Math.max(...itself) > MOVED, `the device did not scroll: ${numbers}`)
        const differ = Math.max(...moved.map((one, at) => Math.abs(one - itself[at])))
        assert.ok(Math.max(...moved) > MOVED && differ < MOVED && Math.max(...behind) < 6, numbers)
        turned = shown(screen, 'turned-scrolled')
        return numbers
    })

    // --- JPEG ---
    const reopen = async query => {
        screen.close()
        await until('the socket to close', 10, () => screen.closed)
        screen = await until('the next socket', 20, () => Screen.open(origin, token, id, query))
        await screen.until('a picture', 15, () => screen.pictures.length)
    }
    await step('JPEG shows the same as H.264, turned and upright', async () => {
        await reopen('?codec=jpeg&fps=10')
        assert.deepEqual([screen.hello.codec, screen.hello.orientation], ['jpeg', 'landscape_left'])
        await still(screen)
        assert.deepEqual(jpegSize(screen.pictures.at(-1).data), [screen.hello.width, screen.hello.height])
        const sideways = compare(shown(screen, 'turned'), turned).apart
        await screen.accepted({ type: 'orientation', orientation: 'portrait' })
        await screen.until('word of the turn back', 15, () => screen.messages.find(one => one.orientation === 'portrait'))
        await still(screen)
        const jpeg = shown(screen, 'upright')
        await reopen('')
        await still(screen)
        const back = compare(shown(screen, 'upright'), jpeg).apart
        assert.ok(sideways < 6 && back < 6, `apart by ${sideways.toFixed(1)} turned and ${back.toFixed(1)} upright`)
        return `apart by ${sideways.toFixed(1)} and ${back.toFixed(1)} of 255`
    })
    await step('JPEG comes no faster than asked, and a still screen sends nothing', async () => {
        await reopen('?codec=jpeg&fps=10')
        const from = screen.pictures.length
        const began = performance.now()
        for (let round = 0; round < 4; round++) await screen.drag([0.5, round % 2 ? 0.35 : 0.75], [0.5, round % 2 ? 0.75 : 0.35], 25)
        const came = screen.pictures.length - from
        const rate = came / ((performance.now() - began) / 1000)
        // How many a machine manages depends on its graphics; the limit does not.
        assert.ok(came >= 2 && rate <= 11, `${came} pictures, ${rate.toFixed(1)} a second`)
        await still(screen)
        const rest = screen.pictures.length
        await pause(3000)
        assert.ok(screen.pictures.length - rest <= 1, `${screen.pictures.length - rest} pictures of a still screen`)
        return `${rate.toFixed(1)} pictures a second`
    })

    // Repeat on the same display and load, including the speed the dashboard requests.
    if (process.env.GITHUB_EVENT_NAME === 'workflow_dispatch') {
        for (const query of ['?codec=jpeg&fps=15', '']) {
            await reopen(query)
            await still(screen)
            await calibrate()
            for (let i = 0; i < 3; i++) {
                await step('repeat the scroll with ' + screen.hello.codec, scroll)
            }
        }
    }

    // --- The end of the hold ---
    await step('the hold ends in the middle of a drag, and the next device is a new one', async () => {
        const before = emulator().pid
        await screen.touch('begin', [0.5, 0.5])
        await device.close()
        await until('the end of the screen', 20, () => screen.ended && screen.closed)
        assert.equal(screen.ended.code, 'hold_ended')
        await assert.rejects(Screen.open(origin, token, id))
        await until('the old emulator to end', 60, () => !existsSync(`/proc/${before}`))
        await until('the next device', 600, async () => (await client.devices({ platform: 'android', capabilities: 'screen' })).length)
        assert.notEqual(emulator().pid, before)
    })
} catch (error) {
    failure = error
    say(`FAIL  ${error.stack}${error.cause ? `\n${error.cause}` : ''}`)
    say(`      in front: ${await front().catch(({ message }) => message)}`)
    say(`      messages: ${JSON.stringify(screen?.messages.filter(one => one.type !== 'accepted').slice(-8))}`)
}
screen?.close()
await device?.close().catch(() => undefined)
for (const child of children.reverse()) {
    child.kill('SIGTERM')
    if (await Promise.race([child.gone.then(() => false), pause(120_000).then(() => true)])) child.kill('SIGKILL')
}
for (const name of readdirSync(folder, { recursive: true })) {
    if (!/\.log$|\/logs\/|\/(current|previous)\.[^/]*$/.test(`/${name}`)) continue
    try {
        writeFileSync(join(out, name.replaceAll('/', '_') + '.txt'), clean(readFileSync(join(folder, name), 'utf8')).slice(-1_000_000))
    } catch { /* a folder, or gone */ }
}
say(failure ? 'FAILED' : 'PASSED')
writeFileSync(join(out, 'steps.txt'), lines.join('\n') + '\n')
if (process.env.GITHUB_STEP_SUMMARY) writeFileSync(process.env.GITHUB_STEP_SUMMARY, '```\n' + lines.join('\n') + '\n```\n', { flag: 'a' })
rmSync(folder, { recursive: true, force: true })
process.exit(failure ? 1 : 0)
