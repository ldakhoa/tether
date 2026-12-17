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
    default: return 'operation refused'
    }
}
