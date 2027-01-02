import assert from 'node:assert/strict'
import { setTimeout as delay } from 'node:timers/promises'

// The first tree enables guest accessibility. The first edit may read
// and write guest AutoFill preferences and check for a password sheet.
// Use RemoteToolLimits.timeout for each cold operation inside the frame
// budget. Every subsequent observation still has its own 10 s deadline.
const coldIOSReplyMs = 60000

export async function firstIOSRead(read, check, now = () => performance.now()) {
    check()
    const start = now()
    const tree = await read(coldIOSReplyMs)
    check()
    const elapsed = now() - start
    assert.ok(elapsed < coldIOSReplyMs, 'First iOS accessibility read reached the 60 s deadline')
    const value = typeof tree === 'string' ? tree : JSON.stringify(tree)
    assert.ok(value?.includes('Pulse input') && value.includes('Pulse value []') && !value.includes('Pulse value [] focused') &&
        value.includes('Pulse keyboard hidden') && !value.includes('Pulse keyboard visible'),
        'First iOS accessibility read did not confirm the empty Pulse field')
    return Math.round(elapsed)
}

// Never repeat a mutation, even after an ambiguous reply. Only observe the tree
// while waiting for the guest to settle. Keep trees out of diagnostics.
export async function checkKeyboard(platform, call, check, {
    sleep = delay, now = () => performance.now(), onReadFailure,
} = {}) {
    assert.ok(['android', 'ios'].includes(platform))
    const text = '827146'
    let maxTreeBytes = 0, tapped = false
    const timing = {}
    async function send(name, fields, timeout) {
        check()
        const result = await call(name, fields, timeout)
        check()
        return result
    }
    async function observe(stage, visible, typed, focus) {
        const budget = 10000
        const expected = 'Pulse value [' + (typed ? text : '') + ']'
        const began = focus?.observed ?? now()
        const deadline = began + budget
        let snapshot, previous = focus?.shown, since = began, reads = 0
        const pause = async () => {
            const left = Math.floor(deadline - now())
            if (left > 0) await sleep(Math.min(200, left))
        }
        if (focus) await pause()
        while (true) {
            check()
            const start = now()
            const timeout = Math.floor(deadline - start)
            if (timeout < 1) break
            reads++
            let tree
            try {
                tree = await call('query_ui_tree', undefined, timeout)
            } catch (error) {
                // A device refusal or a lost reply never reaches the late-tree check.
                // Keep the original failure and report only timing and fixture flags.
                onReadFailure?.({ stage, reads, timeoutMs: timeout, elapsedMs: Math.round(now() - began),
                    previous: snapshot ?? null })
                throw error
            }
            check()
            const value = typeof tree === 'string' ? tree : JSON.stringify(tree)
            maxTreeBytes = Math.max(maxTreeBytes, Buffer.byteLength(value))
            const shown = value.includes('Pulse keyboard visible')
            const hidden = value.includes('Pulse keyboard hidden')
            assert.ok(!(shown && hidden), 'Conflicting keyboard states')
            const observed = now()
            const field = value.includes('Pulse input')
            // The app echoes the full edited value, excluding suggestions,
            // partial matches and a successful delivery to the wrong control.
            const matched = value.includes(expected)
            const focused = value.includes(expected + ' focused')
            const current = { field, shown, hidden, matched, focused, empty: value.includes('Pulse value []'), digits: value.includes(text) }
            if (observed >= deadline) {
                // Record only fixture predicates. A late match is a failure,
                // but distinguish it from a stale or unrelated screen.
                const states = { previous: snapshot ?? null, late: current }
                throw new Error('Pulse did not confirm ' + stage + '. Tree read ' + reads + ' took ' +
                    Math.round(observed - start) + ' ms and reached the ' + budget + ' ms deadline. ' +
                    JSON.stringify(states))
            }
            snapshot = current
            // Pulse reports focus even with the iOS software keyboard hidden.
            // The field must acquire it on our tap and keep it through toggles.
            if (platform === 'ios' && !tapped && focused) throw new Error('Pulse field already focused before tap')
            if ((shown || hidden) && field && matched && (platform !== 'ios' || focused === tapped)) {
                if (visible === shown) return shown
                if (visible === undefined && focused) {
                    // After hardware input, a visible keyboard already meets
                    // the goal. A hidden one must be stable before a new toggle.
                    if (typed && shown) return true
                    // Only the first timely empty focus starts a second window.
                    if (!typed && !focus) {
                        timing.focusMs = Math.round(observed - began)
                        return { shown, observed }
                    }
                    // A change restarts the stability interval, never the deadline.
                    if (previous !== shown) since = observed
                    else if (observed - since >= (shown ? 400 : 2500)) {
                        if (!typed) timing.keyboardStableMs = Math.round(observed - began)
                        return shown
                    }
                    previous = shown
                } else previous = undefined
            } else previous = undefined
            await pause()
        }
        throw new Error('Pulse did not confirm ' + stage + ' ' + JSON.stringify(snapshot))
    }
    await observe('an empty field', false, false)
    await send('tap', { label: 'Pulse input' })
    tapped = true
    if (platform === 'ios') {
        // Simulator may have a hardware keyboard attached. Make a round trip
        // from the observed state so both toggle directions are exercised.
        const focus = await observe('focus state', undefined, false)
        const visible = await observe('stable keyboard after focus', undefined, false, focus)
        if (visible) {
            await send('toggle_keyboard')
            await observe('keyboard dismissal', false, false)
        }
        await send('toggle_keyboard')
        await observe('keyboard display', true, false)
        const started = now()
        await send('type_text', { text }, coldIOSReplyMs)
        const elapsed = now() - started
        assert.ok(elapsed < coldIOSReplyMs, 'First iOS typing reply reached the 60 s deadline')
        timing.typeReplyMs = Math.round(elapsed)
        // SimulatorSession sends hardware keystrokes. If Pulse confirms
        // the exact focused edit with the keyboard now hidden, show it
        // once and still require the full value with the keyboard visible.
        timing.keyboardHiddenAfterTyping = !(await observe('typed text', undefined, true))
        if (timing.keyboardHiddenAfterTyping) {
            await send('toggle_keyboard')
            await observe('typed text after keyboard display', true, true)
        }
        if (!visible) {
            await send('toggle_keyboard')
            await observe('text after dismissal', false, true)
        }
    } else {
        await observe('keyboard display', true, false)
        await send('type_text', { text })
        await observe('typed text', true, true)
        await send('hide_keyboard')
        await observe('text after dismissal', false, true)
    }
    return { keyboard: 'verified', maxTreeBytes, ...timing }
}
