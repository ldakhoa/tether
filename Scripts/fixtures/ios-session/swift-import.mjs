// A real import, build, replay and verified copy. The caller has checked the private
// CoreSimulator set and the exact single-use session. No app is installed by simctl here.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

export async function checkSwiftImport({ directory, origin, control, target, start, until, uploadFixture, progress }) {
    const source = process.env.CHECK_SWIFT_CASE
    assert.ok(['SignInTests', 'FormTests', 'MissingTests'].includes(source))
    const file = source + '.swift'
    const report = '.tether/import/' + source + '.report.json'
    const verified = '.tether/verified/' + source + '.yaml'
    copyFileSync(new URL(file, import.meta.url), join(directory, file))

    const draft = start('tether-fleet', ['flow', 'import', '--from', 'xcuitest', file, '--json'])
    await draft.done
    assert.equal(draft.exitCode, 1, 'The Swift proposal must need review')
    assert.ok(!existsSync(join(directory, verified)))
    const review = JSON.parse(readFileSync(join(directory, report), 'utf8'))
    const form = source === 'FormTests'
    const missing = source === 'MissingTests'
    assert.deepEqual(review.draft.steps, form ? [
        'launch',
        { visible: { id: 'sign_in_title', within: 30 } },
        { visible: { id: 'email' } },
        { visible: { id: 'password' } },
        { visible: { id: 'sign_in' } },
    ] : missing ? [
        { launch: { bundle_id: 'com.example.LakesideDemo' } },
        { visible: { id: 'sign_in_title', within: 30 } },
        { visible: { id: 'not_on_this_page', within: 3 } },
    ] : [
        { launch: { bundle_id: 'com.example.LakesideDemo' } },
        { visible: { id: 'sign_in_title', within: 30 } },
        { tap: { id: 'sign_in' } },
        { visible: { id: 'sign_in_error', within: 10 } },
    ])
    assert.match(review.checksum, /^[a-f0-9]{64}$/)
    progress('Checked the launch and each step of ' + source + ' before replay')

    execFileSync('bash', ['Tools/LakesideDemo/build-ios.sh', directory], { timeout: 150_000 })
    const archive = execFileSync('/usr/bin/zip', ['-qr', '-', 'LakesideDemo.app'],
        { cwd: directory, env: {}, maxBuffer: 32 << 20 })
    const build = await uploadFixture(archive, 'LakesideDemo.app.zip')
    assert.ok(Number.isSafeInteger(build) && build > 0)
    progress('Uploaded the iOS demo to the local hub')

    const replay = start('tether-fleet', [
        'flow', 'run', report, '--promote-import', file, '--reviewed-import', review.checksum,
        '--hub', origin, '--session', target.sessionId, '--build', String(build), '--capabilities', 'single_use',
        '--admission-timeout', '240', '--no-record', '--json',
    ], { TETHER_HUB_API_TOKEN: control.token })
    await until('Swift import replay', () => replay.exitCode !== null || replay.signalCode !== null, 6000)
    await replay.done
    if (missing && replay.exitCode === 1) {
        const result = JSON.parse(replay.output)
        assert.equal(result.exit_code, 1)
        assert.ok(!result.release_unconfirmed && !result.promoted)
        assert.equal(result.flows.length, 1)
        const [one] = result.flows
        assert.equal(one.problem?.kind, 'product')
        assert.equal(one.status, 'failed')
        assert.deepEqual(one.steps.map(s => s.status), ['passed', 'passed', 'failed'])
        assert.ok(!existsSync(join(directory, verified)))
        progress('The third step failed on the missing identifier and no verified flow was saved')
        return
    }
    if (replay.exitCode !== 0) {
        // Report only a known stage. CLI diagnostics can include identifiers or captures.
        const stages = ['cannot verify build', 'permission', 'boot', 'install', 'launch', 'sign_in_title',
            'sign_in_error', 'release', 'reviewed', 'timed out']
        const log = (replay.errors + replay.output).toLowerCase()
        progress('Swift replay diagnostics ' + stages.filter(word => log.includes(word)).join(', '))
    }
    assert.equal(replay.exitCode, 0, 'Expected the reviewed proposal to pass on the private iPhone')
    assert.ok(!missing)
    const result = JSON.parse(replay.output)
    assert.equal(result.flows.length, 1)
    assert.equal(result.flows[0].status, 'passed')
    assert.equal(result.promoted, verified)
    const saved = readFileSync(join(directory, verified), 'utf8')
    const checks = form ? ['sign_in_title', 'email', 'password', 'sign_in'] : ['sign_in_title', 'sign_in_error']
    for (const selector of checks) assert.ok(saved.includes(selector))
    assert.deepEqual(result.flows[0].steps.map(s => s.status), review.draft.steps.map(() => 'passed'))
    progress('Replayed and confirmed the saved YAML for ' + source)
}
