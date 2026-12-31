// What a customer's job does with the fleet: flows, a lease by hand, a wait in the queue, and
// what it notices when a worker, its own client or its token goes away.
import assert from 'node:assert/strict'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { APP, checkPackages } from './fleet.mjs'
import { shownWords, until } from './steps.mjs'

const REPOSITORY = new URL('../../../', import.meta.url).pathname
const TYPED = 'someone@example.com'
/// The button of Android's question about an app that does not respond.
const WAIT = 'android:id/aerr_wait'

const flow = (name, ...steps) => `version: 1\nname: ${name}\nsteps:\n${steps.map(step => `  - ${step}\n`).join('')}`
export const SIGN_IN = flow('Fill in the form', `launch: ${APP}`, 'visible: {label: Sign in, within: 60}',
    'tap: {label: Email}', `type: ${TYPED}`)
/// What Android says about its keyboard and about programs that do not answer.
const KEYBOARD = 'uptime; settings get secure default_input_method; ' +
    'dumpsys input_method | grep -m6 -E "mCurFocusedWindow=|mInputShown=|mBoundToMethod|mCurMethodId=|mVisibleBound"; ' +
    'logcat -d -t 6000 | grep -iE "Timeout waiting for IME|ANR in|not responding|am_kill|Killing|Force stopping|has died|installPackage|inputmethod.*(Start proc|died)|Fatal signal|FATAL" | cut -c1-200 | tail -n 14'
const MISSING = flow('Look for a button that is not there', `launch: ${APP}`,
    'visible: {label: Sign in, within: 60}', 'visible: {label: Not in this app, within: 3}')

// Only for SIGN_IN, one case on one worker with no retries. Never include the
// job's text, report values or a device name in this public diagnostic.
function signInStage(results) {
    const unknown = 'unknown stage'
    if (results.length > 1 << 20) return unknown
    let report
    try { report = JSON.parse(results) } catch { return unknown }
    if (report?.exit_code !== 2 || !Array.isArray(report.flows) || report.flows.length !== 1) return unknown
    const item = report.flows[0]
    const steps = item?.steps
    const names = ['launch', 'visible', 'tap', 'type']
    if (!Array.isArray(steps) || steps.length > names.length || item.attempts ||
        !steps.every((step, i) => step?.name === names[i] && (step.status === 'passed' ||
            (step.status === 'failed' && i === steps.length - 1)))) return unknown
    const assigned = typeof item.device === 'string' && item.device.length > 0
    if (!assigned && (Object.hasOwn(item, 'device') || steps.length)) return unknown
    let stage = unknown
    if (item.status === 'failed' && item.problem?.kind === 'environment') {
        if (!steps.length) stage = assigned ? 'assigned, before launch' : 'before device assignment'
        else if (steps.at(-1).status === 'failed') stage = names[steps.length - 1]
    } else if (item.status === 'passed' && steps.length === names.length && steps.at(-1).status === 'passed') {
        stage = 'steps passed'
    }
    return report.release_unconfirmed === true ? `${stage}, release unconfirmed` : stage
}

/// The flow action's own script, with what a job gives it. Returns its exit status, the JUnit
/// report and the other outputs.
async function action(fleet, name, inputs) {
    const folder = join(fleet.folder, 'client', name)
    mkdirSync(folder, { mode: 0o700 })
    const [output, summary] = ['output', 'summary.md'].map(file => join(folder, file))
    for (const file of [output, summary]) writeFileSync(file, '')
    const done = await fleet.run(['bash', join(REPOSITORY, '.github/actions/fleet-flow/run.sh')], {
        status: null, seconds: 900, cwd: folder,
        env: {
            ...fleet.clientEnv, CLIENT: fleet.programs.fleet, FLEET_ORIGIN: fleet.origin,
            CONTROL_TOKEN: fleet.control, WRITER_TOKEN: fleet.writer, UPLOAD: '', BUILD: '', APP_ID: '',
            PLATFORM: '', LABEL: '', PARALLEL: '1', WORKER_POLICY: 'single_use', QUEUE_SECONDS: '300',
            RETRIES: '0', DASHBOARD_ORIGIN: '', LINK_WORKFLOW: 'false', REQUIRE_REPORT: 'true',
            RUNNER_TEMP: folder, GITHUB_OUTPUT: output, GITHUB_STEP_SUMMARY: summary,
            GITHUB_SHA: '0123456789abcdef0123456789abcdef01234567', ...inputs,
        },
    })
    const outputs = Object.fromEntries(readFileSync(output, 'utf8').trim().split('\n').map(line => line.split(/=(.*)/s, 2)))
    const junit = outputs.junit ? readFileSync(outputs.junit, 'utf8') : ''
    if (junit) writeFileSync(join(fleet.logs, `${name}.junit.xml`), fleet.scrubber.clean(junit))
    const results = outputs.results ? readFileSync(outputs.results, 'utf8') : ''
    if (outputs.results) writeFileSync(join(fleet.logs, `${name}.results.json`), fleet.scrubber.clean(results))
    const text = name === 'ci-pass' && done.status === 2 && outputs['exit-code'] === '2'
        ? `Fleet sign-in exited 2 (${signInStage(results)}).` : done.text
    return { status: done.status, text, outputs, junit }
}

const attribute = (junit, name) => Number(new RegExp(`<testsuites?[^>]*\\b${name}="(\\d+)"`).exec(junit)?.[1])

export async function flows(fleet, steps, { apk }) {
    writeFileSync(join(fleet.folder, 'sign-in.yaml'), SIGN_IN)
    writeFileSync(join(fleet.folder, 'missing.yaml'), MISSING)

    await steps.run('login', 'a customer signs in with a token from the environment, and it is not stored', { needs: ['tokens'] }, async () => {
        await fleet.client(['login', fleet.origin])
        const saved = readFileSync(join(fleet.clientEnv.XDG_CONFIG_HOME, 'tether/fleet-origin'), 'utf8')
        assert.ok(!saved.includes(fleet.control), 'the token was written to the file')
        assert.equal(saved.trim(), fleet.origin)
        return (await fleet.client(['whoami'])).text
    })

    await steps.run('ci-pass', 'a CI job uploads its build, runs a flow and gets a JUnit report', { needs: ['ready', 'login'] }, async () => {
        const job = await action(fleet, 'ci-pass', { FLOWS: join(fleet.folder, 'sign-in.yaml'), UPLOAD: apk })
        fleet.build = job.outputs['build-id']
        assert.equal(job.status, 0, job.text)
        assert.ok(job.outputs['run-id'], 'the hub recorded the run')
        assert.deepEqual([attribute(job.junit, 'tests'), attribute(job.junit, 'failures')], [1, 0], job.junit)
        return `build ${fleet.build}, exit 0, JUnit: 1 test, 0 failures`
    })

    await steps.run('ci-fail', 'a second CI job whose expectation fails ends with 1 and says which', { needs: ['ready', 'login'] }, async () => {
        // The job waits five minutes for a device at most, and a slow machine needs longer to start one.
        await fleet.ready(1)
        const job = await action(fleet, 'ci-fail', {
            FLOWS: join(fleet.folder, 'missing.yaml'), ...fleet.build ? { BUILD: fleet.build } : { UPLOAD: apk },
        })
        fleet.build ??= job.outputs['build-id']
        assert.equal(job.status, 1, job.text)
        assert.equal(attribute(job.junit, 'failures'), 1, job.junit)
        assert.match(job.junit, /step 3 \(visible\)/)
        return 'exit 1, JUnit: 1 failure that names the step'
    })
}

// Android can ask about System UI even after the last action succeeded. Only
// tap the system's Wait button on this lease. Never type again to check a value.
const hasAlert = elements => elements.some(e => e.identifier === 'android:id/alertTitle')
const asking = elements => hasAlert(elements) && elements.some(e => e.identifier === WAIT && e.enabled)

async function elementsOf(fleet, name) {
    return JSON.parse((await fleet.device(name, ['elements'])).stdout).elements
}

async function waitForAndroid(fleet, name, notes) {
    const tap = await fleet.device(name, ['tap', '--id', WAIT], { status: null })
    const elements = await elementsOf(fleet, name)
    if (tap.status === 0) {
        notes.push('Android asked, and was told to wait.')
    } else {
        // If the dialog went away between the read and the tap, require
        // the actual form to have returned before continuing.
        assert.ok(tap.status === 1 && !hasAlert(elements) && elements.some(e => e.role === 'Button' && e.label === 'Sign in'),
            `Could not select Android's Wait button: ${tap.text.slice(0, 500)}`)
        notes.push('Android stopped asking before the tap.')
    }
    return elements
}

function emailValue(field) {
    if (field.secure || field.role === 'SecureTextField') return 'secure'
    if (field.role !== 'TextField') return 'wrong-role'
    const { value } = field
    if (typeof value !== 'string') return 'missing'
    if (!value) return 'empty'
    if (value === 'Email') return 'hint'
    if (value === TYPED) return 'exact'
    if (value === TYPED.repeat(2)) return 'repeated'
    if (TYPED.startsWith(value)) return 'prefix'
    if (TYPED.endsWith(value)) return 'suffix'
    return 'other'
}

// Keep the whole diagnosis on the summary's first line. The photo can fill a
// screen dump before the field appears, and a dump can expose private text.
function typingSummary(elements, email, waits) {
    const has = id => elements.some(e => e.identifier === `${APP}:id/${id}`)
    const fields = elements.filter(e => e.role === 'TextField')
    const summary = `alert=${hasAlert(elements)} wait=${asking(elements)} waits=${waits} ` +
        `title=${has('sign_in_title')} button=${has('sign_in')} fields=${fields.length} email=${email.length}`
    if (email.length !== 1) return summary
    const [field] = email
    return summary + ` focused=${field.focused === true} enabled=${field.enabled === true} ` +
        `offscreen=${field.offscreen === true} value=${emailValue(field)}`
}

export async function verifyTyped(fleet, name, notes) {
    let elements = await elementsOf(fleet, name)
    let waits = 0
    while (waits < 5 && asking(elements)) {
        elements = await waitForAndroid(fleet, name, notes)
        waits++
    }
    const email = elements.filter(e => e.identifier === `${APP}:id/email`)
    assert.ok(!hasAlert(elements) && email.length === 1 && emailValue(email[0]) === 'exact',
        `the text is not on the screen: ${typingSummary(elements, email, waits)}`)
}

// Only the fixed sign-in flow runs here. If its report is missing, incomplete
// or already reached type, the app may have received input. Never submit it again.
function stoppedBeforeTyping({ status, stderr }) {
    const prefix = 'tether-fleet: '
    if (status !== 1 || !stderr?.startsWith(prefix)) return false
    try {
        const report = JSON.parse(stderr.slice(prefix.length))
        const before = ['launch', 'visible', 'tap']
        const steps = report.steps
        return report.name === 'Fill in the form' && report.status === 'failed' && !report.attempts?.length &&
            Array.isArray(steps) && steps.length > 0 && steps.length <= before.length &&
            steps.every((step, i) => step.name === before[i] && step.status === (i + 1 === steps.length ? 'failed' : 'passed'))
    } catch { return false }
}

/// Runs a flow on a leased device. A system alert that interrupted startup can
/// be dismissed before restarting. An uncertain edit always fails the check.
export async function runFlow(fleet, name, file) {
    const notes = []
    for (let left = 5; ; left--) {
        const result = await fleet.device(name, ['flow', file], { status: null })
        if (result.status === 0) return notes
        const { text, stdout, status } = await fleet.device(name, ['elements'], { status: null })
        if (left && stoppedBeforeTyping(result) && status === 0 && asking(JSON.parse(stdout).elements)) {
            await waitForAndroid(fleet, name, notes)
            continue
        }
        await fleet.device(name, ['screenshot', join(fleet.logs, `${name}-failed.png`), '--force'], { status: null })
        const words = shownWords(text)
        const android = await fleet.slotOf(name).then(held => fleet.shell(held, KEYBOARD), other => other.message)
            .catch(other => other.message)
        const screen = (words.join(' | ') || text).slice(0, 700)
        throw new Error(`flow exit ${result.status ?? result.signal}: ${result.text.slice(-900)}\non the screen:\n${screen}\nin Android:\n${android.slice(-2200)}`)
    }
}

// The holder knows the booking. The supervisor knows which guest is running
// in that host's slot. Check both around the read before attempting a launch.
async function cleanGuest(fleet, name, receipt, released) {
    const current = async () => {
        const guest = await fleet.slotOf(name)
        assert.ok(receipt.state === 'held' && guest.hold.state === 'held' &&
            ['host', 'sessionId', 'revision', 'bookingId'].every(key =>
                typeof receipt[key] === 'string' && receipt[key] && guest.hold[key] === receipt[key]),
            'the hold differs from the booking')
        assert.ok(guest.device && guest.generation, 'the slot has no guest or generation')
        return guest
    }
    const guest = await current()
    if (released) {
        // Every other device is still held. Only the freed slot may serve the queue.
        assert.equal(guest.slot, released.slot, 'it got the device of another hold')
        assert.ok(guest.device !== released.device && guest.generation !== released.generation &&
            guest.hold.sessionId !== released.hold.sessionId && guest.hold.bookingId !== released.hold.bookingId,
            'it reused the released device, generation, session or booking')
    }
    await checkPackages(fleet, guest, false)
    const after = await current()
    assert.ok(after.slot === guest.slot && after.device === guest.device &&
        after.generation === guest.generation, 'the guest changed during the package check')
    const { status, stderr } = await fleet.device(name, ['launch', APP], { status: null, logOutput: false })
    const missing = 'tether-fleet: This app is not installed on the device, so nothing was launched. ' +
        'Install it first, or check the app ID.'
    assert.ok(status === 1 && stderr?.trim() === missing, 'expected the launch to report a missing app')
}

/// A lease by hand: what the device holds, what it takes, and what it refuses.
export async function lease(fleet, steps, { foreignApk, foreignAbi, name = 'one', needs = ['ready', 'login'] }) {
    await steps.run('clean', 'a new lease finds a device without the app of the jobs before it', { needs }, async () => {
        // A slot that is starting its next device is not listed yet, and a connect does not wait for it.
        await fleet.ready(1)
        const receipt = await fleet.json(fleet.connect(name, { more: ['--json'] }))
        await cleanGuest(fleet, name, receipt)
        return 'the package list excludes the sample app and its launch failed'
    })
    if (process.env.CHECK_EARLIER_CLIENT === '1') {
        const { compareClients } = await import('./clients.mjs')
        await steps.run('clients', 'both Node clients see the same occupied worker', { needs: ['clean'] }, async () => {
            const held = await fleet.json(fleet.client(['device', 'status', name, '--json']))
            assert.equal(held.state, 'held')
            return compareClients(fleet.origin, fleet.control, held)
        })
    }
    await steps.run('typed', 'install from the library, a flow, its text on the screen and a picture', { needs: ['clean'] }, async () => {
        assert.ok(fleet.build, 'no build in the library')
        const file = join(fleet.folder, 'sign-in.yaml')
        await fleet.device(name, ['install', fleet.build])
        const notes = await runFlow(fleet, name, file)
        await verifyTyped(fleet, name, notes)
        const picture = join(fleet.logs, 'typed.png')
        await fleet.device(name, ['screenshot', picture, '--force'])
        const bytes = readFileSync(picture)
        assert.equal(bytes.subarray(1, 4).toString(), 'PNG')
        assert.ok(bytes.length > 10_000, 'the picture is empty')
        return [`picture of ${Math.round(bytes.length / 1024)} KB`, ...notes].join('\n')
    })
    // Not every check has such a build.
    if (foreignApk) await steps.run('wrong-abi', `a build for ${foreignAbi} alone is refused before the install`, { needs: ['clean'] }, async () => {
        const { id } = await fleet.json(fleet.client(['builds', 'upload', foreignApk, '--json'], { token: fleet.writer }))
        const refused = await fleet.device(name, ['install', String(id)], { status: null })
        assert.notEqual(refused.status, 0, 'the build was installed')
        const sentence = `native code for ${foreignAbi} only, and this device needs ${await fleet.abis()}.`
        assert.ok(refused.text.includes(sentence), `the refusal does not say "${sentence}": ${refused.text}`)
        return `exit ${refused.status}: ${refused.text.trim()}`
    })
    await steps.run('not-allowed', 'an action the operator did not allow is refused with a sentence', { needs: ['clean'] }, async () => {
        const refused = await fleet.device(name, ['open', 'https://example.com'], { status: 7 })
        assert.match(refused.text, /`limits\.approve` of the workers file/)
        return refused.text
    })
}

/// Every device is held and somebody else asks: the request waits, and when any of them is released
/// it gets the device that follows in that slot. `fleet.held` is then that request's hold, which
/// has just been used: one that is left alone for five minutes ends by itself.
export async function queue(fleet, steps, { more }) {
    await steps.run('queue', 'with every device held, the next request waits in the queue', { needs: ['clean'] }, async () => {
        for (const name of more) {
            await fleet.ready(1)
            await fleet.connect(name)
        }
        fleet.waiting = fleet.connect('three', { wait: 1200, status: null, more: ['--json'] })
        await until('the request in the queue', 60, async () =>
            (await fleet.holds()).some(hold => hold.state === 'waiting'))
        return (await fleet.holds()).map(hold => `${hold.state} ${hold.kind}`).join(', ')
    })
    await steps.run('queue-served', 'one device is released: the request gets the next one, without the app', { needs: ['queue'] }, async () => {
        const released = await fleet.slotOf('one')
        assert.ok(released.device && released.generation && released.hold.state === 'held' &&
            released.hold.sessionId && released.hold.bookingId, 'the hold to release needs a guest, generation and booking')
        const began = Date.now()
        await fleet.client(['device', 'disconnect', 'one'])
        const done = await fleet.waiting
        assert.equal(done.status, 0, 'the queued booking failed')
        const seconds = Math.round((Date.now() - began) / 1000)
        await cleanGuest(fleet, 'three', await fleet.json(done), released)
        for (const name of more) await fleet.client(['device', 'disconnect', name])
        fleet.held = 'three'
        return `held again ${seconds} s after the release`
    })
}

export async function revoked(fleet, steps) {
    await steps.run('revoked', 'revoking the token during a hold ends the hold, and the token books nothing more', { needs: ['ready', 'login'] }, async () => {
        await fleet.client(['device', 'disconnect', '--all'], { status: null })
        const token = await fleet.createToken('Revoked', { write: false, devices: true })
        await fleet.ready(1)
        await fleet.connect('revoked', { token })
        await fleet.answers('revoked', { token })
        const { tokens } = await fleet.json(fleet.hub(['token', 'list', '--json']))
        const { id } = tokens.find(entry => entry.label === 'Revoked')
        await fleet.hub(['token', 'revoke', '--yes', '--', id])
        const ended = await until('the hold to end', 60, async () => {
            const tried = await fleet.device('revoked', ['elements'], { token, status: null })
            return tried.status !== 0 && tried
        })
        assert.equal(ended.status, 8, ended.text)
        await fleet.client(['devices', 'list'], { token, status: null })
            .then(({ status }) => assert.notEqual(status, 0, 'the token still lists devices'))
        return ended.text
    })
}

export async function abandoned(fleet, steps) {
    await steps.run('abandoned', 'the hold of a killed client ends by its time at the latest, and its device goes', { needs: ['ready', 'login'] }, async () => {
        await fleet.ready(1)
        const seconds = 90
        await fleet.connect('killed', { seconds })
        const { slot, generation } = await fleet.slotOf('killed')
        const { pid } = await fleet.json(fleet.client(['device', 'status', 'killed', '--json']))
        const began = Date.now()
        process.kill(pid, 'SIGKILL')
        const after = () => Math.round((Date.now() - began) / 1000)
        await until('the hub to end the hold', seconds + 60, async () => !(await fleet.holds()).length)
        const ended = after()
        await until('its worker to end', 120, async () => (await fleet.record(slot)).generation !== generation)
        return `lease of ${seconds} s; hold gone after ${ended} s, worker after ${after()} s`
    })
}
