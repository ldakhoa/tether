// Keep the outcome of the operation even if its circuit also fails to
// release. Releasing is attempted exactly once, including on a lost reply.
export async function exerciseAndRelease(exercise, release) {
    const errors = []
    try {
        await exercise()
    } catch (error) {
        errors.push(error)
    }
    try {
        await release()
    } catch (error) {
        errors.push(error)
    }
    if (errors.length === 2) {
        throw new AggregateError(errors, 'Both the frame check and device release failed, in that order.')
    }
    if (errors.length) throw errors[0]
}

export async function measureTaps(input, check, taps, { call, platform, keyboard, diagnostic }) {
    try {
        return await input.measure(check, () => call('tap', { x: 120, y: 240 }), taps)
    } catch (error) {
        if (keyboard && platform === 'ios') {
            // A cold accessibility read can keep the device busy after the
            // client stops waiting. Leave it free for the one disconnect.
            diagnostic('Pulse Watch ' + JSON.stringify(input.observation()))
        } else if (keyboard) {
            // The observation is optional. A closed Watch or a
            // missing tree must not hide the original tap error.
            try {
                check()
                const tree = JSON.stringify(await call('query_ui_tree'))
                diagnostic('Pulse controls ' + JSON.stringify({
                    field: tree.includes('Pulse input'), target: tree.includes('Fleet timing target'),
                    hidden: tree.includes('Pulse keyboard hidden'), shown: tree.includes('Pulse keyboard visible'),
                }))
            } catch {
                diagnostic('Pulse controls unavailable after the failed tap')
            }
        }
        throw error
    }
}

// A tool error can contain private screen text. Only name exact static
// client failures, never the reply itself or a partial match.
export function frameRefusal(text) {
    switch (text) {
    case 'Call connect_device for this sessionId first.': return 'no current hold'
    case 'The device connection ended. Call connect_device again and check the device state before repeating any input.':
        return 'connection ended'
    case 'Cancelled. Check the device state before continuing.': return 'cancelled'
    case 'The Mac denied this operation or the hold ended.': return 'Mac denial or ended hold'
    case "Check the device tool's arguments.": return 'invalid arguments'
    case 'Cancelled.': return 'cancelled'
    case 'The device operation failed. Check the device state and refresh the UI tree.': return 'device operation failed'
    case 'This UI tree exceeds 2 MiB.': return 'tree too large'
    case 'The device did not answer in time. Read the UI tree before repeating any input.':
        return 'no answer from the device in time'
    case 'The device has no app in front yet. It may still be starting: wait a moment, then read the UI tree again.':
        return 'no app in front yet'
    case 'The device is not running. Boot it first.': return 'device not running'
    case 'This device does not support that operation.': return 'unsupported on this device'
    case 'Another device call is still running.': return 'another call still running'
    case 'Unsupported device operation or arguments.': return 'unsupported operation or arguments'
    case 'occluded: the target is covered. No touch was sent.': return 'target covered'
    case 'unstable: could not confirm the target. No touch was sent.': return 'target not confirmed'
    case 'disabled: the target is disabled. No touch was sent.': return 'target disabled'
    default: return 'operation refused'
    }
}
