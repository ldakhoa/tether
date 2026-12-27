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
