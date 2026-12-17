// Exercise the composite action's Run flows step with the locally built CLI.
// The caller owns a disposable loopback hub, a private APK and a fresh worker.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

export async function runFleetAction({ directory, start, until, origin, control, writer, read }) {
    const output = join(directory, 'action-output')
    const summary = join(directory, 'action-summary')
    const job = start('/bin/bash', [resolve('.github/actions/fleet-flow/run.sh')], {
        CLIENT: resolve('build/fleet/bin/tether-fleet'),
        RUNNER_TEMP: directory, GITHUB_OUTPUT: output, GITHUB_STEP_SUMMARY: summary,
        GITHUB_SHA: '123abcd', FLEET_ORIGIN: origin, CONTROL_TOKEN: control.token, WRITER_TOKEN: writer.token,
        FLOWS: 'fresh.yml', UPLOAD: 'isolation.apk', BUILD: '', LABEL: 'android-ci', APP_ID: '', PLATFORM: '',
        PARALLEL: '1', WORKER_POLICY: 'single_use', QUEUE_SECONDS: '120', RETRIES: '0', DASHBOARD_ORIGIN: '',
    })
    await until('queued GitHub Actions step', () => job.exitCode !== null || job.signalCode !== null, 1800)
    await job.done
    const outputs = readFileSync(output, 'utf8')
    const fields = Object.fromEntries(outputs.trim().split('\n').map(line => {
        const separator = line.indexOf('=')
        assert.ok(separator > 0, 'malformed Actions output')
        return [line.slice(0, separator), line.slice(separator + 1)]
    }))
    assert.match(fields['build-id'], /^[1-9][0-9]*$/)
    assert.match(fields['run-id'], /^[a-f0-9-]{36}$/)
    const report = JSON.parse(readFileSync(fields.results, 'utf8'))
    assert.equal(job.exitCode, 0, 'Action failed during ' + (report.flows?.[0]?.problem?.kind ?? 'setup'))
    assert.equal(fields['exit-code'], '0')
    assert.equal(report.flows.length, 1)
    assert.equal(report.flows[0].status, 'passed')
    assert.ok(readFileSync(fields.junit, 'utf8').includes('tests="1"'))
    const body = readFileSync(summary, 'utf8')
    assert.ok(body.length > 0)
    for (const privateValue of [origin, control.token, writer.token]) {
        assert.ok(!(job.output + job.errors + outputs + body).includes(privateValue), 'private data in Actions output')
    }
    const run = await (await read('runs/' + fields['run-id'])).json()
    assert.equal(run.id, fields['run-id'])
    assert.equal(run.build.id, Number(fields['build-id']))
    assert.equal(run.build.platform, 'android')
    assert.equal(run.status, 'passed')
    assert.equal(run.ci.provider, 'github')
    assert.equal(run.ci.commit, '123abcd')
}
