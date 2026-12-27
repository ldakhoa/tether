import assert from 'node:assert/strict'
import test from 'node:test'
import { compare, jpegSize, picture, units } from './screen.mjs'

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

import { intervals, rendered, rendering } from './timing.mjs'

test('read frame timings in milliseconds by name and leave missing stages out', () => {
    const rows = 'Flags,IntendedVsync,DrawStart,SyncQueued,SyncStart,FrameCompleted,\n' +
        '0,12000000,19000000,20000000,23000000,82000000,\n1,1,2,3,4,5,'
    assert.deepEqual(rendering(rows),
        { drawMs: 1, syncMs: 3, issueMs: null, swapMs: null, gpuMs: null, totalMs: 70 })
    assert.deepEqual(rendering(rows.replace('Flags,', '  Flags,FrameTimelineVsyncId,').replace('0,12', '0,55,12')), rendering(rows))
    assert.deepEqual(rendering('No profile data.'), {})
})

test('compare frame spacing on independent clocks and account for omitted pictures', () => {
    assert.deepEqual(intervals([
        { number: 3, micros: 1000000, at: 10 },
        { number: 4, micros: 1100000, at: 120 },
        { number: 6, micros: 1400000, at: 420 },
        { number: 7, micros: 1510000, at: 521 },
    ], 0.5), { fps: 8, workerMs: 110, clientMs: 110, skipped: 1 })
    assert.deepEqual(intervals([], 1), { fps: 0, workerMs: null, clientMs: null, skipped: 0 })
    assert.equal(rendered('Total frames rendered: 47\nJanky frames: 30'), 47)
    assert.equal(rendered('No profile data.'), null)
})
