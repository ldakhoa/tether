// The live screen of an emulator on a Linux machine, on a real one: a hub, the supervisor of the
// workers with "screen" in limits.offer, and a program that holds the device, watches it as H.264
// and as JPEG, touches it with one finger and with two, turns it and gives it back in the middle of
// a drag. It changes nothing outside a private folder in your home folder, which it deletes.
//
//   CHECK_HUB=…/tether-hub CHECK_FLEET=…/tether-fleet CHECK_DEX=…/TetherAndroidAgent.dex \
//     node Scripts/fixtures/fleet-live-screen/check.mjs
//
// It needs Linux with /dev/kvm open to your account, Node 22.18 or newer, ffmpeg, 16 GB of memory
// and an Android SDK (ANDROID_HOME) with platform-tools, emulator and an Android 35 image.
// Use the default variant for CHECK_AOSP=1. The usual package is
// system-images;android-35;google_apis;<x86_64 or arm64-v8a>. CHECK_OUT names a folder for the logs
// and pictures (default: build/fleet-live-screen); tokens are never written there.
// CHECK_SCROLL=1 times the first six gestures and repeats them on a warm device.
// CHECK_PROFILE selects the AVD profile. Run paired.sh to alternate two profiles.
import assert from 'node:assert/strict'
import { execFile, execFileSync, spawn } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { cpus, totalmem } from 'node:os'
import { join, resolve } from 'node:path'
import { promisify } from 'node:util'
import { checkCodec, checkDisplay, decodeMotion, describeChanges, scrollReport } from './timing.mjs'
import { attach } from '../../../Fleet/Client/device.ts'
import { bookingId, fleetClient } from '../../../Fleet/Client/fleet.ts'
import { compare, jpegSize, pause, picture, readAndroid, Screen, units } from './screen.mjs'
import { dashboard, pinEmulator } from './browser.mjs'
import { compareClients } from '../fleet-linux-worker/clients.mjs'

const run = promisify(execFile)
const measure = process.env.CHECK_SCROLL === '1'
const file = name => {
    const path = process.env[name]
    if (!path || !existsSync(path)) throw new Error(`${name} does not name a file.`)
    return resolve(path)
}
const [hub, fleet, dex] = ['CHECK_HUB', 'CHECK_FLEET', 'CHECK_DEX'].map(file)
const sdk = process.env.ANDROID_HOME
if (process.platform !== 'linux' || !sdk) throw new Error('This check needs Linux and ANDROID_HOME.')
if (measure && !existsSync('/dev/kvm')) throw new Error('Timed scrolls need KVM.')
const out = resolve(process.env.CHECK_OUT || 'build/fleet-live-screen')
mkdirSync(out, { recursive: true })
// Not in /tmp, which may keep no extended attributes. Short, because adb's socket is in it.
const folder = mkdtempSync(join(process.env.HOME, '.live-'))
const [pool, state, tokens, workers] = ['pool', 'state', 'tokens', 'workers.json'].map(name => join(folder, name))
const origin = 'http://127.0.0.1:48641'
const profile = process.env.CHECK_PROFILE || 'phone'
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
let guest
let holding = false
const adb = (...args) => {
    const { port } = guest()
    return [join(sdk, 'platform-tools/adb'), '-L', `localfilesystem:${join(state, 'slots/1/daemon/FleetWorld/adb.sock')}`,
        '-s', `emulator-${port}`, ...args]
}
// A failed command can include its arguments and the partial response.
const activity = async (query, remaining) => {
    const [program, ...args] = adb('exec-out', query)
    const { stdout } = await run(program, args, { env, timeout: remaining ? remaining() : 120_000 })
        .catch(() => { throw Error('activity unavailable') })
    guest()
    return stdout
}
/// The activity in front, without the numbers that Android gives it.
const resumed = async remaining => {
    const said = await activity('dumpsys activity activities 2>/dev/null | grep -m1 topResumedActivity', remaining)
    return said.match(/ u0 (\S+)/)?.[1] ?? assert.fail('no activity in front')
}
/// What Android has in front and how it holds the screen, for the log of a failed step.
const front = async () => {
    const said = await activity('dumpsys activity activities 2>/dev/null | grep -m1 topResumedActivity; ' +
        "dumpsys window displays | grep -E 'Display: |mCurrentRotation|mUserRotation|mLastOrientation|mCurrentFocus|mDisplayFrozen'")
    return said.trim().replace(/\s+/g, ' ')
}
/// Seconds of processor time a process has used.
const processor = pid => {
    const fields = readFileSync(`/proc/${pid}/stat`, 'utf8').replace(/^.*\) /, '').split(' ')
    return (Number(fields[11]) + Number(fields[12])) / 100
}

const [WIDE, HIGH] = [90, 200]
function greyArgs(codec, turn = '') {
    const input = typeof codec === 'string'
        ? ['-f', { jpeg: 'mjpeg', png: 'png_pipe', h264: 'h264' }[codec]]
        : ['-f', 'rawvideo', '-pixel_format', codec.format, '-video_size', codec.size]
    return ['-v', 'error', ...input, '-i', '-', '-vf', `${turn}scale=${WIDE}:${HIGH},format=gray`, '-f', 'rawvideo', '-']
}
/// A small grey copy of the last picture in `data`, however it is encoded.
function small(data, codec, name, turn = '') {
    if (name) writeFileSync(join(out, `${name}.${codec === 'jpeg' ? 'jpg' : 'h264'}`), data)
    const grey = execFileSync('ffmpeg', greyArgs(codec, turn), { input: data, maxBuffer: 1 << 28 })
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
function screencap() {
    const [program, ...args] = adb('exec-out', 'screencap -p')
    let png
    try {
        png = execFileSync(program, args, { env, maxBuffer: 1 << 26, timeout: 30_000, stdio: 'pipe' })
    } catch {
        throw Error('Android screenshot unavailable')
    }
    guest()
    return checkedPng(png)
}
function checkedPng(png) {
    assert.ok(png.subarray(1, 4).toString() === 'PNG' && png.subarray(-8, -4).toString() === 'IEND', 'incomplete Android screenshot')
    return png
}
function captured({ turned = false } = {}) {
    return small(screencap(), 'png', undefined, turned ? 'transpose=1,' : '')
}
// Do not block the receiving socket while sampling Android or a dashboard JPEG.
async function decode(data, codec, remaining, turn = '') {
    const task = run('ffmpeg', greyArgs(codec, turn), { encoding: 'buffer', maxBuffer: 1 << 28, timeout: remaining() })
    const sent = new Promise((resolve, reject) => {
        task.child.stdin.once('error', reject)
        task.child.stdin.end(data, resolve)
    })
    const [{ stdout }] = await Promise.all([task, sent])
    assert.equal(stdout.length, WIDE * HIGH, 'expected one complete picture')
    return stdout
}
const readDevice = remaining => readAndroid(adb, env, remaining)
async function captureAndroid(remaining, turn = '') {
    // Keep PNG compression on a busy emulator out of the 15 s comparison.
    const { input, pixels } = await readDevice(remaining)
    const image = await decode(pixels, input, remaining, turn)
    guest()
    return image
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

let device
let screen
let failure
try {
    if (measure) say(`      runner has ${cpus().length} logical processors and ${Math.floor(totalmem() / 2 ** 20)} MiB of memory`)
    // --- A hub and one worker ---
    const password = secret(randomBytes(18).toString('hex'))
    let cookie = ''
    let token
    await step('a hub and a worker with a screen to offer', async () => {
        const passwordFile = join(folder, 'password')
        writeFileSync(passwordFile, `${password}\n`, { mode: 0o600 })
        await command(hub, 'init', '--yes', '--admin-email', 'admin@example.com', '--admin-password-file', passwordFile,
            '--listen', '127.0.0.1:48641', '--load-limit', 'off')
        const page = process.env.CHECK_WEB ? ['--web-root', file('CHECK_WEB')] : []
        start('hub', hub, 'serve', ...page)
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
        const tag = process.env.CHECK_AOSP === '1' ? 'default' : 'google_apis'
        await command(fleet, 'baseline', 'create', pool, 'pixel@1', '--android', `${profile}@system-images/android-35/${tag}/${abi}/`)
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
        if (process.env.CHECK_EARLIER_CLIENT === '1') {
            const { sessionId, revision } = booking
            say(await compareClients(origin, token, { sessionId, revision, host: booking.device.host, bookingId: id }))
        }
        for (const [tool, args] of [['boot_device'], ['launch_app', { bundle_id: 'com.android.settings' }]]) {
            const done = await device.call(tool, args)
            assert.equal(done.status, 'done', `${tool}: ${JSON.stringify(done)}`)
            if (tool === 'boot_device') {
                guest = pinEmulator(emulator(), emulator, 'held')
                holding = true
            } else guest()
        }
    })

    // --- H.264 ---
    let upright
    const portrait = []
    await step('H.264: whole pictures, a key picture first and one on request', async () => {
        screen = await Screen.open(origin, token, id)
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

    if (measure || profile === 'phone-live') {
        const display = await command(...adb('exec-out', 'wm size; wm density'))
        checkDisplay(profile, display, guest().gpu)
    }
    const scroll = async (sample, query = '') => {
        const { pid, gpu } = guest()
        if (measure) await command(...adb('exec-out', 'dumpsys gfxinfo com.android.settings reset'))
        const [began, used, from] = [performance.now(), processor(pid), screen.pictures.length]
        const answers = []
        const delays = []
        const swipes = []
        for (let round = 0; round < 6; round++) {
            const [low, high] = round % 2 ? [0.35, 0.75] : [0.75, 0.35]
            const seen = screen.pictures.length
            const replies = await screen.drag([0.5, low], [0.5, high])
            const started = replies[0].sentAt
            answers.push(...replies.map(reply => reply.ms))
            await screen.until('a picture of the scroll', 10, () => screen.pictures.length > seen)
            delays.push(screen.pictures[seen].at - started)
            await pause(400)
            swipes.push({
                started, ended: performance.now(), begin: replies[0].at,
                moveSent: replies[1].sentAt, move: replies[1].at,
            })
        }
        const seconds = (performance.now() - began) / 1000
        const during = screen.pictures.slice(from)
        const emulatorCpu = (processor(pid) - used) / seconds
        guest()
        let changes = ''
        if (measure) {
            const stats = await command(...adb('exec-out', 'dumpsys gfxinfo com.android.settings'))
            guest()
            const pictures = screen.pictures.slice(0, from + during.length)
            const visible = decodeMotion({ query, hello: screen.hello, pictures }, from, swipes, WIDE, HIGH)
            const report = scrollReport({
                sample, codec: screen.hello.codec, profile, gpu, seconds, emulatorCpu, stats,
                pictures: during, swipes, visible,
            })
            say('      scroll ' + JSON.stringify(report))
            changes = describeChanges(report) + ', '
        }
        const numbers = `${(during.length / seconds).toFixed(1)} pictures a second, ` +
            `${Math.round(during.reduce((sum, one) => sum + one.data.length, 0) / 1024 / seconds)} KiB/s, ` +
            `a touch is answered in ${middle(answers).toFixed(0)} ms (slowest ${Math.max(...answers).toFixed(0)}), ` +
            changes + `median time to any picture ${middle(delays).toFixed(0)} ms, ` +
            `the emulator uses ${emulatorCpu.toFixed(1)} of ${cpus().length} processors`
        return numbers
    }
    await step('one finger scrolls, and the pictures follow', async () => {
        const numbers = await scroll('cold')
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
        const display = await front()
        assert.doesNotMatch(display, /Application (Not Responding|Error):/)
        return `turned in ${(ms / 1000).toFixed(1)} s: ${display}`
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
            const now = await screen.afterDrag(own, remaining => captureAndroid(remaining, 'transpose=1,'))
            const after = shown(screen)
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
        checkCodec(query, screen)
    }
    await step('JPEG shows the same as H.264, turned and upright', async () => {
        await reopen('?codec=jpeg&fps=10')
        assert.equal(screen.hello.orientation, 'landscape_left')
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
        const { count, moved } = await screen.checkIdle(screencap)
        return `${rate.toFixed(1)} pictures a second, ${count} at rest, Android changed during ${moved} samples`
    })

    // Repeat on the same display and load, including the speed the dashboard requests.
    if (measure) {
        for (const query of ['?codec=jpeg&fps=15', '']) {
            await reopen(query)
            await still(screen)
            for (let i = 1; i <= 3; i++) {
                await step('repeat the scroll with ' + screen.hello.codec, () => scroll(`warm-${i}`, query))
            }
            checkCodec(query, screen)
        }
    }

    // --- The end of the hold ---
    await step('the hold ends in the middle of a drag, and the next device is a new one', async () => {
        const before = guest().pid
        await screen.touch('begin', [0.5, 0.5])
        guest()
        holding = false
        await device.close()
        await until('the end of the screen', 20, () => screen.ended && screen.closed)
        assert.equal(screen.ended.code, 'hold_ended')
        await assert.rejects(Screen.open(origin, token, id))
        await until('the old emulator to end', 60, () => !existsSync(`/proc/${before}`))
        await until('the next device', 600, async () => (await client.devices({ platform: 'android', capabilities: 'screen' })).length)
        const next = emulator()
        assert.notEqual(next.pid, before)
        guest = pinEmulator(next, emulator)
    })
    await step('the signed-in dashboard holds the new emulator and swipes on its screen', async () => {
        const account = await fetch(origin + '/api/account', { headers: { cookie } })
        assert.equal(account.status, 200)
        const tokenId = (await account.json()).tokens.find(one => one.name === 'Watcher').id
        const web = process.env.CHECK_WEB
        const id = web ? await dashboard({ origin, password, until, readDevice, decode, resumed, guest, say }) : bookingId()
        const booking = new URL('/api/account/bookings/' + id, origin)
        if (!web) {
            guest()
            const response = await fetch(booking, {
                method: 'POST', headers: { origin, cookie, 'content-type': 'application/json' },
                body: JSON.stringify({ platform: 'android', baseline: 'pixel@1', tokenId, capabilities: 'screen',
                    create: false, allowDownload: false, leaseSeconds: 300, waitSeconds: 120 }),
            })
            assert.equal(response.status, 200)
            const row = await until('a dashboard reservation', 130, async () => {
                const answer = await fetch(booking + '?tokenId=' + tokenId, { headers: { cookie } })
                const receipt = await answer.json()
                return receipt.browserScreen && receipt
            })
            await swipe(row)
        }
        await until('the end of the dashboard booking', 60, async () => {
            const answer = await fetch(booking + '?tokenId=' + tokenId, { headers: { cookie } })
            return (await answer.json()).status === 'ended'
        })

        async function swipe(row) {
            const url = new URL(booking + '/' + tokenId + '/screen')
            url.protocol = 'ws:'
            url.search = new URLSearchParams({ sessionId: row.sessionId, revision: row.revision })
            const socket = new WebSocket(url, { headers: { origin, cookie } })
            socket.binaryType = 'arraybuffer'
            const viewer = new Screen()
            const frames = viewer.pictures
            const answers = new Map()
            socket.onclose = () => { viewer.closed = true }
            socket.onmessage = ({ data }) => {
                if (typeof data !== 'string') frames.push(picture(data))
                else {
                    const message = JSON.parse(data)
                    if (message.type === 'ended') viewer.ended = message
                    if (message.seq) answers.set(message.seq, message.type)
                }
            }
            const display = remaining => {
                const latest = frames.at(-1)
                assert.equal(latest.codec, 'jpeg')
                return decode(latest.data, 'jpeg', remaining)
            }
            try {
                await until('an emulator picture in the dashboard', 150, () => frames.length)
                assert.equal(frames[0].codec, 'jpeg')
                const home = await viewer.dashboardPicture(captureAndroid, display)
                assert.match(await resumed(), /launcher/i)
                let seq = 0
                for (let n = 0; n <= 12; n++) {
                    const phase = n === 0 ? 'begin' : n === 12 ? 'end' : 'move'
                    const touches = [{ finger: 0, phase, x: 0.5, y: 0.85 - n * 0.06 }]
                    socket.send(JSON.stringify({ type: 'touch', seq: ++seq, touches }))
                    await pause(25)
                }
                await until('the swipe', 15, () => answers.size === seq)
                assert.ok([...answers.values()].every(answer => answer === 'accepted'))
                const drawer = await viewer.dashboardPicture(captureAndroid, display, home)
                const movement = (key) => compare(drawer[key], home[key]).apart.toFixed(1)
                say(`      one swipe moved Android by ${movement('device')} and the dashboard by ${movement('shown')}`)
                assert.match(await resumed(), /launcher/i)
            } finally {
                socket.close()
            }
        }
    })
} catch (error) {
    failure = error
    say(`FAIL  ${error.stack}${error.cause ? `\n${error.cause}` : ''}`)
    // The original socket belongs to the first hold. After Chrome closes,
    // Android may already be retiring the second device.
    if (holding) {
        say(`      in front: ${await front().catch(() => 'activity unavailable')}`)
        say(`      messages: ${JSON.stringify(screen?.messages.filter(one => one.type !== 'accepted').slice(-8))}`)
    }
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
