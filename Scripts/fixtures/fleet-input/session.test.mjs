import assert from 'node:assert/strict'
import test from 'node:test'
import { exerciseAndRelease, frameRefusal } from './session.mjs'

test('the initial failure survives a second failure during disconnect, with no replay', async () => {
    for (const initial of [null, new Error('Watch lost')]) {
        for (const ending of [null, new Error('release unconfirmed')]) {
            const calls = []
            const run = exerciseAndRelease(async () => {
                calls.push('input')
                if (initial) throw initial
            }, async () => {
                calls.push('disconnect')
                if (ending) throw ending
            })
            if (initial && ending) {
                await assert.rejects(run, error => {
                    assert.ok(error instanceof AggregateError)
                    assert.deepEqual(error.errors, [initial, ending])
                    return true
                })
            } else if (initial || ending) {
                await assert.rejects(run, error => error === (initial ?? ending))
            } else {
                await run
            }
            assert.deepEqual(calls, ['input', 'disconnect'])
        }
    }
})

test('frame failures expose fixed categories only', () => {
    const absent = 'Call connect_device for this sessionId first.'
    assert.equal(frameRefusal(absent), 'no current hold')
    assert.equal(frameRefusal('The device connection ended. Call connect_device again and check the device state before repeating any input.'), 'connection ended')
    assert.equal(frameRefusal('Cancelled. Check the device state before continuing.'), 'cancelled')
    for (const [message, reason] of [
        ['The Mac denied this operation or the hold ended.', 'Mac denial or ended hold'],
        ["Check the device tool's arguments.", 'invalid arguments'],
        ['Cancelled.', 'cancelled'],
        ['The device operation failed. Check the device state and refresh the UI tree.', 'device operation failed'],
        ['This UI tree exceeds 2 MiB.', 'tree too large'],
    ]) {
        assert.equal(frameRefusal(message), reason)
        for (const bad of [message + ' private', 'extra ' + message, message + '\n', [message]]) {
            assert.equal(frameRefusal(bad), 'operation refused')
        }
    }
    for (const unknown of [absent + ' private', 'secret', undefined, { error: absent }]) {
        assert.equal(frameRefusal(unknown), 'operation refused')
    }
})
