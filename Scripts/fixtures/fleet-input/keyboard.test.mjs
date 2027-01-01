import assert from 'node:assert/strict'
import test from 'node:test'
import { checkKeyboard, firstIOSRead } from './keyboard.mjs'

function fixture(platform, initial, failure, focusReads, typedReads, typeMs = 0) {
    let visible = false, value = '', time = 0, pending = false
    const actions = []
    const check = () => {
        if (failure === 'closed' && actions.length) throw new Error('closed')
        if (failure === 'type-closed' && actions.at(-1) === 'type_text') throw new Error('closed')
    }
    async function call(name, args, timeout) {
        if (name === 'query_ui_tree') assert.ok(Number.isInteger(timeout) && timeout > 0 && timeout <= 10000)
        else assert.equal(timeout, platform === 'ios' && name === 'type_text' ? 60000 : undefined)
        if (name === 'query_ui_tree') {
            const sample = actions.length === 1 ? focusReads?.shift()
                : actions.at(-1) === 'type_text' ? typedReads?.shift() : undefined
            if (sample) {
                time += sample.ms
                visible = sample.visible
            }
            const state = visible ? 'visible' : 'hidden'
            const tree = { label: 'Pulse input', value, status: 'Pulse keyboard ' + state }
            tree.readout = 'Pulse value [' + value + ']'
            if (platform === 'ios' && actions.length && failure !== 'unfocused' && sample?.focused !== false) tree.readout += ' focused'
            if (failure === 'focused-before-tap' && !actions.length) tree.readout += ' focused'
            if (failure === 'blurred-before-typing' && actions.at(-1) === 'toggle_keyboard' && visible) {
                tree.readout = 'Pulse value []'
            }
            if (failure === 'suggestion') tree.suggestion = '827146'
            if (failure === 'blurred' && value) tree.readout = 'Pulse value [' + value + ']'
            if (pending) {
                visible = initial
                pending = false
            }
            if (failure === 'conflict') tree.old = 'Pulse keyboard visible'
            return platform === 'ios' ? tree : JSON.stringify(tree)
        }
        actions.push(name)
        if (name === 'tap') {
            assert.deepEqual(args, { label: 'Pulse input' })
            if (platform === 'ios' && failure !== 'delayed') visible = initial
            else pending = true
        } else if (name === 'toggle_keyboard') {
            if (failure === 'lost' || (value && failure === 'restore-lost')) throw new Error('lost')
            if (value && failure === 'restore-stuck') return
            if (value && failure === 'restore-cleared') value = ''
            if (failure !== 'unchanged') visible = !visible
        } else if (name === 'hide_keyboard') {
            visible = false
            if (failure === 'cleared') value = ''
        } else if (name === 'type_text') {
            assert.ok(visible)
            time += typeMs
            if (failure === 'type-lost') throw new Error('lost')
            if (!['missing', 'suggestion'].includes(failure)) value = args.text
            if (failure === 'extra') value += '1'
        } else assert.fail('unexpected action')
    }
    return { actions, run: () => checkKeyboard(platform, call, check, { sleep: ms => { time += ms }, now: () => time }) }
}

test('reads text and both keyboard states through the original lease', async () => {
    for (const [platform, visible, expected] of [
        ['ios', true, ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text']],
        ['ios', false, ['tap', 'toggle_keyboard', 'type_text', 'toggle_keyboard']],
        ['android', true, ['tap', 'type_text', 'hide_keyboard']],
    ]) {
        const { actions, run } = fixture(platform, visible)
        const result = await run()
        assert.ok(result.maxTreeBytes > 0)
        assert.equal(result.keyboard, 'verified')
        assert.deepEqual(actions, expected)
    }
})

test('iOS waits for one cold typing reply and still requires a timely focused echo', async () => {
    for (const ms of [12007, 59999]) {
        const reads = [{ ms: 9999, visible: true }]
        const { actions, run } = fixture('ios', true, null, undefined, reads, ms)
        const result = await run()
        assert.equal(result.typeReplyMs, ms)
        assert.equal(result.keyboard, 'verified')
        assert.equal(reads.length, 0)
        assert.deepEqual(actions, ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text'])
    }
    const { run, actions } = fixture('ios', true, null, undefined, [{ ms: 10000, visible: true }], 12007)
    await assert.rejects(run(), /typed text.*10000 ms deadline/)
    assert.deepEqual(actions, ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text'])
})

test('late or missing iOS typing receipts and Watch loss stop before readback or replay', async () => {
    for (const [ms, failure, expected] of [
        [60000, null, /typing.*deadline/], [60001, null, /typing.*deadline/],
        [100, 'type-lost', /^lost$/], [100, 'type-closed', /^closed$/],
    ]) {
        const reads = [{ ms: 1, visible: true }]
        const { actions, run } = fixture('ios', false, failure, undefined, reads, ms)
        await assert.rejects(run(), error => {
            assert.match(error.message, expected)
            assert.doesNotMatch(error.message, /827146|Pulse input/)
            return true
        })
        assert.equal(reads.length, 1)
        assert.deepEqual(actions, ['tap', 'toggle_keyboard', 'type_text'])
    }
})

test('iOS hardware typing can hide the software keyboard without changing the exact focused value', async () => {
    for (const initial of [false, true]) {
        const reads = [{ ms: 1800, visible: false }, { ms: 1830, visible: false }, { ms: 1830, visible: false }]
        const { actions, run } = fixture('ios', initial, null, undefined, reads)
        const result = await run()
        assert.equal(reads.length, 0)
        assert.equal(result.keyboardHiddenAfterTyping, true)
        assert.deepEqual(actions, initial ? ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text', 'toggle_keyboard']
            : ['tap', 'toggle_keyboard', 'type_text', 'toggle_keyboard', 'toggle_keyboard'])
    }
})

test('a transient hide after iOS typing cannot trigger an extra toggle', async () => {
    const reads = [{ ms: 250, visible: false }, { ms: 2299, visible: false }, { ms: 150, visible: true }]
    const { actions, run } = fixture('ios', true, null, undefined, reads)
    const result = await run()
    assert.equal(reads.length, 0)
    assert.equal(result.keyboardHiddenAfterTyping, false)
    assert.deepEqual(actions, ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text'])
})

test('iOS must verify the typed field before and after showing a keyboard hidden by hardware input', async () => {
    for (const failure of ['blurred', 'extra', 'late-hide', 'restore-lost', 'restore-cleared', 'restore-stuck']) {
        const reads = [{ ms: 500, visible: false }, { ms: failure === 'late-hide' ? 9300 : 2300, visible: false }]
        const { actions, run } = fixture('ios', false, failure, undefined, reads)
        await assert.rejects(run(), error => {
            assert.match(error.message, failure === 'restore-lost' ? /^lost$/ : /Pulse did not confirm/)
            assert.doesNotMatch(error.message, /827146|Pulse input/)
            return true
        })
        assert.deepEqual(actions, failure.startsWith('restore-') ? ['tap', 'toggle_keyboard', 'type_text', 'toggle_keyboard']
            : ['tap', 'toggle_keyboard', 'type_text'])
    }
})

test('does not replay an action after a lost reply, Watch loss or unconfirmed change', async () => {
    for (const [failure, expected] of [
        ['unfocused', ['tap']], ['lost', ['tap', 'toggle_keyboard']], ['closed', ['tap']], ['conflict', []],
        ['unchanged', ['tap', 'toggle_keyboard']], ['missing', ['tap', 'type_text']],
        ['cleared', ['tap', 'type_text', 'hide_keyboard']],
        ['extra', ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text']],
        ['suggestion', ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text']],
    ]) {
        const { actions, run } = fixture(['missing', 'cleared'].includes(failure) ? 'android' : 'ios', true, failure)
        await assert.rejects(run(), /lost|closed|Pulse did not confirm|Conflicting/)
        assert.deepEqual(actions, expected)
    }
})

test('identifies a late tree reply without logging the screen or accepting a late match', async () => {
    for (const first of [true, false]) {
        let elapsed = 0, reads = 0
        const query = name => {
            assert.equal(name, 'query_ui_tree')
            reads++
            if (!first && reads === 1) return 'unrelated screen with private text'
            elapsed = 10000
            return 'Pulse input Pulse keyboard hidden Pulse value [] unrelated private text'
        }
        await assert.rejects(
            checkKeyboard('ios', query, () => {}, { sleep: ms => { elapsed += ms }, now: () => elapsed }),
            error => {
                const prefix = 'Pulse did not confirm an empty field. Tree read ' + (first ? 1 : 2) +
                    ' took ' + (first ? 10000 : 9800) + ' ms and reached the 10000 ms deadline. '
                assert.ok(error.message.startsWith(prefix))
                const absent = { field: false, shown: false, hidden: false, matched: false,
                    focused: false, empty: false, digits: false }
                assert.deepEqual(JSON.parse(error.message.slice(prefix.length)), {
                    previous: first ? null : absent,
                    late: { ...absent, field: true, hidden: true, matched: true, empty: true },
                })
                return true
            },
        )
        assert.equal(reads, first ? 1 : 2)
    }
})

test('a late Android echo cannot authorize dismissal or repeat typing', async () => {
    const actions = []
    let elapsed = 0, reads = 0
    const send = name => {
        if (name !== 'query_ui_tree') return actions.push(name)
        if (actions.length === 0) return 'Pulse input Pulse keyboard hidden Pulse value []'
        if (actions.length === 1) return 'Pulse input Pulse keyboard visible Pulse value []'
        if (++reads === 1) return 'Pulse input Pulse keyboard hidden Pulse value [827] private text'
        elapsed = 10000
        return 'Pulse input Pulse keyboard visible Pulse value [827146] private text'
    }
    const clock = { sleep: ms => { elapsed += ms }, now: () => elapsed }
    await assert.rejects(checkKeyboard('android', send, () => {}, clock), error => {
        assert.match(error.message, /typed text.*read 2.*9800 ms/)
        assert.doesNotMatch(error.message, /private|827|Pulse input/)
        const { previous, late } = JSON.parse(error.message.slice(error.message.indexOf('{')))
        assert.equal(previous.hidden, true)
        assert.equal(previous.matched, false)
        assert.equal(late.shown, true)
        assert.equal(late.matched, true)
        return true
    })
    assert.deepEqual(actions, ['tap', 'type_text'])
})

test('first focus can precede the first iOS keyboard animation', async () => {
    const { run, actions } = fixture('ios', true, 'delayed')
    await run()
    assert.deepEqual(actions, ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text'])
})

test('iOS requires both timely focus and a separate stable keyboard observation before toggling', async () => {
    for (const shown of [true, false]) {
        const reads = [
            { ms: 5000, visible: false, focused: false },
            { ms: 3200, visible: shown },
            { ms: shown ? 2196 : 2300, visible: shown },
        ]
        const { actions, run } = fixture('ios', false, null, reads)
        const result = await run()
        assert.equal(reads.length, 0)
        assert.equal(result.focusMs, 8400)
        assert.equal(result.keyboardStableMs, shown ? 2396 : 2500)
        assert.deepEqual(actions, shown ? ['tap', 'toggle_keyboard', 'toggle_keyboard', 'type_text']
            : ['tap', 'toggle_keyboard', 'type_text', 'toggle_keyboard'])
    }
})

test('iOS cannot toggle one millisecond before the visible or hidden interval is complete', async () => {
    for (const visible of [true, false]) {
        const minimum = visible ? 400 : 2500
        const reads = [{ ms: 1, visible }, { ms: minimum - 201, visible }, { ms: 0, visible }]
        const { run } = fixture('ios', visible, null, reads)
        const result = await run()
        assert.equal(reads.length, 0)
        assert.equal(result.keyboardStableMs, minimum + 199)
    }
})

test('iOS rejects late focus or confirmation even if the field matches and the keyboard changes', async () => {
    for (const reads of [
        [{ ms: 10_000, visible: true }],
        [{ ms: 3000, visible: true }, { ms: 9800, visible: true }],
        [{ ms: 3000, visible: false }, { ms: 5800, visible: true }, { ms: 3800, visible: true }],
        [{ ms: 3000, visible: true }, { ms: 1800, visible: true, focused: false },
            { ms: 2800, visible: true }, { ms: 4800, visible: true }],
    ]) {
        const stage = reads.length === 1 ? /confirm focus state/ : /confirm stable keyboard after focus/
        const { actions, run } = fixture('ios', false, null, reads)
        await assert.rejects(run(), stage)
        assert.deepEqual(actions, ['tap'])
    }
})

test('iOS requires an unfocused baseline and focused readback before typing', async () => {
    for (const [failure, expected] of [
        ['focused-before-tap', []],
        ['blurred-before-typing', ['tap', 'toggle_keyboard']],
    ]) {
        const { actions, run } = fixture('ios', false, failure)
        await assert.rejects(run(), /Pulse did not confirm|already focused/)
        assert.deepEqual(actions, expected)
    }
})

test('each tree read has only the time left after the previous observation and wait', async () => {
    let elapsed = 0
    const timeouts = [], waits = []
    const read = (name, fields, timeout) => {
        assert.equal(name, 'query_ui_tree')
        timeouts.push(timeout)
        elapsed += timeouts.length === 1 ? 9799 : 1
        return 'unrelated screen'
    }
    const sleep = ms => { waits.push(ms); elapsed += ms }
    await assert.rejects(checkKeyboard('ios', read, () => {}, { sleep, now: () => elapsed }), /confirm an empty field/)
    assert.deepEqual(timeouts, [10000, 1])
    assert.deepEqual(waits, [200])
    assert.equal(elapsed, 10000)
})

test('a poll delay cannot outlast the observation or trigger another read', async () => {
    let elapsed = 0, count = 0
    const read = () => { elapsed += 9999; count++; return 'unrelated screen' }
    const sleep = ms => { elapsed += ms }
    await assert.rejects(checkKeyboard('ios', read, () => {}, { sleep, now: () => elapsed }), /confirm an empty field/)
    assert.equal(elapsed, 10000)
    assert.equal(count, 1)
})

test('a focus read refusal reports its remaining time without repeating the tap or exposing the tree', async () => {
    for (const later of [false, true]) {
        let elapsed = 0, reads = 0
        const reports = [], actions = []
        const refusal = new Error('device refused')
        const send = (name, fields, timeout) => {
            if (name !== 'query_ui_tree') return actions.push(name)
            if (!actions.length) return 'Pulse input Pulse keyboard hidden Pulse value []'
            if (later && ++reads === 1) {
                elapsed += 9799
                return 'Pulse input private page text'
            }
            assert.equal(timeout, later ? 1 : 10000)
            elapsed += later ? 1 : 10526
            throw refusal
        }
        const run = checkKeyboard('ios', send, () => {}, {
            sleep: ms => { elapsed += ms }, now: () => elapsed, onReadFailure: data => reports.push(data),
        })
        await assert.rejects(run, error => error === refusal)
        assert.deepEqual(actions, ['tap'])
        assert.deepEqual(reports, [{
            stage: 'focus state', reads: later ? 2 : 1, timeoutMs: later ? 1 : 10000,
            elapsedMs: later ? 10000 : 10526,
            previous: later ? { field: true, shown: false, hidden: false, matched: false, focused: false,
                empty: false, digits: false } : null,
        }])
    }
})

test('a focus read cannot start if checking Watch leaves less than one millisecond', async () => {
    let now = 0, afterTap = 0
    const calls = []
    const send = name => {
        calls.push(name)
        return 'Pulse input Pulse keyboard hidden Pulse value []'
    }
    const check = () => {
        if (calls.at(-1) === 'tap' && ++afterTap === 2) now += 9999.5
    }
    await assert.rejects(checkKeyboard('ios', send, check, { now: () => now }), /confirm focus state/)
    assert.deepEqual(calls, ['query_ui_tree', 'tap'])
})

test('a cold iOS accessibility read must find the unused Pulse field on the same Watch', async () => {
    const valid = 'Pulse input Pulse keyboard hidden Pulse value [] extra private text'
    for (const [tree, elapsed, failure] of [
        [valid, 12345], [{ label: valid }, 59999],
        [valid, 60000, /deadline/], [valid, 60001, /deadline/],
        [valid.replace('[]', '[1]'), 1, /Pulse/],
        [valid.replace('[]', '[] focused'), 1, /Pulse/],
        [valid.replace('Pulse input', 'other'), 1, /Pulse/],
        [valid.replace('hidden', 'visible'), 1, /Pulse/],
        [valid + ' Pulse keyboard visible', 1, /Pulse/],
    ]) {
        let now = 4, checks = 0, reads = 0
        const result = firstIOSRead(async timeout => {
            assert.equal(timeout, 60000)
            reads++
            now += elapsed
            return tree
        }, () => checks++, () => now)
        if (failure) {
            await assert.rejects(result, error => {
                assert.match(error.message, failure)
                assert.doesNotMatch(error.message, /extra|private|Pulse input/)
                return true
            })
        } else assert.equal(await result, elapsed)
        assert.equal(checks, 2)
        assert.equal(reads, 1)
    }
})

test('a cold iOS read cannot proceed after a missing reply or Watch loss', async () => {
    for (const stage of ['before', 'after', 'lost']) {
        let reads = 0
        const run = firstIOSRead(async () => {
            reads++
            if (stage === 'lost') throw new Error('lost')
            return 'Pulse input Pulse keyboard hidden Pulse value []'
        }, () => {
            if (stage === (reads ? 'after' : 'before')) throw new Error('closed')
        })
        await assert.rejects(run, stage === 'lost' ? /lost/ : /closed/)
        assert.equal(reads, stage === 'before' ? 0 : 1)
    }
})
