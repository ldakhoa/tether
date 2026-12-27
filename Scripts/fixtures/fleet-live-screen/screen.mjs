// The screen socket of a booked device as a program of its own sees it: docs/fleet-api.md, "The
// messages of a screen socket".
import { CLIENT } from '../../../Fleet/Client/fleet.ts'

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
        const limit = performance.now() + 15_000
        let previous = before
        while (performance.now() < limit) {
            const count = this.pictures.length
            await wait(1500)
            if (this.closed || this.ended) throw new Error('the socket ended after a drag')
            const current = capture()
            if (performance.now() > limit) break
            if (this.pictures.length === count && previous.equals(current)) return current
            previous = current
        }
        throw new Error('the screen did not settle after a drag within 15 s')
    }

    // The Android launcher can keep drawing the clock and status bar. Check
    // the position on both displays twice, separately from the idle test.
    async dashboardPicture(capture, display, home, wait = pause) {
        const limit = performance.now() + 15_000
        let previous
        let last
        while (performance.now() < limit) {
            if (this.closed || this.ended) throw new Error('the dashboard socket ended')
            const device = capture()
            const shown = display()
            const { apart, spread } = compare(shown, device)
            const onDevice = home ? compare(device, home.device).apart : 0
            const onScreen = home ? compare(shown, home.shown).apart : 0
            last = [apart, spread, onDevice, onScreen].map(n => n.toFixed(1)).join(', ')
            if (this.sample) {
                const bands = bytes => Array.from({ length: 5 }, (_, i) => {
                    const width = bytes.length / 5
                    return Math.round(bytes.subarray(i * width, (i + 1) * width).reduce((sum, b) => sum + b, 0) / width)
                }).join('/')
                this.sample(`      ${home ? 'drawer' : 'home'} ${Math.round(performance.now() - limit + 15000)} ms, frame ${this.pictures.at(-1)?.number}, bands ${bands(device)} vs ${bands(shown)}, metrics ${last}`)
            }
            if (performance.now() > limit) break
            if (spread > 3 && apart < 6 && (!home || (onDevice > 5 && onScreen > 5))) {
                if (previous && compare(device, previous.device).apart < 1 && compare(shown, previous.shown).apart < 1)
                    return { device, shown }
                previous = { device, shown }
            } else {
                previous = undefined
            }
            await wait(1000)
        }
        throw new Error(`No matching ${home ? 'drawer' : 'launcher'} within 15 s (gap, spread, Android and dashboard movement: ${last})`)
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
        const began = performance.now()
        let answer
        this.#waiting.set(seq, message => { answer = message })
        this.socket.send(JSON.stringify({ ...input, seq }))
        await this.until(`the answer to ${input.type}`, 30, () => answer)
        return { ...answer, ms: performance.now() - began }
    }

    async accepted(input) {
        const answer = await this.send(input)
        if (answer.type !== 'accepted') throw new Error(`${JSON.stringify(input)}: ${JSON.stringify(answer)}`)
        return answer
    }

    touch(phase, ...points) {
        return this.accepted({ type: 'touch', touches: points.map(([x, y], finger) => ({ finger, phase, x, y })) })
    }

    /// One finger from one point to another, in as many steps, and how long each answer took.
    async drag([fromX, fromY], [toX, toY], steps = 12) {
        const took = [(await this.touch('begin', [fromX, fromY])).ms]
        for (let step = 1; step <= steps; step++) {
            await pause(16)
            const part = step / steps
            took.push((await this.touch('move', [fromX + (toX - fromX) * part, fromY + (toY - fromY) * part])).ms)
        }
        took.push((await this.touch('end', [toX, toY])).ms)
        return took
    }

    close() {
        this.socket.close()
    }
}
