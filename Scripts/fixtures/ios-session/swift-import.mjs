// Import once, review each method and replay the supported ones on fresh leases.
// The caller checks the private CoreSimulator set on provisioning and retirement.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { suiteDiagnostics } from '../fleet-diagnostics.mjs'

const file = 'SignInTests.swift'
const launch = { launch: { bundle_id: 'com.example.LakesideDemo' } }
const methods = [
    ['SignInTests.testEmptyFields', [
        launch,
        { visible: { id: 'sign_in_title', within: 30 } },
        { tap: { id: 'sign_in' } },
        { visible: { id: 'sign_in_error', within: 10 } },
    ]],
    ['SignInTests.testFreshForm', [launch, { visible: { id: 'email', within: 30 } }, { visible: { id: 'sign_in' } }]],
    ['SignInTests.testNoError', null],
]

async function reviewMethods(directory, start) {
    copyFileSync(new URL(file, import.meta.url), join(directory, file))
    const draft = start('tether-fleet', ['flow', 'import', '--from', 'xcuitest', file, '--json'])
    await draft.done
    assert.ok(!draft.processError, 'Could not collect the Swift proposals')
    assert.equal(draft.exitCode, 1, 'The Swift proposals must need review')
    const { flows, complete } = JSON.parse(draft.output)
    assert.equal(complete, false, 'The mixed import must remain incomplete')
    assert.deepEqual(flows.map(flow => flow.test), methods.map(([test]) => test))
    const reviews = methods.map(([test, steps], index) => {
        const { report } = flows[index]
        const stem = 'SignInTests.' + test
        assert.equal(report, `.tether/import/${stem}.report.json`)
        const verified = `.tether/verified/${stem}.yaml`
        assert.ok(!existsSync(join(directory, verified)))
        const original = readFileSync(join(directory, report))
        const review = JSON.parse(original.toString('utf8'))
        assert.equal(review.complete, false)
        assert.equal(review.source.test, test)
        assert.deepEqual(review.source.files, [file])
        assert.match(review.checksum, /^[a-f0-9]{64}$/)
        if (steps) {
            assert.deepEqual(review.draft.steps, steps)
        } else {
            assert.equal(review.draft, undefined)
            const lines = readFileSync(join(directory, file), 'utf8').split('\n')
            assert.ok(review.items.some(item => item.reason === 'unsupported-assertion' &&
                lines[item.origin.line - 1]?.trim() === 'XCTAssertFalse(app.staticTexts["sign_in_error"].exists)'))
        }
        const actions = steps?.map(step => Object.keys(step)[0])
        return { test, actions, report, verified, flow: `.tether/flows/${stem}.yaml`, original, checksum: review.checksum }
    })
    assert.equal(new Set(reviews.map(one => one.checksum)).size, reviews.length)
    return reviews
}

function checkManual(directory, { report, original, flow, verified }) {
    const path = join(directory, report)
    const unchanged = existsSync(path) && readFileSync(path).equals(original)
    assert.ok(unchanged && !existsSync(join(directory, flow)) && !existsSync(join(directory, verified)),
        'Keep the unsupported method unchanged for manual review')
}

function archiveDemo(directory) {
    execFileSync('bash', ['Tools/LakesideDemo/build-ios.sh', directory], { timeout: 150_000 })
    return execFileSync('/usr/bin/zip', ['-qr', '-', 'LakesideDemo.app'],
        { cwd: directory, env: {}, maxBuffer: 32 << 20 })
}

function checkCopy(directory, { test, verified }) {
    const expected = new URL(test.split('.')[1] + '.yaml', import.meta.url)
    assert.ok(readFileSync(join(directory, verified)).equals(readFileSync(expected)),
        'The verified copy must match the complete reviewed flow for ' + test)
}

// CLI text, including parse errors and step evidence, can carry private details.
// Only label a failure when its report and action prefix match the reviewed method.
function failureStage(result, flow, actions) {
    if (result?.release_unconfirmed === true) return 'release unconfirmed'
    if (!flow || !Array.isArray(flow.steps)) return 'no matching step report'
    const kind = flow.problem?.kind
    const reason = kind === 'environment' || kind === 'product' ? ' (' + kind + ')' : ''
    for (const [i, step] of flow.steps.entries()) {
        if (i >= actions.length || step?.name !== actions[i]) return 'unexpected step report'
        if (step.status === 'failed') return `failed step ${i + 1} ${actions[i]}${reason}`
        if (step.status !== 'passed') return 'unexpected step report'
    }
    return (flow.steps.length ? `after ${flow.steps.length} passed steps` : 'before first step') + reason
}

function checkReplay(replay, { test, report, verified, actions }, progress) {
    let result
    try {
        result = JSON.parse(replay.output)
    } catch {
        // The process can exit before emitting a complete report.
    }
    const flows = result?.flows
    const flow = Array.isArray(flows) && flows.length === 1 && flows[0]?.file === report ? flows[0] : null
    if (replay.exitCode !== 0 || replay.signalCode || result?.exit_code !== 0 || !flow ||
        flow.status !== 'passed' || result.release_unconfirmed !== undefined || result.promoted !== verified) {
        const status = suiteDiagnostics(replay.errors)
        if (status.length) progress('Swift CLI status ' + status.join(', '))
        progress('Swift replay diagnostics ' + test + ' ' + failureStage(result, flow, actions))
        assert.fail('Expected the reviewed proposal to pass with a confirmed replay of the reviewed report')
    }
    const complete = flow.problem === undefined && flow.attempts === undefined && flow.flaky === undefined &&
        Array.isArray(flow.steps) && flow.steps.length === actions.length &&
        actions.every((name, i) => flow.steps[i]?.name === name && flow.steps[i].status === 'passed')
    assert.ok(complete, 'Expected all reviewed steps to pass in order for ' + test)
}

async function replayMethod(options, target, build, review) {
    const { directory, origin, control, start, until, progress, retire, now = () => performance.now() } = options
    const { report, checksum } = review
    const deadline = now() + 600_000
    const replay = start('tether-fleet', [
        'flow', 'run', report, '--promote-import', file, '--reviewed-import', checksum,
        '--hub', origin, '--session', target.sessionId, '--build', String(build), '--capabilities', 'single_use',
        '--admission-timeout', '240', '--no-record', '--json',
    ], { TETHER_HUB_API_TOKEN: control.token })
    // A process can exit while its report is still in the pipes. Keep the same
    // ten-minute budget through close, including time spent starting the CLI.
    const label = 'Swift import replay of ' + review.test
    let state
    replay.done.then(() => { state = 'closed' }, () => { state = 'error' })
    try {
        await until(label, () => {
            if (now() >= deadline) throw new Error('Timed out waiting for ' + label)
            return state
        }, 6000)
    } finally {
        if (!state) {
            replay.stdout.destroy()
            replay.stderr.destroy()
        }
    }
    assert.ok(state === 'closed' && !replay.processError, 'Could not collect the report for ' + review.test)
    checkReplay(replay, review, progress)
    await retire()
    checkCopy(directory, review)
    progress('Verified ' + review.test + ' and removed its private iPhone')
}

export async function checkSwiftImport(options) {
    const { directory, start, uploadFixture, target, provision, progress, buildDemo = archiveDemo } = options
    const [empty, fresh, manual] = await reviewMethods(directory, start)
    checkManual(directory, manual)
    progress('Checked both Swift proposals and the unsupported assertion before replay')
    const build = await uploadFixture(buildDemo(directory), 'LakesideDemo.app.zip')
    assert.ok(Number.isSafeInteger(build) && build > 0)
    progress('Uploaded the iOS demo to the local hub')

    await replayMethod(options, target, build, empty)
    assert.ok(!existsSync(join(directory, fresh.verified)))
    checkManual(directory, manual)
    const second = await provision()
    for (const key of ['name', 'sessionId', 'udid']) {
        assert.ok(target[key] && second[key] && second[key] !== target[key], 'Expected a new private iPhone')
    }
    await replayMethod(options, second, build, fresh)
    checkCopy(directory, empty)
    checkManual(directory, manual)
}
