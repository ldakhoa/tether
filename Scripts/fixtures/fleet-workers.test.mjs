import assert from 'node:assert/strict'
import test from 'node:test'
import { waitForNormalPressure, watchPair } from './fleet-workers.mjs'

const left = { watchUrl: 'left' }
const right = { watchUrl: 'right' }

test('one shared sampling window starts after both frames and checks both sockets', async () => {
    const checked = []
    let samples = 0
    const frame = async (name, output, observe) => {
        if (name === 'left') await Promise.resolve()
        output.width = name === 'left' ? 10 : 20
        output.height = 30
        await observe(() => checked.push(name))
        output.additionalFrames = 0
    }
    const sample = async (processes, verify) => {
        samples++
        verify()
        await Promise.resolve()
        verify()
        return { elapsedMs: 10 }
    }
    const result = await watchPair(left, right, frame, {}, sample, () => 1)
    assert.deepEqual(checked, ['right', 'left', 'right', 'left'])
    assert.equal(samples, 1)
    assert.deepEqual(result.levels, [1, 1])
    assert.equal(result.elapsedMs, 10)
    assert.deepEqual(result.frames.map(f => [f.width, f.additionalFrames]), [[10, 0], [20, 0]])
})

test('a missing first frame releases the other viewer without sampling', async () => {
    const closed = []
    const frame = async (name, output, observe) => {
        try {
            if (name === 'right') throw new Error('no frame')
            await observe(() => {})
        } finally {
            closed.push(name)
        }
    }
    await assert.rejects(watchPair(left, right, frame, {}, () => assert.fail()), /no frame/)
    assert.deepEqual(closed, ['right', 'left'])
})

for (const [level, reason] of [[4, /memory pressure unsafe/], [0, /memory pressure unsafe/], [2, /socket closed/]]) {
    test('both viewers exit on unsafe pressure or a closed socket at level ' + level, async () => {
        const closed = []
        const frame = async (name, output, observe) => {
            try {
                await observe(() => {
                    if (level === 2 && name === 'right') throw new Error('socket closed')
                })
            } finally {
                closed.push(name)
            }
        }
        const sample = async (processes, verify) => verify()
        await assert.rejects(watchPair(left, right, frame, {}, sample, () => level), reason)
        assert.deepEqual(closed.sort(), ['left', 'right'])
    })
}

test('later windows keep both watches open, recheck pressure and remain bounded', async () => {
    let checks = 0
    let index = 0
    const frame = async (_, output, observe) => observe(() => { checks++ })
    const sample = async (_, verify) => {
        verify()
        return { elapsedMs: ++index }
    }
    const run = windows => watchPair(left, right, frame, {}, sample, () => 1, windows)
    for (const invalid of ['0', '7', '-1', '2.5', '']) await assert.rejects(run(invalid), /1 to 6/)
    const result = await run('6')
    assert.equal(checks, 12)
    assert.equal(result.elapsedMs, 1)
    assert.deepEqual(result.later.map(row => row.elapsedMs), [2, 3, 4, 5, 6])
    assert.equal(result.levels.length, 6)
})

test('a transient warning delays warm provisioning until normal pressure', async () => {
    const levels = [2, 2, 1]
    const pauses = []
    assert.equal(await waitForNormalPressure(() => levels.shift(), ms => pauses.push(ms)), 2)
    assert.deepEqual(pauses, [1000, 1000])
})

test('critical or unknown pressure stops immediately and persistent warnings time out', async () => {
    for (const level of [0, 4, NaN]) {
        await assert.rejects(waitForNormalPressure(() => level, () => assert.fail()), /unsafe or unknown/)
    }
    let waits = 0
    await assert.rejects(waitForNormalPressure(() => 2, () => waits++), /remained elevated/)
    assert.equal(waits, 30)
})
