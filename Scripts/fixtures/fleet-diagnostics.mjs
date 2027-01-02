// The driver and CLI share stderr. Report fixed categories only. Raw
// output can contain the Watch link, private paths and device identifiers.
import { readdirSync } from 'node:fs'

// tether-fleet run distinguishes admission refusal from a command that lost its device.
export const suiteExit = Object.freeze({ NO_DEVICE: 11, HOLD_LOST: 12 })

export function assertShutdownComplete(store) {
    let entries
    try {
        entries = readdirSync(store)
    } catch {
        throw new Error('cannot inspect shutdown store')
    }
    if (entries.length) throw new Error('pending shutdown marker')
}

export function readMcpReply(agent, id) {
    if (agent.exitCode !== null || agent.signalCode) throw new Error('MCP process exited before reply')
    try {
        const reply = agent.output.split('\n').slice(0, -1).map(line => JSON.parse(line)).find(row => row.id === id)
        if (reply?.error !== undefined) throw new Error()
        return reply
    } catch {
        throw new Error('invalid MCP reply')
    }
}

export function checkedMcpText(reply, failure) {
    if (Boolean(reply?.isError) !== failure) throw new Error('unexpected MCP tool outcome')
    const text = reply?.content?.[0]?.text
    if (typeof text !== 'string') throw new Error('missing MCP tool result')
    if (!text.startsWith('{')) return text
    try {
        return JSON.parse(text)
    } catch {
        throw new Error('invalid MCP tool result')
    }
}

const diagnostics = new Map([
    ['The Mac could not boot the held device. Check Mac approval and fleet support.', 'boot refused or failed'],
    ['Fleet readiness check failed. Check the hold, build and platform.', 'readiness failed'],
    ['Simulator inventory deadline exceeded.', 'inventory deadline exceeded'],
    ['Cannot read simulator inventory.', 'inventory unreadable'],
    ['Invalid simctl JSON.', 'inventory invalid JSON'],
    ['Missing simctl devices.', 'inventory missing devices'],
    ['Cannot list available simulators with simctl.', 'inventory failed'],
    ['TETHER_SIM_DEVICE_SET must name an existing absolute directory.', 'invalid device set'],
    ['Live sharing failed. Check the hub and Mac watch limits.', 'live sharing failed'],
    ["Fleet admission timed out. Check the Mac's load and device limits.", 'admission timeout'],
    ['Cannot hold this device. Check availability and the device control token.', 'hold failed'],
    ['Cannot start the test command.', 'command start failed'],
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

const pendingSeed = 'ios network-cache-pending seed'

export function suiteDiagnostics(stderr) {
    const prefix = 'tether-fleet: '
    const labels = new Set()
    for (const line of stderr.split(/\r?\n/)) {
        if (line === 'worker check: ' + pendingSeed) labels.add('private cache disk count pending at seed')
        if (!line.startsWith(prefix)) continue
        const message = line.slice(prefix.length)
        const run = /^(Preparing|Started) Fleet run [a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.exec(message)
        if (run) labels.add(run[1].toLowerCase() === 'preparing' ? 'preparing run' : 'started run')
        const label = diagnostics.get(message)
        if (label) labels.add(label)
    }
    return [...labels]
}

const bootStages = new Set(['starting', 'state', 'bootstatus', 'display', 'interface', 'ready'])

export function simulatorBootStages(output) {
    const stages = []
    for (const line of output.split('\n').slice(0, -1)) {
        let record
        try { record = JSON.parse(line) } catch { continue }
        if (record?.event === 'simulator_boot' && bootStages.has(record.stage)) stages.push(record.stage)
    }
    return stages
}

const checks = new Set([
    'login install', 'login fresh', 'login login', 'login resume', 'fresh install',
    'runtime permission', 'camera declaration', 'camera user', 'runtime section', 'camera override',
    'initial state', 'no inherited proxy', 'initial background', 'private storage', 'runtime grant',
    'background policy', 'local proxy', 'airplane mode', 'ios private inventory', 'ios private identity',
    'ios inventory', 'ios identity', 'ios device not listed',
    'ios fresh install', 'ios camera grant', 'ios microphone denial', 'ios location grant', 'ios reinstall',
])

export function lastWorkerCheck(stderr) {
    let last
    for (const line of stderr.split(/\r?\n/)) {
        const match = /^(?:Error: |AssertionError \[ERR_ASSERTION\]: )?worker check: (.+)$/.exec(line)
        if (!match) continue
        const stage = match[1]
        if (checks.has(stage)
            || /^ios (?:seed|resume|reinstall) (?:container|status)$/.test(stage)
            || stage === pendingSeed
            || /^ios (?:cookie|pasteboard|network-(?:inherited|http|listener|cache(?:-directory|-open|-content|-disk|-capacity|-policy|-port|-flush|-lookup|-task)?|route)|unexpected status) (?:seed|resume|reinstall)$/.test(stage)
            || /^ios pasteboard sync (?:unsafe|deadline)$/.test(stage)
            || /^ios (?:private )?inventory (?:timeout|failed)$/.test(stage)
            || /^ios (?:bootstatus|install|get-app-container|launch|privacy|terminate|spawn) (?:seed|resume|reinstall)(?: timeout| deadline| exit \d{1,3}| failed)?$/.test(stage)) {
            last = 'worker check: ' + stage
        } else if (/^(?:(?:write|state)(?: -?\d+){1,3}|state(?: -?\d+){5})$/.test(stage)) {
            last = 'worker check: probe state failure'
        } else if (stage.startsWith('background modes ')) {
            last = 'worker check: background modes'
        }
    }
    return last
}

// Only expose the three numeric fields. The rest of stderr may contain
// private paths, Watch URLs or arbitrary output from the foreground suite.
export function admissionSample(stderr) {
    const prefix = 'tether-fleet: Admission '
    const lines = stderr.split(/\r?\n/).filter(line => line.startsWith(prefix))
    if (lines.length !== 1) return
    try {
        const value = JSON.parse(lines[0].slice(prefix.length))
        const { grants, requestToGrantUs, bootRequestUs } = value
        const duration = n => Number.isSafeInteger(n) && n >= 0
        if (Object.keys(value).length === 3 && Number.isSafeInteger(grants) && grants > 0
            && duration(requestToGrantUs) && (bootRequestUs === null || duration(bootRequestUs))) {
            return { grants, requestToGrantUs, bootRequestUs }
        }
    } catch {}
}

// A failed inventory may be the only timing available. Require one whole
// CLI record and never forward arbitrary output from the driver.
export function inventorySample(stderr) {
    const prefix = 'tether-fleet: Inventory '
    const lines = stderr.split(/\r?\n/)
    if (lines.pop().startsWith(prefix)) return
    const records = lines.filter(line => line.startsWith(prefix))
    if (records.length !== 1) return
    try {
        const text = records[0].slice(prefix.length)
        const value = JSON.parse(text)
        const { elapsedUs, proofAttempts } = value
        if (Object.keys(value).length !== 2 || JSON.stringify(value) !== text
            || !Number.isSafeInteger(elapsedUs) || elapsedUs < 0
            || !Number.isSafeInteger(proofAttempts) || proofAttempts < 0) return
        return { elapsedUs, proofAttempts }
    } catch {}
}

// Foreground commands share stderr. Never copy their strings into CI logs.
export function ownershipSample(stderr) {
    const prefix = 'tether-fleet: Ownership '
    const lines = stderr.split(/\r?\n/).filter(line => line.startsWith(prefix))
    if (lines.length !== 1) return
    try {
        const value = JSON.parse(lines[0].slice(prefix.length))
        const { checks, maxReplyUs, lastSentUs, lastReplyUs, lastElapsedUs } = value
        const duration = n => Number.isSafeInteger(n) && n >= 0
        if (Object.keys(value).length !== 5 || !duration(checks) || checks === 0
            || !duration(maxReplyUs) || !duration(lastElapsedUs)) return
        if (lastSentUs !== null && (!duration(lastSentUs) || lastSentUs > lastElapsedUs)) return
        if (lastReplyUs !== null && (lastSentUs === null || !duration(lastReplyUs)
            || lastReplyUs < lastSentUs || lastReplyUs > lastElapsedUs)) return
        return { checks, maxReplyUs, lastSentUs, lastReplyUs, lastElapsedUs }
    } catch {}
}

// A partial final proof is useful on timeout. Reject interleaved sequences,
// malformed samples and incomplete log lines. Each clock starts at receipt.
export function proofStages(stderr, role) {
    const stages = role === 'hub' ? ['received', 'dequeued', 'authorized', 'sent', 'header', 'forwarded']
        : role === 'host' ? ['received', 'provider', 'completed', 'replied']
        : role === 'callback' ? ['received', 'registry', 'renewed'] : null
    const prefix = role === 'callback' ? 'Fleet callback ' : 'Fleet proof '
    if (!stages) return
    let checks = 0
    let lastUs = {}
    const maxUs = {}
    let next = 0
    let previous = 0
    for (const line of stderr.split(/\r?\n/).slice(0, -1)) {
        if (!line.startsWith(prefix)) continue
        const match = /^([a-z]+) (\d+)$/.exec(line.slice(prefix.length))
        if (!match || match[1] !== stages[next]) return
        if (!next) {
            checks++
            lastUs = {}
            previous = 0
        }
        const us = Number(match[2])
        if (!Number.isSafeInteger(us) || us < previous) return
        const stage = stages[next]
        lastUs[stage] = us
        maxUs[stage] = Math.max(maxUs[stage] ?? 0, us)
        previous = us
        next = (next + 1) % stages.length
    }
    if (checks) return { checks, lastUs, maxUs }
}

// One suite can have several leases. Keep their order without reporting any
// identifiers or inferring that a disconnect request confirmed cleanup.
export function leaseEndings(stderr) {
    const records = []
    let sample
    for (const line of stderr.split(/\r?\n/).slice(0, -1)) {
        if (line.startsWith('Fleet renewal ')) {
            // The optional peak sample and ending are written under one lock.
            // A wake requests a poll. It does not attest to ownership or success.
            const match = /^Fleet renewal (\d+) (\d+) (\d+) (-|\d+) ([01])$/.exec(line)
            if (!match || sample) return []
            const [, elapsedUs, polls, pollUs, wake, ready] = match.map(Number)
            const firstWakeUs = match[4] === '-' ? null : wake
            if (![elapsedUs, polls, pollUs].every(Number.isSafeInteger) || pollUs > elapsedUs
                || (firstWakeUs !== null && (!Number.isSafeInteger(firstWakeUs) || firstWakeUs > elapsedUs))
                || (!polls && (ready || pollUs || firstWakeUs !== null))) return []
            sample = { elapsedUs, polls, pollUs, firstWakeUs, ready: Boolean(ready) }
            continue
        }
        if (!line.startsWith('Fleet lease ')) {
            if (sample) return []
            continue
        }
        const match = /^Fleet lease (Disconnect|RenewalDenied|RenewalTimeout|PeerDuringCall|PeerDuringFrame|Idle|ReadDenied|FrameUnverified|SessionTimeout|SessionIo|Interrupted) (\d+) (\d+)$/.exec(line)
        if (!match || records.length >= 32) return []
        const attempts = Number(match[2])
        const peakUs = Number(match[3])
        if (!Number.isSafeInteger(attempts) || !Number.isSafeInteger(peakUs)
            || (!attempts && (peakUs || match[1].startsWith('Renewal')))) return []
        if (sample && (!attempts || sample.elapsedUs !== peakUs)) return []
        records.push({ reason: match[1], attempts, peakUs, ...(sample && { slowest: sample }) })
        sample = undefined
    }
    return sample ? [] : records
}

// One completed, isolated MCP lease has exactly two stream summaries.
// Data counts are binary WebSocket payloads, excluding empty half-closes.
// Never copy arbitrary stderr (including tokens or device IDs) to a report.
export function wireSample(stderr) {
    const lines = stderr.split(/\r?\n/).slice(0, -1).filter(line => line.startsWith('Fleet wire '))
    if (lines.length !== 2) return
    const sample = {}
    for (const line of lines) {
        const match = /^Fleet wire (mac|mcp) received ([1-9]\d*) ([1-9]\d*) submitted ([1-9]\d*) ([1-9]\d*)$/.exec(line)
        if (!match || sample[match[1]]) return
        const values = match.slice(2).map(Number)
        if (!values.every(Number.isSafeInteger)) return
        const [received, maxReceivedBytes, submitted, maxSubmittedBytes] = values
        if (maxReceivedBytes > 65536 || maxSubmittedBytes > 65536) return
        sample[match[1]] = { received, maxReceivedBytes, submitted, maxSubmittedBytes }
    }
    return sample
}
