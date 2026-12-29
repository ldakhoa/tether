import assert from 'node:assert/strict'
import test from 'node:test'
import { intervals, motion } from './timing.mjs'
import { compare, jpegSize, picture, rawAndroid, readAndroid, units } from './screen.mjs'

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
    const pictures = [2, 4, 12.4, 21, 32].map(at => ({ at }))
    const swipes = [{ started: 3, ended: 15 }, { started: 15, ended: 32 }, { started: 32, ended: 35 }]
    assert.deepEqual(motion(grey, 2, pictures, 1, swipes), { changed: 2, nextChangeMs: [9, null, 0] })
    assert.throws(() => motion(grey.subarray(2), 2, pictures, 1, swipes))
    assert.throws(() => motion(grey, 2, pictures, 0, swipes))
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
