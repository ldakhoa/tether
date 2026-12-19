// A long, repeatable run of what people and agents do to one shared device: several clients take
// it in turn through the hub's queue, watch its stream, send input and release it, then a short
// phase of interruptions. The caller owns the hub, the Mac and the clients; this file owns the
// timing, the bookkeeping that an outside sampler reads, and the timings of each recovery.
import assert from 'node:assert/strict'
import { appendFileSync, mkdirSync, renameSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

// How long each client keeps the device, in milliseconds. Different lengths keep the queue moving
// instead of settling into a fixed rotation.
export const holdTimes = [3000, 5000, 4000, 6000]
export const pauseTimes = [300, 900, 1500]

export function sustainedSeconds(env) {
    if (env.TETHER_SUSTAINED_SECONDS === undefined) return 0
    const seconds = Number(env.TETHER_SUSTAINED_SECONDS)
    assert.ok(Number.isInteger(seconds) && seconds >= 30 && seconds <= 14_400,
        'TETHER_SUSTAINED_SECONDS must be a whole number from 30 to 14400')
    return seconds
}

// The files an outside sampler reads. Each is replaced whole, so a reader never sees half a line.
export function ledger(directory) {
    mkdirSync(directory, { recursive: true })
    const replace = (name, text) => {
        const file = join(directory, name)
        writeFileSync(file + '.new', text)
        renameSync(file + '.new', file)
    }
    return {
        directory,
        pids: roles => replace('pids.txt', Object.entries(roles).filter(([, pid]) => Number.isInteger(pid) && pid > 0)
            .map(([role, pid]) => role + ' ' + pid + '\n').join('')),
        hubState: path => replace('hub-state.txt', path + '\n'),
        phase: name => replace('phase.txt', name + '\n'),
        clients: ({ waiting, holding }) => replace('clients.txt', `waiting=${waiting} holding=${holding}\n`),
        hubView: ({ rows, busy }) => replace('hub-view.txt', `rows=${rows} busy=${busy}\n`),
        // One line per finished step: when, what, how long it took, and what it said.
        event: (kind, fields = {}) => appendFileSync(join(directory, 'events.csv'),
            [new Date().toISOString(), kind, ...Object.entries(fields).map(([key, value]) =>
                key + '=' + String(value).replace(/[\n\r,]/g, ' ').slice(0, 160))].join(',') + '\n'),
    }
}

const ms = value => Math.round(value)

// The harness's `call` throws on an error reply unless told to expect one. A long run records a
// refusal or a lost reply and carries on, so this turns either into { error }.
export const soft = call => async (sessionId, name, fields = {}, timeout) => {
    try {
        const reply = await call(sessionId, name, fields, false, timeout)
        return reply
    } catch (error) {
        return { error: String(error?.message ?? error).slice(0, 200) }
    }
}

// One client's turn after turn: queue for the device, watch it, tap and swipe, release.
export async function worker({ name, call, target, watch, ledger: book, counts, now = () => performance.now(), sleep = delay, stop }) {
    const { sessionId, revision } = target
    let turn = 0
    while (now() < stop) {
        const hold = holdTimes[(turn + name.length) % holdTimes.length]
        const started = now()
        counts.waiting++
        book.clients(counts)
        let session
        try {
            session = await call(sessionId, 'connect_device', { revision, waitSeconds: 30 }, 45_000)
        } finally {
            counts.waiting--
        }
        if (!session?.watchUrl) {
            book.event('queue_refused', { client: name, after_ms: ms(now() - started), reply: session?.error ?? session })
            counts.refused++
            await sleep(1000)
            continue
        }
        counts.holding++
        book.clients(counts)
        const granted = now()
        try {
            const sample = {}
            await watch(session.watchUrl, sample, async check => {
                const end = now() + hold
                for (let step = 0; now() < end; step++) {
                    check()
                    const action = step % 4
                    const reply = action === 0 ? await call(sessionId, 'tap', { x: 120, y: 240 })
                        : action === 1 ? await call(sessionId, 'swipe', { from_x: 200, from_y: 700, to_x: 200, to_y: 300 })
                        : action === 2 ? await call(sessionId, 'query_ui_tree')
                        : await call(sessionId, 'tap', { x: 200, y: 400 })
                    counts.inputs++
                    if (reply?.error) {
                        counts.inputErrors++
                        if (counts.inputErrors <= 20) book.event('input_error', { client: name, turn, step, message: reply.error })
                    }
                    await sleep(250)
                }
            })
            counts.frames += sample.additionalFrames ?? 0
            counts.grantMs.push(ms(granted - started))
            counts.turns++
        } catch (error) {
            counts.errors++
            book.event('turn_error', { client: name, turn, message: error?.message ?? error })
        } finally {
            try {
                const reply = await call(sessionId, 'disconnect_device', {}, 20_000)
                if (reply?.error) book.event('release_error', { client: name, turn, message: reply.error })
            } catch (error) {
                book.event('release_error', { client: name, turn, message: error?.message ?? error })
            }
            counts.holding--
            book.clients(counts)
        }
        turn++
        await sleep(pauseTimes[turn % pauseTimes.length])
    }
}

// The sustained phase: every client keeps asking for the device until the time is up.
export async function sustained({ seconds, clients, target, watch, ledger: book, now = () => performance.now(), sleep = delay }) {
    const counts = { waiting: 0, holding: 0, turns: 0, errors: 0, refused: 0, inputs: 0, inputErrors: 0, frames: 0, grantMs: [] }
    book.phase('sustained')
    const stop = now() + seconds * 1000
    await Promise.all(clients.map(({ name, call }) =>
        worker({ name, call, target, watch, ledger: book, counts, now, sleep, stop })))
    book.clients({ waiting: 0, holding: 0 })
    const sorted = [...counts.grantMs].sort((a, b) => a - b)
    const at = fraction => sorted[Math.min(sorted.length - 1, Math.floor(fraction * sorted.length))]
    const summary = {
        turns: counts.turns, errors: counts.errors, refused: counts.refused, inputs: counts.inputs, inputErrors: counts.inputErrors, frames: counts.frames,
        grantMedianMs: at(0.5), grantP95Ms: at(0.95), grantMaxMs: sorted.at(-1),
    }
    book.event('sustained_done', summary)
    return summary
}

// How long after a fault a new client can take the device again. `rows` lists the hub's view of
// the device, `take` is one connect attempt from a client that has not held it, and both return at
// once; this polls them until the hub shows the device free and a take succeeds.
export async function recovery({ rows, take, name, timeoutMs = 240_000, now = () => performance.now(), pause = 250 }) {
    const started = now()
    let freeMs
    for (;;) {
        assert.ok(now() - started < timeoutMs, 'the device did not come back within ' + timeoutMs + ' ms')
        const row = (await rows().catch(() => [])).find(item => item.name === name)
        if (row && !row.busy && row.state === 'booted') {
            freeMs ??= ms(now() - started)
            const session = await take(row).catch(() => undefined)
            if (session) return { freeMs, takenMs: ms(now() - started), session, row }
        }
        await delay(pause)
    }
}

// The whole drill. `ops` is what the caller can do to its own processes:
//   name                            the device's name in the hub's rows
//   hubState                        the hub's state folder, for an outside `status` query
//   newClient(label)                -> { call, agent }  a fresh agent connection on its own token
//   rows()                          -> the hub's device rows
//   watch(url, sample, during)      -> bytes of the first frame; `during` runs while the viewer is open
//   stopHub(), crashHub(), restartHub(), killDaemon(), startDaemon()
//   pids()                          -> { hub, daemon, emulator } process ids now
export async function drill({ seconds, ops, directory, rounds = 3, settleMs = 15_000, kills = 3, hubStops = 1, hubCrashes = 1, daemonKills = 1 }) {
    const book = ledger(directory)
    const agents = new Map()
    const publish = () => book.pids({ ...ops.pids(), ...Object.fromEntries([...agents].map(([label, client]) => [label, client.agent.pid])) })
    const open = async label => {
        const client = await ops.newClient(label)
        const wrapped = { agent: client.agent, call: soft(client.call) }
        agents.set(label, wrapped)
        publish()
        return wrapped
    }
    const retire = label => {
        const agent = agents.get(label)?.agent
        agents.delete(label)
        if (agent && agent.exitCode === null && agent.signalCode === null) agent.kill('SIGKILL')
        publish()
    }
    const find = async () => {
        const row = (await ops.rows()).find(item => item.name === ops.name)
        assert.ok(row, 'the device is missing from the hub')
        return row
    }
    const poll = setInterval(() => {
        ops.rows().then(rows => book.hubView({ rows: rows.length, busy: rows.filter(row => row.busy).length }), () => {})
    }, 5000)
    poll.unref()
    book.hubState(ops.hubState)
    publish()

    const clients = []
    for (const label of ['mcp-a', 'mcp-b', 'mcp-c']) clients.push({ name: label, ...await open(label) })
    const summary = await sustained({ seconds, clients, target: await find(), watch: ops.watch, ledger: book })
    for (const { name } of clients) retire(name)

    book.phase('interruption')
    const results = []
    let round = 0
    const record = (kind, fields) => {
        results.push({ kind, ...fields })
        book.event('interruption', { kind, ...fields })
    }
    const hold = async label => {
        const row = await find()
        const client = await open(label)
        const session = await client.call(row.sessionId, 'connect_device', { revision: row.revision })
        assert.ok(session.watchUrl, 'the holder did not get the device: ' + JSON.stringify(session))
        await client.call(row.sessionId, 'tap', { x: 120, y: 240 })
        return { client, row }
    }
    // Poll until the hub shows the device free and a client that never held it takes it, report the
    // times from the fault, then give it back.
    const recover = async (kind, started, label, extra = {}) => {
        const lead = performance.now() - started
        const result = await recovery({
            rows: ops.rows, name: ops.name,
            take: async row => {
                const client = agents.get(label) ?? await open(label)
                const reply = await client.call(row.sessionId, 'connect_device', { revision: row.revision }, 20_000)
                return reply?.watchUrl ? reply : undefined
            },
        })
        assert.ok(await ops.watch(result.session.watchUrl, {}, async () => {}), 'no frame from the retaken device')
        await agents.get(label).call(result.row.sessionId, 'disconnect_device', {}, 20_000)
        retire(label)
        record(kind, { round, ...extra, to_free_ms: ms(lead) + result.freeMs, to_taken_ms: ms(lead) + result.takenMs })
    }

    for (round = 1; round <= rounds; round++) {
        for (let index = 1; index <= kills; index++) {
            const victim = `victim-${round}-${index}`
            const holder = await hold(victim)
            const kind = ['client-kill-with-waiter', 'client-kill-idle', 'client-kill-mid-input'][(index - 1) % 3]
            if (kind === 'client-kill-with-waiter') {
                const waiter = await open(`waiter-${round}-${index}`)
                const wait = waiter.call(holder.row.sessionId, 'connect_device',
                    { revision: holder.row.revision, waitSeconds: 60 }, 70_000)
                let early = false
                wait.then(() => { early = true })
                await delay(1500)
                assert.ok(!early, 'the waiting client got the device while another client still held it')
                const started = performance.now()
                agents.get(victim).agent.kill('SIGKILL')
                const granted = await wait
                assert.ok(granted.watchUrl, 'the queued client was not granted the device: ' + JSON.stringify(granted))
                record(kind, { round, to_taken_ms: ms(performance.now() - started) })
                await waiter.call(holder.row.sessionId, 'disconnect_device', {}, 20_000)
                retire(`waiter-${round}-${index}`)
                retire(victim)
                continue
            }
            if (kind === 'client-kill-mid-input') {
                ;(async () => {
                    while (!(await holder.client.call(holder.row.sessionId, 'swipe',
                        { from_x: 200, from_y: 700, to_x: 200, to_y: 300 }, 5000)).error);
                })()
                await delay(1500)
            }
            const started = performance.now()
            agents.get(victim).agent.kill('SIGKILL')
            await recover(kind, started, `taker-${round}-${index}`)
            retire(victim)
        }

        for (let index = 0; index < hubStops; index++) {
            await hold(`hold-hub-stop-${round}`)
            const started = performance.now()
            await ops.stopHub()
            const exited = ms(performance.now() - started)
            await delay(3000)
            await ops.restartHub()
            publish()
            retire(`hold-hub-stop-${round}`)
            await recover('hub-stop-and-restart-while-held', started, `taker-hub-stop-${round}`, { hub_exit_ms: exited })
        }
        for (let index = 0; index < hubCrashes; index++) {
            await hold(`hold-hub-crash-${round}`)
            const started = performance.now()
            await ops.crashHub()
            await delay(3000)
            await ops.restartHub()
            publish()
            retire(`hold-hub-crash-${round}`)
            await recover('hub-kill-and-restart-while-held', started, `taker-hub-crash-${round}`)
        }
        for (let index = 0; index < daemonKills; index++) {
            await hold(`hold-daemon-${round}`)
            const started = performance.now()
            await ops.killDaemon()
            await delay(2000)
            await ops.startDaemon()
            publish()
            retire(`hold-daemon-${round}`)
            await recover('mac-daemon-kill-and-restart-while-held', started, `taker-daemon-${round}`)
        }
    }

    // Stay long enough for an outside sampler to read the hub once more with every client gone.
    book.phase('final')
    await delay(settleMs)
    clearInterval(poll)
    const rows = await ops.rows()
    const row = rows.find(item => item.name === ops.name)
    const final = { rows: rows.length, busy: rows.filter(item => item.busy).length, device_free: Boolean(row && !row.busy) }
    record('final-hub-view', final)
    for (const label of [...agents.keys()]) retire(label)
    book.event('drill_done', { turns: summary.turns })
    return { summary, interruptions: results, ...final }
}
