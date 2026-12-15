// The driver and CLI share stderr. Report fixed categories only. Raw
// output can contain the Watch link, private paths and device identifiers.
const diagnostics = new Map([
    ['Boot result unknown. Release was not confirmed.', 'boot result unknown and release unconfirmed'],
    ['Device ownership check timed out.', 'ownership check timeout'],
    ['Fleet connection lost. Check the device state before repeating any input.', 'connection lost'],
    ['No unique local device matches this lease. Run on the joined Mac as the same user, with an updated host.', 'local proof mismatch or refusal'],
    ['External command exceeded its time limit.', 'command timeout'],
    ['Run cancelled.', 'cancelled'],
    ['Fleet run cancelled. Check the device state before repeating any input.', 'cancelled'],
    ['Device connection lost. Release was not confirmed.', 'release unconfirmed'],
    ['The Mac did not confirm device release; closing the connection.', 'release unconfirmed'],
])

export function suiteDiagnostics(stderr) {
    const prefix = 'tether-fleet: '
    const labels = new Set()
    for (const line of stderr.split(/\r?\n/)) {
        if (!line.startsWith(prefix)) continue
        const label = diagnostics.get(line.slice(prefix.length))
        if (label) labels.add(label)
    }
    return [...labels]
}
