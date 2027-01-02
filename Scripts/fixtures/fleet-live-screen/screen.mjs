// The screen socket of a booked device as a program of its own sees it: docs/fleet-api.md, "The
// messages of a screen socket".
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { CLIENT } from '../../../Fleet/Client/fleet.ts'

const run = promisify(execFile)
const HEADER = 16

/// One picture of the socket: a header of 16 bytes and the data.
export function picture(message) {
    if (message.byteLength <= HEADER) throw new Error('a picture without data')
    const view = new DataView(message)
    const [version, kind] = [view.getUint8(0), view.getUint8(1)]
    if (version !== 1 || (kind !== 1 && kind !== 2)) throw new Error(`a picture of version ${version} and kind ${kind}`)
    return {
        codec: kind === 2 ? 'jpeg' : 'h264',
        key: (view.getUint8(2) & 1) === 1,
        number: view.getUint32(4),
        micros: Number(view.getBigUint64(8)),
        data: Buffer.from(message, HEADER),
    }
}

/// The NAL unit types of a picture in Annex B form, such as 7 and 8 for the parameter sets and 5
/// for a picture that needs none before it.
export function units(data) {
    const found = []
    for (let at = data.indexOf('000001', 0, 'hex'); at >= 0 && at + 3 < data.length; at = data.indexOf('000001', at + 3, 'hex')) {
        found.push(data[at + 3] & 31)
    }
    return found
}

/// Width and height a JPEG file says it has.
export function jpegSize(data) {
    if (data.readUInt16BE(0) !== 0xffd8) throw new Error('not a JPEG file')
    for (let at = 2; at + 9 < data.length; at += 2 + data.readUInt16BE(at + 2)) {
        const marker = data.readUInt16BE(at)
        if (marker >= 0xffc0 && marker <= 0xffc2) return [data.readUInt16BE(at + 7), data.readUInt16BE(at + 5)]
    }
    throw new Error('a JPEG file without a size')
}

// WebDriver and child process errors can include private output. Only keep
// details that we made here from fixed labels and numbers.
const captureIssues = new WeakMap()
export function androidIssue(error) {
    return captureIssues.get(error)
}

function captureError(stage, detail) {
    const error = new Error(detail)
    captureIssues.set(error, { stage, detail })
    return error
}

// Android 35 screencap without -p on the little-endian emulator images.
// The four words give width, height, pixel format and color space. Each row
// contains exactly width pixels, even if the display buffer has a longer stride.
export function rawAndroid(bytes) {
    if (bytes.length < 16) throw captureError('header', 'incomplete Android screenshot header')
    const width = bytes.readUInt32LE(0), height = bytes.readUInt32LE(4)
    const format = bytes.readUInt32LE(8), color = bytes.readUInt32LE(12)
    if ((format !== 1 && format !== 2) || color > 2) throw captureError('format', 'unsupported Android screenshot format')
    if (!width || !height || width > 8192 || height > 8192) {
        throw captureError('dimensions', 'unexpected Android screenshot dimensions')
    }
    const expected = 16 + 4 * width * height
    if (bytes.length !== expected) {
        throw captureError('size', 'unexpected Android screenshot size for ' + width + 'x' + height +
            ': received ' + bytes.length + ' bytes, expected ' + expected)
    }
    const input = { size: `${width}x${height}`, format: format === 1 ? 'rgba' : 'rgb0' }
    return { input, pixels: bytes.subarray(16) }
}

// A missing target and a guest command failure can have similar lengths.
// Match the entire diagnostic for this serial without copying it into a report.
function captureStage(args, failure) {
    if (failure.killed || failure.code !== 1 || failure.stdout?.length !== 0 || failure.stderr?.length > 128) {
        return 'adb'
    }
    const index = args.indexOf('-s')
    const serial = args[index + 1]
    if (index < 0 || !/^emulator-\d+$/.test(serial)) return 'adb'
    const message = failure.stderr?.toString()
    for (const source of ['adb', 'error']) {
        if (message === `${source}: device '${serial}' not found\n`) return 'transport missing'
        if (message === `${source}: device offline\n`) return 'transport offline'
    }
    if (/^Failed to take screenshot\. Status: -?\d+\nCapturing failed\.\n$/.test(message)) return 'screencap'
    return 'adb'
}

// The binary shell uses separate stdout, stderr and exit status packets.
// exec-out merges diagnostics into the pixels and loses the remote exit status.
export async function readAndroid(adb, env, remaining) {
    const [program, ...args] = adb('shell', '-T', '-n', 'screencap')
    const timeout = remaining()
    let output
    try {
        output = await run(program, args, { env, encoding: 'buffer', maxBuffer: 1 << 26, timeout })
    } catch (failure) {
        // An execFile error includes the command and its output. Keep only labels and counts.
        const status = failure.killed ? 'stopped' : Number.isInteger(failure.code) ? 'exit ' + failure.code : 'failed'
        const stage = captureStage(args, failure)
        const error = captureError(stage, 'Android capture ' + status + ' (' + (failure.stdout?.length ?? 0) +
            ' bytes of output, ' + (failure.stderr?.length ?? 0) + ' bytes of diagnostics)')
        error.killed = failure.killed
        throw error
    }
    return rawAndroid(output.stdout)
}

/// How far two grey pictures of one size are apart (0 to 255), and how much the first one varies.
/// A picture of one colour, such as a black one, varies by nothing.
export function compare(one, other) {
    if (one.length !== other.length || !one.length) throw new Error(`pictures of ${one.length} and ${other.length} bytes`)
    let [apart, sum, squares] = [0, 0, 0]
    for (let at = 0; at < one.length; at++) {
        apart += Math.abs(one[at] - other[at])
        sum += one[at]
        squares += one[at] ** 2
    }
    const mean = sum / one.length
    return { apart: apart / one.length, spread: Math.sqrt(Math.max(0, squares / one.length - mean ** 2)) }
}

export const pause = ms => new Promise(resolve => { setTimeout(resolve, ms) })

// The entire comparison, including each child process, has one deadline.
function sampleWindow() {
    const limit = performance.now() + 15_000
    const expired = new Error('screen sample expired')
    const remaining = () => {
        const ms = Math.ceil(limit - performance.now())
        if (ms <= 0) throw expired
        return ms
    }
    return { limit, remaining, expired }
}

export class Screen {
    pictures = []
    messages = []
    ended = null
    closed = false
    #seq = 0
    #waiting = new Map()

    static async open(origin, token, booking, query = '') {
        const url = new URL(`/api/v1/bookings/${booking}/screen${query}`, origin)
        url.protocol = 'ws:'
        const screen = new Screen()
        const socket = new WebSocket(url, { headers: { authorization: `Bearer ${token}`, 'x-tether-client': CLIENT } })
        socket.binaryType = 'arraybuffer'
        screen.socket = socket
        socket.addEventListener('close', () => { screen.closed = true })
        socket.addEventListener('error', () => { screen.closed = true })
        socket.addEventListener('message', ({ data }) => screen.#take(data))
        screen.hello = await screen.until('the hello', 30, () => screen.messages.find(one => one.type === 'hello'))
        return screen
    }

    #take(data) {
        if (typeof data !== 'string') {
            this.pictures.push({ ...picture(data), at: performance.now() })
            return
        }
        const message = JSON.parse(data)
        this.messages.push(message)
        if (message.type === 'ended') this.ended = message
        if (message.type === 'accepted' || message.type === 'refused') {
            this.#waiting.get(message.seq)?.(message)
            this.#waiting.delete(message.seq)
        }
    }

    /// The last drag can reach the display after the H.264 stream goes quiet.
    /// Take the first stable pair, even if the picture later fails the comparison.
    async afterDrag(before, capture, wait = pause) {
        const { limit, remaining, expired } = sampleWindow()
        const connected = () => {
            if (this.closed || this.ended) throw new Error('the socket ended after a drag')
        }
        const initial = this.pictures.length
        let previous = before, complete = 0, moved = 0
        while (limit - performance.now() >= 1500) {
            connected()
            const count = this.pictures.length
            await wait(1500)
            connected()
            if (performance.now() >= limit) break
            let current
            try {
                // A frame or disconnect during screencap or decoding counts too.
                current = await capture(remaining)
            } catch (error) {
                if (error !== expired && !(error.killed && performance.now() >= limit)) throw error
                break
            }
            connected()
            if (performance.now() > limit) break
            complete++
            if (!previous.equals(current)) moved++
            else if (this.pictures.length === count) return current
            previous = current
        }
        throw new Error(`the screen did not settle after a drag within 15 s (${complete} complete, ` +
            `${moved} Android changes, ${this.pictures.length - initial} new pictures)`)
    }

    // The Android launcher can keep drawing the clock and status bar. Check
    // the position on both displays twice, separately from the idle test.
    async dashboardPicture(capture, display, home, wait = pause) {
        const { limit, remaining, expired } = sampleWindow()
        const connected = () => {
            if (this.closed || this.ended) throw new Error('the dashboard socket ended')
        }
        const initial = this.pictures.length
        const values = (...numbers) => numbers.map(n => n.toFixed(1)).join(', ')
        let complete = 0, matching = 0
        let previous, phase, last = 'no pair'
        while (performance.now() < limit) {
            connected()
            const start = performance.now()
            let device, shown, captured
            try {
                phase = 'Android capture'
                // Keep the socket reading during adb and both decodes. Pick the latest
                // JPEG only after the independent Android capture has completed.
                device = await capture(remaining)
                connected()
                captured = performance.now()
                if (captured >= limit) break
                phase = 'dashboard decode'
                shown = await display(remaining)
                connected()
            } catch (error) {
                if (error !== expired && !(error.killed && performance.now() >= limit)) throw error
                break
            }
            const { apart, spread } = compare(shown, device)
            const onDevice = home && compare(device, home.device).apart
            const onScreen = home && compare(shown, home.shown).apart
            const delta = previous && [compare(device, previous.device).apart, compare(shown, previous.shown).apart]
            last = `gap ${values(apart)}, spread ${values(spread)}, movement ${home ? values(onDevice, onScreen) : 'n/a'}, ` +
                `previous ${delta ? values(...delta) : 'n/a'}, read ms ${values(captured - start, performance.now() - captured)}`
            if (performance.now() > limit) break
            complete++
            if (spread > 3 && apart < 6 && (!home || (onDevice > 5 && onScreen > 5))) {
                matching++
                if (delta && delta.every(n => n < 1)) return { device, shown }
                previous = { device, shown }
            } else {
                previous = undefined
            }
            phase = 'sample interval'
            const left = limit - performance.now()
            if (left <= 0) break
            await wait(Math.min(1000, left))
            if (left < 1000) break
        }
        throw new Error(`No matching ${home ? 'drawer' : 'launcher'} within 15 s (${complete} complete, ${matching} matching, ` +
            `${this.pictures.length - initial} new pictures, ended during ${phase}, last ${last})`)
    }

    /// A quiet socket alone cannot tell whether a slow Android guest has finished scrolling.
    /// Compare independent device captures around the full sample, keeping the socket open.
    async checkIdle(capture, wait = pause) {
        let moved = 0
        const limit = performance.now() + 30_000
        while (performance.now() < limit) {
            const last = this.pictures.length
            await wait(3000)
            if (this.closed || this.ended) throw new Error('the JPEG socket ended while settling')
            if (last !== this.pictures.length) continue
            const before = capture()
            const rest = this.pictures.length
            await wait(3000)
            if (this.closed || this.ended) throw new Error('the JPEG socket ended while idle')
            const count = this.pictures.length - rest
            if (!before.equals(capture())) {
                moved++
                continue
            }
            if (count > 1) throw new Error(`${count} pictures of a still screen`)
            return { count, moved }
        }
        throw new Error('the last JPEG scroll did not settle within 30 s')
    }

    /// Waits until `look` gives something back.
    async until(what, seconds, look) {
        const limit = performance.now() + seconds * 1000
        for (;;) {
            const found = look()
            if (found) return found
            if (this.closed || this.ended) throw new Error(`the socket ended before ${what}: ${JSON.stringify(this.ended)}`)
            if (performance.now() > limit) throw new Error(`${what} did not come within ${seconds} s`)
            await pause(10)
        }
    }

    /// Sends one input and gives back its answer and how long that took.
    async send(input) {
        const seq = ++this.#seq
        const sentAt = performance.now()
        let answer
        this.#waiting.set(seq, message => {
            // Time the response when it arrives, before the next poll of until().
            const at = performance.now()
            answer = { ...message, sentAt, at, ms: at - sentAt }
        })
        this.socket.send(JSON.stringify({ ...input, seq }))
        await this.until(`the answer to ${input.type}`, 30, () => answer)
        return answer
    }

    async accepted(input) {
        const answer = await this.send(input)
        if (answer.type !== 'accepted') throw new Error(`${JSON.stringify(input)}: ${JSON.stringify(answer)}`)
        return answer
    }

    touch(phase, ...points) {
        return this.accepted({ type: 'touch', touches: points.map(([x, y], finger) => ({ finger, phase, x, y })) })
    }

    /// One finger from one point to another, in as many steps, and the timed answers.
    async drag([fromX, fromY], [toX, toY], steps = 12) {
        const replies = [await this.touch('begin', [fromX, fromY])]
        for (let step = 1; step <= steps; step++) {
            await pause(16)
            const part = step / steps
            replies.push(await this.touch('move', [fromX + (toX - fromX) * part, fromY + (toY - fromY) * part]))
        }
        replies.push(await this.touch('end', [toX, toY]))
        return replies
    }

    close() {
        this.socket.close()
    }
}
