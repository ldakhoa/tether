import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { checkSwiftImport } from './swift-import.mjs'

// Exercise the order of review, replay and disposal without starting a simulator.
function fixture(t, { edit, reuse, interrupt, changeCopy } = {}) {
    const directory = mkdtempSync(join(tmpdir(), 'swift-replay-'))
    t.after(() => rmSync(directory, { recursive: true, force: true }))
    const events = []
    const target = { name: 'first', sessionId: 'one', udid: 'first-phone' }
    const second = { name: 'second', sessionId: 'two', udid: 'second-phone' }
    if (reuse) second[reuse] = target[reuse]
    const reports = ['testEmptyFields', 'testFreshForm', 'testNoError'].map((method, i) => {
        const test = 'SignInTests.' + method
        const stem = 'SignInTests.' + test
        return {
            test, report: `.tether/import/${stem}.report.json`, verified: `.tether/verified/${stem}.yaml`,
            checksum: String(i).repeat(64),
        }
    })
    function review() {
        const file = 'SignInTests.swift'
        const lines = readFileSync(join(directory, file), 'utf8').split('\n')
        const line = lines.findIndex(text => text.includes('XCTAssertFalse')) + 1
        const launch = { launch: { bundle_id: 'com.example.LakesideDemo' } }
        const steps = [
            [launch, { visible: { id: 'sign_in_title', within: 30 } }, { tap: { id: 'sign_in' } },
                { visible: { id: 'sign_in_error', within: 10 } }],
            [launch, { visible: { id: 'email', within: 30 } }, { visible: { id: 'sign_in' } }],
        ]
        mkdirSync(join(directory, '.tether/import'), { recursive: true })
        reports.forEach(({ test, report, checksum }, i) => {
            const data = { source: { files: [file], test }, checksum }
            if (steps[i]) data.draft = { steps: steps[i] }
            else data.items = [{ reason: 'unsupported-assertion', origin: { line } }]
            edit?.(data, i)
            writeFileSync(join(directory, report), JSON.stringify(data))
        })
        return { exitCode: 1, output: JSON.stringify({ flows: reports }) }
    }
    function start(binary, args) {
        assert.equal(binary, 'tether-fleet')
        if (args[1] === 'import') return review()
        const selected = reports.find(row => row.report === args[2])
        const session = args[args.indexOf('--session') + 1]
        events.push([selected.test, session])
        assert.equal(args[args.indexOf('--reviewed-import') + 1], selected.checksum)
        assert.equal(args[args.indexOf('--build') + 1], '7')
        if (interrupt === 'replay') return { exitCode: 2, output: '', errors: '' }
        mkdirSync(join(directory, '.tether/verified'), { recursive: true })
        const file = session === 'one' ? 'testEmptyFields.yaml' : 'testFreshForm.yaml'
        const text = readFileSync(new URL(file, import.meta.url), 'utf8')
        writeFileSync(join(directory, selected.verified), changeCopy ? changeCopy(text) : text)
        return { exitCode: 0, output: JSON.stringify({ flows: [{ status: 'passed' }], promoted: selected.verified }) }
    }
    const run = () => checkSwiftImport({
        directory, target, start, control: {}, progress() {}, until: (_, done) => assert.ok(done()),
        buildDemo() { events.push('build') }, uploadFixture: () => 7,
        retire() {
            events.push('retire')
            if (interrupt === 'retire') throw new Error('cleanup failed')
        },
        provision() { events.push('provision'); return second },
    })
    return { run, events }
}

test('each Swift method uses its own review and a new lease after confirmed retirement', async t => {
    const { run, events } = fixture(t)
    await run()
    assert.deepEqual(events, ['build', ['SignInTests.testEmptyFields', 'one'], 'retire',
        'provision', ['SignInTests.testFreshForm', 'two'], 'retire'])
})

test('a missing check, a shared review or an unsupported draft stops before the build', async t => {
    for (const edit of [
        (data, i) => { if (i === 1) data.draft.steps.pop() },
        (data, i) => { if (i === 1) data.checksum = '0'.repeat(64) },
        (data, i) => { if (i === 2) data.draft = { steps: [] } },
        (data, i) => { if (i === 2) data.items[0].origin.line = 1 },
    ]) {
        const { run, events } = fixture(t, { edit })
        await assert.rejects(run, { code: 'ERR_ASSERTION' })
        assert.deepEqual(events, [])
    }
})

test('a failed replay or cleanup never starts another worker', async t => {
    for (const interrupt of ['replay', 'retire']) {
        const { run, events } = fixture(t, { interrupt })
        await assert.rejects(run, interrupt === 'replay' ? /proposal to pass/ : /cleanup failed/)
        assert.ok(!events.includes('provision'))
    }
})

test('a repeated guest or session stops the second replay', async t => {
    for (const reuse of ['name', 'sessionId', 'udid']) {
        const { run, events } = fixture(t, { reuse })
        await assert.rejects(run, /new private iPhone/)
        assert.equal(events.at(-1), 'provision')
    }
})

test('a verified copy must preserve each action, selector and deadline', async t => {
    for (const changeCopy of [
        text => text.replace('- tap:\n    id: sign_in\n', ''),
        text => text.replace(/id: sign_in\n$/, 'id: sign_in_title\n'),
        text => text.replace('within: 30.0', 'within: 5.0'),
    ]) {
        const { run } = fixture(t, { changeCopy })
        await assert.rejects(run, /verified copy/)
    }
})
