import assert from 'node:assert/strict'
import test from 'node:test'
import { checkCodec, checkDisplay, decodeMotion, describeChanges, intervals, motion, scrollReport } from './timing.mjs'
import { androidIssue, compare, jpegSize, picture, rawAndroid, readAndroid, Screen, units } from './screen.mjs'

test('a raw Android capture has its own size and one complete array of pixels', () => {
    const pixels = Buffer.from(Array.from({ length: 24 }, (_, i) => i))
    for (const [kind, format] of [[1, 'rgba'], [2, 'rgb0']]) {
        const header = Buffer.alloc(16)
        const bytes = () => Buffer.concat([header, pixels])
        for (const [w, h, size] of [[2, 3, '2x3'], [3, 2, '3x2']]) {
            for (const color of [0, 1, 2]) {
                const words = [w, h, kind, color]
                words.forEach((n, i) => header.writeUInt32LE(n, i * 4))
                assert.deepEqual(rawAndroid(bytes()), { input: { size, format }, pixels })
            }
        }
        assert.throws(() => rawAndroid(header.subarray(0, 15)), /header/)
        assert.throws(() => rawAndroid(bytes().subarray(0, -1)), /size/)
        assert.throws(() => rawAndroid(Buffer.concat([bytes(), bytes()])), /size/)
        for (const [index, value] of [[0, 0], [1, 0], [0, 0xffffffff], [2, 3], [3, 7]]) {
            const invalid = bytes()
            invalid.writeUInt32LE(value, index * 4)
            assert.throws(() => rawAndroid(invalid), /Android screenshot/)
        }
    }
})

test('Android readback keeps binary output separate and requires one complete successful command', async () => {
    const frame = Buffer.alloc(20)
    for (const offset of [0, 4, 8]) frame.writeUInt32LE(1, offset)
    frame.set([0, 13, 10, 255], 16)
    let calls = 0
    function read(bytes, code, remaining = () => 5000) {
        return readAndroid((...args) => {
            calls++
            assert.deepEqual(args, ['shell', '-T', '-n', 'screencap'])
            return [process.execPath, '-e',
                'process.stderr.write("sample diagnostic"); process.stdout.write(Buffer.from(process.env.FRAME, "hex"));' +
                'process.exitCode = Number(process.env.STATUS)']
        }, { FRAME: bytes.toString('hex'), STATUS: String(code) }, remaining)
    }
    assert.deepEqual((await read(frame, 0)).pixels, Buffer.from([0, 13, 10, 255]))
    await assert.rejects(read(frame.subarray(0, -1), 0), /received 19 bytes, expected 20/)
    await assert.rejects(read(Buffer.concat([frame, Buffer.of(0)]), 0), /received 21 bytes, expected 20/)
    for (const status of [7, 255]) {
        await assert.rejects(read(frame, status), error => {
            assert.ok(error.message.includes('exit ' + status + ' (20 bytes of output, 17 bytes of diagnostics)'))
            assert.doesNotMatch(error.stack, /sample diagnostic|process\.env|FRAME/)
            assert.equal(error.cause, undefined)
            return true
        })
    }
    const expired = new Error('expired before capture')
    await assert.rejects(read(frame, 0, () => { throw expired }), error => error === expired)
    assert.equal(calls, 6)
})

test('only an exact error for the selected Android transport identifies a missing emulator', async () => {
    const missing = "adb: device 'emulator-5600' not found\n"
    const guest = 'Failed to take screenshot. Status: -1\nCapturing failed.\n'
    const cases = [
        [missing, 'transport missing'], [missing.replace('adb:', 'error:'), 'transport missing'],
        ['adb: device offline\n', 'transport offline'], [guest, 'screencap'],
        [missing.replace('5600', '5602'), 'adb'], ['x'.repeat(missing.length), 'adb'],
        [missing + 'private', 'adb'], [guest + 'private', 'adb'],
        [missing, 'adb', 7], [missing, 'adb', 1, 'partial'],
    ]
    for (const [message, stage, status = 1, partial = ''] of cases) {
        const command = (...args) => [process.execPath, '-e',
            'process.stderr.write(process.env.NOTE); process.stdout.write(process.env.DATA);' +
            'process.exitCode = Number(process.env.STATUS)', '--', '-s', 'emulator-5600', ...args]
        const env = { NOTE: message, DATA: partial, STATUS: String(status) }
        await assert.rejects(readAndroid(command, env, () => 5000), error => {
            assert.equal(androidIssue(error).stage, stage)
            assert.ok(error.message.includes(message.length + ' bytes of diagnostics'))
            assert.doesNotMatch(error.message, /560[02]|private|partial|Status:|emulator|NOTE/)
            assert.equal(error.cause, undefined)
            return true
        })
    }
})

test('stopped Android capture discards partial stdout and preserves the deadline signal', async () => {
    const command = () => [process.execPath, '-e', 'process.stdout.write("partial sample"); setInterval(() => {}, 1000)']
    await assert.rejects(readAndroid(command, {}, () => 200), error => {
        assert.equal(error.killed, true)
        assert.match(error.message, /Android capture stopped/)
        assert.doesNotMatch(error.stack, /partial sample|setInterval/)
        return true
    })
})

test('reads the header of a picture', () => {
    const bytes = new Uint8Array(20)
    const view = new DataView(bytes.buffer)
    bytes.set([1, 1, 1])
    view.setUint32(4, 7)
    view.setBigUint64(8, 1500n)
    bytes.set([0, 0, 1, 0x65], 16)
    const read = picture(bytes.buffer)
    assert.deepEqual([read.codec, read.key, read.number, read.micros, read.data.length], ['h264', true, 7, 1500, 4])
    bytes[1] = 3
    assert.throws(() => picture(bytes.buffer), /kind 3/)
    assert.throws(() => picture(new ArrayBuffer(16)), /without data/)
})

test('names the parts of a key picture', () => {
    assert.deepEqual(units(Buffer.from('0000000167aa0000000168bb00000165cc', 'hex')), [7, 8, 5])
    assert.deepEqual(units(Buffer.from('41', 'hex')), [])
})

test('reads the size of a JPEG file behind its other parts', () => {
    const file = Buffer.from('ffd8ffe000040000ffc0000b080500024001000000', 'hex')
    assert.deepEqual(jpegSize(file), [0x240, 0x500])
    assert.throws(() => jpegSize(Buffer.from('0000', 'hex')), /not a JPEG/)
})

test('tells a black picture and another one from the same', () => {
    assert.deepEqual(compare(Buffer.alloc(4), Buffer.alloc(4)), { apart: 0, spread: 0 })
    const board = Buffer.from([0, 200, 0, 200])
    assert.deepEqual(compare(board, Buffer.from([200, 0, 200, 0])), { apart: 200, spread: 100 })
    assert.throws(() => compare(board, Buffer.alloc(3)))
})

test('counts changes since the preceding still, without counting repeated frames or slight noise', () => {
    const grey = Buffer.from([15, 15, 15, 16, 18, 18, 18, 18, 0, 0])
    const pictures = [2, 4, 12.4, 21, 32].map((at, i) => ({ at, micros: 1_000_000 + 7000 * i }))
    const swipes = [
        { started: 3, moveSent: 8, ended: 15 },
        { started: 15, moveSent: 22, ended: 32 },
        { started: 32, moveSent: 33, ended: 35 },
    ]
    assert.deepEqual(motion(grey, 2, pictures, 1, swipes), {
        changed: 2, nextChangeMs: [9, null, 0], nextPictureMs: [1, 6, 0], workerPictureToChangeMs: [7, null, 0],
        changeBeforeMove: [false, null, true], moveToChangeMs: [4, null, null],
    })
    assert.throws(() => motion(grey.subarray(2), 2, pictures, 1, swipes))
    assert.throws(() => motion(grey, 2, pictures, 0, swipes))
})

test('orders changes around the first move before rounding and stops at the end of each swipe', () => {
    const swipes = [0, 10, 20, 30, 40, 50].map(started => ({
        started, moveSent: started + 2.25, ended: started + 10,
    }))
    // In each of the first three swipes the first change and move round to 2 ms.
    // One change is early, one is simultaneous, and one is late.
    const pictures = [-1, 2.125, 2.375, 6.75, 7, 12.25, 22.375, 31, 35, 40, 45, 55]
        .map((at, number) => ({ at, number, key: true, micros: number * 1000 }))
    const grey = Buffer.from([1, 2, 2, 3, 4, 5, 6, 7, 7, 8, 8, 8])
    const result = motion(grey, 1, pictures, 1, swipes)
    assert.deepEqual(result.nextChangeMs, [2, 2, 2, 1, 0, null])
    assert.deepEqual(result.changeBeforeMove, [true, false, false, true, true, null])
    // Ignore the repeat at 2.375 and keep the change at 6.75. The change at 40
    // belongs only to the fifth swipe, even though the fourth has no later change.
    assert.deepEqual(result.moveToChangeMs, [5, 0, 0, null, null, null])
    for (const moveSent of [undefined, 9, 20]) {
        assert.throws(() => motion(grey, 1, pictures, 1, [{ ...swipes[1], moveSent }]), /first move/)
    }
    assert.throws(() => motion(grey, 1, pictures, 1, [swipes[0], { ...swipes[1], started: 7 }]), /overlap/)
})

test('reports the cold first change apart from repeated key pictures, input acceptance and later swipes', () => {
    const swipes = Array.from({ length: 6 }, (_, i) => {
        const started = i * 100
        return { started, ended: started + 100, begin: started + i + 1, moveSent: started + 15, move: started + 20 }
    })
    const pictures = [-1, 3, 60, 104, 150, 204, 308, 390, 401, 405, 502, 543]
        .map((at, number) => ({ at, number, key: true, micros: 1_000_000 + number * 7000 }))
    const grey = Buffer.from([11, 11, 21, 21, 22, 22, 22, 28, 28, 30, 30, 33])
    const sample = {
        profile: 'phone', gpu: 'lavapipe', seconds: 0.6, emulatorCpu: 2.143,
        pictures: pictures.slice(1), swipes, visible: { ...motion(grey, 1, pictures, 1, swipes), offlineDecodeMs: 724 },
    }
    const stats = 'Total frames rendered: 13\n50th percentile: 16ms\n90th percentile: 41ms'
    const cold = scrollReport({ ...sample, sample: 'cold', codec: 'h264', stats })
    assert.deepEqual(cold.beginAcceptedMs, [1, 2, 3, 4, 5, 6])
    assert.deepEqual(cold.firstMoveSentMs, [15, 15, 15, 15, 15, 15])
    assert.deepEqual(cold.firstMoveAcceptedMs, [20, 20, 20, 20, 20, 20])
    assert.deepEqual(cold.nextPictureMs, [3, 4, 4, 8, 1, 2])
    assert.deepEqual(cold.nextChangeMs, [60, 50, null, 90, 5, 43])
    assert.deepEqual(cold.changeBeforeMove, [false, false, null, false, true, false])
    assert.deepEqual(cold.moveToChangeMs, [45, 35, null, 75, null, 28])
    assert.deepEqual(cold.workerPictureToChangeMs, [7, 7, null, 7, 7, 7])
    assert.deepEqual([cold.appFrames, cold.appP50Ms, cold.appP90Ms], [13, 16, 41])
    assert.deepEqual([cold.changedFps, cold.fps, cold.emulatorCpu, cold.offlineDecodeMs], [8.3, 18.3, 2.14, 724])
    assert.match(describeChanges(cold), /cold.*60 ms.*50 ms, no change, 90 ms, 5 ms, 43 ms/)

    // A warm pass can have pictures and accepted input without a single change.
    const visible = motion(Buffer.alloc(grey.length), 1, pictures, 1, swipes)
    const warm = scrollReport({ ...sample, sample: 'warm-2', codec: 'jpeg', stats: '', visible })
    assert.deepEqual(warm.nextChangeMs, Array(6).fill(null))
    assert.deepEqual(warm.changeBeforeMove, Array(6).fill(null))
    assert.deepEqual(warm.moveToChangeMs, Array(6).fill(null))
    assert.deepEqual([warm.codec, warm.appFrames, warm.appP50Ms, warm.changedFps], ['jpeg', null, null, 0])
    assert.match(describeChanges(warm), /warm-2.*no change/)
})

test('the first reply is timed as it arrives, even if the sender polls later', async t => {
    let now = 100
    t.mock.method(performance, 'now', () => now)
    class Socket {
        addEventListener(name, listener) {
            if (name !== 'message') return
            this.receive = message => listener({ data: JSON.stringify(message) })
            this.receive({ type: 'hello' })
        }
        send(input) {
            now += 3
            this.receive({ type: 'accepted', seq: JSON.parse(input).seq })
            now += 9
        }
    }
    t.mock.method(globalThis, 'WebSocket', function () { return new Socket() })
    const screen = await Screen.open('http://127.0.0.1', 'example', 'sample')
    const answer = await screen.touch('begin', [0.5, 0.75])
    assert.deepEqual([answer.sentAt, answer.at, answer.ms, now], [100, 103, 3, 112])
})

test('a fallback stream cannot stand in for either codec in the comparison', () => {
    for (const [query, codec, other] of [['', 'h264', 'jpeg'], ['?codec=jpeg&fps=15', 'jpeg', 'h264']]) {
        const hello = { codec }
        checkCodec(query, { hello, pictures: [{ codec }] })
        assert.throws(() => checkCodec(query, { hello: { codec: other }, pictures: [{ codec: other }] }), /codec/)
        assert.throws(() => checkCodec(query, { hello, pictures: [{ codec }, { codec: other }] }), /codec/)
        assert.throws(() => checkCodec(query, { hello, pictures: [] }), /codec/)
    }
})

test('cold and repeated scrolls reject a late codec mismatch before decoding any bytes', () => {
    for (const [query, codec, other] of [['', 'h264', 'jpeg'], ['?codec=jpeg&fps=15', 'jpeg', 'h264']]) {
        const pictures = [{ key: true, codec }, { codec }, { codec: other }]
        const batch = { query, hello: { codec }, pictures }
        assert.throws(() => decodeMotion(batch, 1, [], 16, 16), /requested codec/)
    }
})

test('the timed profiles require the expected display and lavapipe', () => {
    const phone = 'Physical size: 1080x2340\nPhysical density: 440'
    const live = 'Physical size: 648x1404\nPhysical density: 264'
    checkDisplay('phone', phone, 'lavapipe')
    checkDisplay('phone-live', live, 'lavapipe')
    assert.throws(() => checkDisplay('phone', live, 'lavapipe'))
    assert.throws(() => checkDisplay('phone-live', live + '\nOverride density: 440', 'lavapipe'))
    for (const gpu of [null, 'host']) assert.throws(() => checkDisplay('phone', phone, gpu), /lavapipe/)
})

test('compare frame spacing on independent clocks and account for omitted pictures', () => {
    assert.deepEqual(intervals([
        { number: 3, micros: 1000000, at: 10 },
        { number: 4, micros: 1100000, at: 120 },
        { number: 6, micros: 1400000, at: 420 },
        { number: 7, micros: 1510000, at: 521 },
    ], 0.5), { fps: 8, workerMs: 110, clientMs: 110, skipped: 1 })
    assert.deepEqual(intervals([], 1), { fps: 0, workerMs: null, clientMs: null, skipped: 0 })
})
