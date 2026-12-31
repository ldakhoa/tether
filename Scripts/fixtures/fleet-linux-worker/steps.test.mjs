import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { flows, lease, queue, runFlow, verifyTyped } from './customer.mjs'
import { APP, checkPackages, Fleet } from './fleet.mjs'
import { commandsInUnit, emulatorHelper, final, firewallTable, Scrubber, shownWords, Steps, until } from './steps.mjs'

const quiet = options => {
    const lines = []
    return { lines, steps: new Steps({ say: line => lines.push(line), ...options }) }
}

test('a CI sign-in error shows only a fixed stage, without repeating the action', async t => {
    const marker = 'private marker\n::error::hidden'
    const prefix = ['launch', 'visible', 'tap', 'type'].map(name => ({ name, status: 'passed', note: marker }))
    const failed = { status: 'failed', problem: { kind: 'environment', message: marker }, steps: [] }
    const report = (flow, fields) => JSON.stringify({ exit_code: 2, flows: [flow], ...fields })
    const cases = [
        [report(failed), 'before device assignment'],
        [report({ ...failed, device: marker }), 'assigned, before launch'],
        ...prefix.map(({ name }, i) => [report({ ...failed, device: marker,
            steps: [...prefix.slice(0, i), { name, status: 'failed' }] }), name]),
        [report({ ...failed, device: marker, steps: [{ name: 'launch', status: 'failed' }] },
            { release_unconfirmed: true }), 'launch, release unconfirmed'],
        [report({ status: 'passed', device: marker, steps: prefix }, { release_unconfirmed: true }), 'steps passed, release unconfirmed'],
        [report({ ...failed, attempts: [{}] }), 'unknown stage'],
        [report({ ...failed, device: null }), 'unknown stage'],
        [report({ ...failed, steps: [{ name: 'launch', status: 'failed' }] }), 'unknown stage'],
        [report(failed, { diagnostic: 'a'.repeat(1 << 20) }), 'unknown stage'],
        [report({ ...failed, steps: [{ name: 'type', status: 'failed' }] }), 'unknown stage'],
        [report({ ...failed, steps: [{ name: 'launch', status: marker }] }), 'unknown stage'],
        [report({ ...failed, steps: [{ name: marker, status: 'failed' }] }), 'unknown stage'],
        [report(failed, { exit_code: 1 }), 'unknown stage'],
        [report(failed, { flows: [failed, failed] }), 'unknown stage'],
        [marker, 'unknown stage'],
        ['', 'unknown stage'],
    ]
    for (const [result, stage] of cases) {
        const folder = mkdtempSync(join(tmpdir(), 'ci-sign-in-'))
        t.after(() => rmSync(folder, { recursive: true, force: true }))
        mkdirSync(join(folder, 'client'))
        let calls = 0
        const fleet = { folder, logs: folder, programs: {}, scrubber: new Scrubber(), run(_, { env }) {
            calls++
            const path = join(folder, 'results')
            writeFileSync(path, result)
            writeFileSync(env.GITHUB_OUTPUT, 'exit-code=2\n' + (result ? `results=${path}\n` : ''))
            return { status: 2, text: marker }
        } }
        const onlySignIn = { run: (id, _, options, work) => id === 'ci-pass' && work() }
        await assert.rejects(flows(fleet, onlySignIn, {}), error => {
            assert.equal(error.message.split('\n')[0], `Fleet sign-in exited 2 (${stage}).`)
            assert.doesNotMatch(error.message, /private marker|::error::/)
            return true
        })
        assert.equal(calls, 1)
    }
})

test('the worker uses the requested emulator profile and defaults to phone', async t => {
    const old = process.env.CHECK_PROFILE
    const aosp = process.env.CHECK_AOSP
    t.after(() => {
        if (old === undefined) delete process.env.CHECK_PROFILE
        else process.env.CHECK_PROFILE = old
        if (aosp === undefined) delete process.env.CHECK_AOSP
        else process.env.CHECK_AOSP = aosp
    })
    const images = []
    const fleet = {
        programs: {}, write() {}, json: Fleet.prototype.json,
        worker(args) {
            if (args[1] === 'create') images.push(args.at(-1))
            return { text: 'pixel@1', stdout: '{"problems":[]}' }
        },
    }
    delete process.env.CHECK_PROFILE
    delete process.env.CHECK_AOSP
    await Fleet.prototype.setUp.call(fleet, { slots: 1, abi: 'x86_64' })
    process.env.CHECK_PROFILE = 'small-phone'
    await Fleet.prototype.setUp.call(fleet, { slots: 1, abi: 'x86_64' })
    assert.deepEqual(images, ['phone', 'small-phone'].map(name => `${name}@system-images/android-35/google_apis/x86_64/`))
    process.env.CHECK_AOSP = '1'
    await Fleet.prototype.setUp.call(fleet, { slots: 1, abi: 'x86_64' })
    assert.equal(images.at(-1), 'small-phone@system-images/android-35/default/x86_64/')
})

test('a failed step skips only what needs it, and the run counts as failed', async () => {
    const { lines, steps } = quiet()
    assert.equal(await steps.run('hub', 'the hub answers', {}, () => 'on 1'), true)
    assert.equal(await steps.run('unit', 'the unit starts', {}, () => { throw new Error('no\nbus') }), false)
    assert.equal(await steps.run('stop', 'the unit stops', { needs: ['hub', 'unit'] }, () => assert.fail()), false)
    assert.equal(await steps.run('list', 'the list is right', { needs: ['hub'] }, () => {}), true)
    assert.deepEqual(steps.results.map(result => result.state), ['ok', 'FAIL', 'skip', 'ok'])
    assert.match(lines[1], /^FAIL {2}unit: .*\n {6}no\n {6}bus$/)
    assert.match(lines[2], /needs unit$/)
    assert.ok(steps.failed)
})

test('steps after the deadline are skipped and a closer look may fail', async () => {
    let now = 0
    const { lines, steps } = quiet({ deadline: 10, now: () => now })
    await steps.run('a', 'first', { onFailure: () => { throw new Error('gone') } }, () => { now = 10; throw new Error('x') })
    assert.match(lines[1], /looking closer failed: gone/)
    await steps.run('b', 'second', {}, () => assert.fail())
    assert.match(lines[2], /the time for this check is over/)
})

test('the summary keeps one line for each step and takes secrets out', async () => {
    const { steps } = quiet()
    const scrubber = new Scrubber()
    scrubber.add('a secret word')
    await steps.run('a', 'one | two', {}, () => 'said a secret word\nand more')
    const row = steps.summary('Check', text => scrubber.clean(text)).split('\n')[4]
    assert.equal(row, '| ok | a: one \\| two | 0 s | said <secret> |')
})

test('tokens are taken out whether or not they are known', () => {
    const scrubber = new Scrubber()
    const token = 'A-_9'.repeat(10) + 'abc'
    scrubber.add('correct horse')
    assert.equal(scrubber.clean(`x correct horse thub_host_${token} "${token}"`), 'x <secret> <secret> "<secret>"')
    assert.equal(scrubber.clean('grpc.token=abc/def\nport=1'), 'grpc.token=<secret>\nport=1')
    const digest = 'a'.repeat(64)
    assert.equal(scrubber.clean(digest), digest)
    assert.throws(() => scrubber.add('short'), /this short/)
})

test('waiting ends with the last reason, or at once when it is final', async () => {
    let asked = 0
    assert.equal(await until('a number', 1, () => ++asked > 2 && asked, 1), 3)
    await assert.rejects(until('the slot', 0, () => { throw new Error('still starting') }, 1), /Waited 0 s for the slot: still starting/)
    await assert.rejects(until('the slot', 60, () => { throw final('parked') }, 1), /^Error: parked$/)
})

test('reads the commands of a unit and leaves the instruction to save it', () => {
    const unit = '# A unit. As root:\n#   useradd --system x\n#   save this as /etc/systemd/system/x.service\n' +
        '#   systemctl enable --now x\n# Create:\n#   sudo -u x x init\n[Unit]\nDescription=x\n'
    assert.deepEqual(commandsInUnit(unit), ['useradd --system x', 'systemctl enable --now x', 'sudo -u x x init'])
})

test('knows the helpers an emulator leaves for a moment from what a drain has to end', () => {
    for (const helper of ['/sdk/emulator/emulator -kill 11988 -sleep 20', '[adb] <defunct>',
        '/sdk/platform-tools/adb -s emulator-5600 shell settings put system screen_off_timeout 2147483647',
        'adb -L tcp:1 fork-server server --reply-fd 4', '[emulator]']) assert.ok(emulatorHelper(helper), helper)
    for (const other of ['/sdk/emulator/qemu/linux-x86_64/qemu-system-x86_64-headless -avd Fleet-CI-1 -port 5600',
        '/usr/local/bin/tether-fleet worker serve --allow install_app', '/sdk/emulator/emulator -avd Fleet-CI-1',
        '/sdk/platform-tools/adb -L localfilesystem:/state/adb.sock nodaemon server']) assert.ok(!emulatorHelper(other), other)
})

test('reads the words of a screen', () => {
    const screen = JSON.stringify({ elements: [{ label: 'Say "hi"', ref: '@e1', role: 'Group' }, { identifier: 'android:id/aerr_wait', label: 'Wait' }] })
    assert.deepEqual(shownWords(screen), ['Say \\"hi\\"', 'android:id/aerr_wait', 'Wait'])
    assert.deepEqual(shownWords('tether-fleet: no device'), [])
})

test('the firewall table of the guide takes the port of a hub on the same machine', () => {
    const guide = readFileSync(new URL('../../../docs/fleet-configuration.md', import.meta.url), 'utf8')
    const table = firewallTable(guide, [48640])
    assert.match(table, /^table inet tether_fleet \{\n/)
    assert.match(table, /tcp dport \{ 5600-5681, 8600-8780, 48640 \} accept/)
    assert.match(table, /\n {4}reject\n {2}\}\n\}$/)
    assert.throws(() => firewallTable('nothing here'), /no table/)
})

test('finding the emulator port keeps unrelated process arguments out of the log', async () => {
    const fleet = {
        run(command, options) {
            assert.equal(command[0], 'ps')
            assert.equal(options?.logOutput, false)
            return { stdout: '123 4096 qemu-system-x86_64 -avd nested -port 5600\n' }
        },
    }
    const info = await Fleet.prototype.emulator.call(fleet, 'nested')
    assert.equal(info.console, 5600)
    assert.equal(info.adb, 5601)
})

test('omitting output keeps command results available without printing them on error', async t => {
    const logs = mkdtempSync(join(tmpdir(), 'worker-logs-'))
    t.after(() => rmSync(logs, { recursive: true, force: true }))
    const fleet = { logs, scrubber: { clean: text => text }, run: Fleet.prototype.run }
    const options = { input: 'inventory-marker', logOutput: false }
    const { stdout } = await fleet.run([process.execPath, '-e', 'process.stdin.pipe(process.stdout)'], options)
    assert.equal(stdout, options.input)
    await assert.rejects(fleet.run([process.execPath, '-e', 'process.exitCode = 3; process.stdin.pipe(process.stderr)'], options),
        error => /exit 3/.test(error.message) && !error.message.includes(options.input))
    const log = readFileSync(join(logs, 'commands.log'), 'utf8')
    assert.match(log, /exit 0/)
    assert.match(log, /exit 3/)
    assert.ok(!log.includes(options.input))
})

test('package reads select one serial on the private worker socket and suppress the inventory', async () => {
    for (const sdk of ['sdk', undefined]) {
        const serial = sdk ? 'emulator-5600' : '127.0.0.1:5555'
        const account = sdk ? 'operator' : undefined
        const fleet = {
            sdk, account, state: 'state', workerEnv: {}, adb: Fleet.prototype.adb,
            serial: sdk ? Fleet.prototype.serial : () => serial,
            emulator(device) {
                assert.equal(device, 'initial')
                return { console: 5600 }
            },
            run(command, options) {
                assert.deepEqual(command, [sdk ? join(sdk, 'platform-tools/adb') : 'adb',
                    '-L', 'localfilesystem:' + join('state', 'slots/2/daemon/FleetWorld/adb.sock'),
                    '-s', serial, 'shell', 'pm', 'list', 'packages'])
                assert.equal(options.account, account)
                assert.equal(options.env, this.workerEnv)
                assert.equal(options.logOutput, false)
                assert.ok(options.seconds > 0 && options.seconds <= 60)
                return { status: 0, stdout: 'package:android\n' }
            },
        }
        await checkPackages(fleet, { slot: 2, device: 'initial' }, false)
    }
})

// Drive both checks through the same connect and status records as the CLI.
function guests() {
    const first = { state: 'held', host: 'slot-2', sessionId: 'one', revision: 'first', bookingId: 'original' }
    const next = { ...first, sessionId: 'three', revision: 'next', bookingId: 'queued' }
    const records = {
        one: { generation: 'a', device: 'initial' },
        three: { generation: 'b', device: 'replacement' },
    }
    const calls = []
    const status = name => ({ status: 0, stdout: JSON.stringify(name === 'one' ? first : next) })
    const fleet = {
        first, next, records, calls, json: Fleet.prototype.json, slotOf: Fleet.prototype.slotOf,
        ready() {}, holds: () => [{ state: 'waiting' }],
        connect(name, { more }) {
            assert.deepEqual(more, ['--json'])
            return status(name)
        },
        client([, action, name]) {
            if (action === 'disconnect') return
            assert.equal(action, 'status')
            this.name = name
            return status(name)
        },
        record: () => records[fleet.name],
        device(name, args, options) {
            assert.deepEqual(args, ['launch', APP])
            assert.equal(options.logOutput, false)
            calls.push(['launch', name])
            return {
                status: 1,
                stderr: 'tether-fleet: This app is not installed on the device, so nothing was launched. ' +
                    'Install it first, or check the app ID.\n',
            }
        },
        serial(slot, device) {
            assert.equal(slot, 2)
            return device
        },
        adb(slot, args, options) {
            assert.equal(options.logOutput, false)
            assert.equal(slot, 2)
            assert.deepEqual(args, ['-s', records[this.name].device, 'shell', 'pm', 'list', 'packages'])
            calls.push(['packages', this.name])
            return { status: 0, stdout: 'package:android\r\npackage:com.example.neighbour\r\n' }
        },
    }
    return fleet
}

const only = (...ids) => ({ run: (id, title, options, work) => ids.includes(id) && work() })
const clean = fleet => lease(fleet, only('clean'), {})
const serve = fleet => queue(fleet, only('queue', 'queue-served'), { more: [] })

test('the first hold and its queued replacement each check the packages on their own guest', async () => {
    const fleet = guests()
    await clean(fleet)
    await serve(fleet)
    assert.deepEqual(fleet.calls, [['packages', 'one'], ['launch', 'one'], ['packages', 'three'], ['launch', 'three']])
    assert.equal(fleet.held, 'three')
})

test('a failed launch cannot stand in for a working package manager or an absent sample app', async () => {
    for (const check of [clean, serve]) {
        for (const reply of [
            { status: 0, stdout: 'package:android\npackage:' + APP + '\n' },
            { status: 0, stdout: '' }, { status: 0, stdout: 'package:MARKER' },
            { status: 0, stdout: 'package:android\nError: MARKER' },
            { status: 0, stdout: 'package:android', stderr: 'Error: MARKER' },
            { status: 1, stdout: 'package:android' },
            { status: null, signal: 'SIGKILL', stdout: 'package:android' },
        ]) {
            const fleet = guests()
            fleet.adb = () => reply
            await assert.rejects(check(fleet), error => {
                assert.match(error.message, /package|sample app/)
                assert.doesNotMatch(error.message, /MARKER|com\.example/)
                return true
            })
            assert.deepEqual(fleet.calls, [])
        }
        for (const status of [0, null, 8]) {
            const fleet = guests()
            fleet.device = () => ({ status })
            await assert.rejects(check(fleet), /launch/)
        }
    }
})

test('an unrelated launch error cannot prove the missing app refusal', async () => {
    for (const check of [clean, serve]) {
        for (const stderr of [undefined, '', 'tether-fleet: MARKER unavailable', 'tether-fleet: This app is not installed']) {
            const fleet = guests()
            fleet.device = () => ({ status: 1, stderr })
            await assert.rejects(check(fleet), error => {
                assert.match(error.message, /launch/)
                assert.doesNotMatch(error.message, /MARKER/)
                return true
            })
        }
    }
})

test('a different hold or worker during the inventory check stops before launch', async () => {
    for (const check of [clean, serve]) {
        for (const changed of [{ state: 'ended' }, { host: 'slot-1' }, { sessionId: 'elsewhere' },
            { revision: 'changed' }, { bookingId: 'changed' }, { device: 'other' }, { generation: 'swapped' }]) {
            const fleet = guests()
            fleet.adb = () => {
                const hold = check === clean ? fleet.first : fleet.next
                Object.assign('device' in changed || 'generation' in changed ? fleet.records[fleet.name] : hold, changed)
                return { status: 0, stdout: 'package:android' }
            }
            await assert.rejects(check(fleet), /hold|guest|slot/)
            assert.deepEqual(fleet.calls, [])
        }
    }
})

test('a mismatched receipt cannot authorize reading packages from a different hold', async () => {
    for (const check of [clean, serve]) {
        const fleet = guests()
        const connect = fleet.connect
        fleet.connect = (name, options) => {
            const receipt = connect(name, options)
            Object.assign(name === 'one' ? fleet.first : fleet.next, { sessionId: 'changed' })
            return receipt
        }
        await assert.rejects(check(fleet), /hold/)
        assert.deepEqual(fleet.calls, [])
    }
})

test('a queued grant needs a new booking, session, device and generation on the freed slot', async () => {
    for (const change of [{ host: 'slot-1' }, { bookingId: 'original' }, { sessionId: 'one' },
        { device: 'initial' }, { generation: 'a' }]) {
        const fleet = guests()
        Object.assign('device' in change || 'generation' in change ? fleet.records.three : fleet.next, change)
        await assert.rejects(serve(fleet), /hold|slot|device|generation|session|booking/)
        assert.deepEqual(fleet.calls, [])
    }
    const fleet = guests()
    delete fleet.records.one.generation
    await assert.rejects(serve(fleet), /generation/)
    assert.deepEqual(fleet.calls, [])
})

const dialog = [{ identifier: 'android:id/alertTitle' }, { identifier: 'android:id/aerr_wait', enabled: true }]
const email = { identifier: 'com.example.lakeside:id/email', role: 'TextField', focused: true, enabled: true }
const form = [{ role: 'Button', label: 'Sign in' }, { ...email, value: 'someone@example.com' }]
function screenCheck(screens, tapStatus = 0) {
    const actions = []
    return {
        actions,
        async device(name, args) {
            assert.equal(name, 'one')
            actions.push(args.join(' '))
            if (args[0] === 'elements') {
                const stdout = JSON.stringify({ elements: screens.shift() })
                return { stdout, text: stdout, status: 0 }
            }
            assert.deepEqual(args, ['tap', '--id', 'android:id/aerr_wait'])
            return { text: 'tap', status: tapStatus }
        },
    }
}

test('a system dialog after typing is dismissed on the same lease without repeating input', async () => {
    for (const status of [0, 1]) {
        const fleet = screenCheck([dialog, form], status)
        const notes = []
        await verifyTyped(fleet, 'one', notes)
        assert.deepEqual(fleet.actions, ['elements', 'tap --id android:id/aerr_wait', 'elements'])
        assert.equal(notes.length, 1)
    }
    const clear = screenCheck([form])
    await verifyTyped(clear, 'one', [])
    assert.deepEqual(clear.actions, ['elements'])
})

test('missing or repeated text and a persistent system dialog still fail the worker check', async () => {
    for (const field of [{ label: 'someone@example.com' }, { role: 'TextField', value: 'someone@example.com'.repeat(2) }]) {
        const fleet = screenCheck([dialog, [field]])
        await assert.rejects(verifyTyped(fleet, 'one', []), /text is not on the screen/)
    }
    const blocked = screenCheck([[dialog[0], ...form]])
    await assert.rejects(verifyTyped(blocked, 'one', []), /text is not on the screen/)
    assert.deepEqual(blocked.actions, ['elements'])
    const covered = screenCheck(Array(6).fill(dialog))
    await assert.rejects(verifyTyped(covered, 'one', []), /text is not on the screen/)
    assert.equal(covered.actions.filter(a => a.startsWith('tap')).length, 5)
    for (const [status, after] of [[1, dialog], [1, []], [2, form]]) {
        await assert.rejects(verifyTyped(screenCheck([dialog, after], status), 'one', []), /Could not select/)
    }
})

test('typing needs the exact value in the single non-secure email field', async () => {
    const typed = form[1]
    const other = { ...typed, identifier: 'MARKER' }
    for (const fields of [[other], [email, other], [typed, email], [{ ...typed, secure: true }]]) {
        const fleet = screenCheck([fields])
        await assert.rejects(verifyTyped(fleet, 'one', []), /text is not on the screen/)
        assert.deepEqual(fleet.actions, ['elements'])
    }
})

test('the failure summary finds the field after a large photo without logging screen contents', async () => {
    const { lines, steps } = quiet()
    const fleet = screenCheck([[
        { identifier: 'MARKER_ID', label: 'MARKER_PHOTO'.repeat(200) },
        { identifier: 'com.example.lakeside:id/sign_in_title' },
        { identifier: 'com.example.lakeside:id/sign_in' },
        { ...email, value: 'MARKER_INPUT', label: 'MARKER_LABEL' },
        { role: 'SecureTextField', value: 'MARKER_PASSWORD' },
    ]])
    assert.equal(await steps.run('typed', 'typing', {}, () => verifyTyped(fleet, 'one', [])), false)
    assert.deepEqual(fleet.actions, ['elements'])
    const note = steps.results[0].note
    assert.doesNotMatch(lines.join(''), /MARKER|com\.example|android:id/)
    assert.ok(note.length < 300 && steps.summary('Check').includes(note))
    assert.match(note, /alert=false wait=false waits=0 title=true button=true fields=1 email=1/)
    assert.match(note, /focused=true enabled=true offscreen=false value=other/)
})

test('only a unique ordinary email field contributes a value category, never its contents', async () => {
    for (const [fields, expected] of [
        [[], 'email=0'], [[email, email], 'email=2'], [[email], 'value=missing'],
        [[{ ...email, value: '' }], 'value=empty'], [[{ ...email, value: 'Email' }], 'value=hint'],
        [[{ ...email, value: 'someone@' }], 'value=prefix'], [[{ ...email, value: 'example.com' }], 'value=suffix'],
        [[{ ...email, value: form[1].value.repeat(2) }], 'value=repeated'],
        [[{ ...email, role: 'MARKER_ROLE', value: 'MARKER_INPUT' }], 'value=wrong-role'],
        [[{ ...email, secure: true, value: 'someone@' }], 'value=secure'],
        [[{ ...email, identifier: 'MARKER_ID', value: 'MARKER_INPUT' }], 'email=0'],
    ]) {
        const fleet = screenCheck([fields])
        await assert.rejects(verifyTyped(fleet, 'one', []), error => {
            assert.doesNotMatch(error.message, /MARKER|someone|example\.com|com\.example/)
            assert.ok(error.message.includes(expected), error.message)
            return true
        })
        assert.deepEqual(fleet.actions, ['elements'])
    }
})

test('a covered exact value still fails, reporting only the existing Wait attempts', async () => {
    const covered = [...dialog, { ...email, value: form[1].value }]
    const fleet = screenCheck(Array(6).fill(covered))
    await assert.rejects(verifyTyped(fleet, 'one', []), /alert=true wait=true waits=5 .*value=exact/)
    assert.deepEqual(fleet.actions, ['elements', ...Array(5).fill(['tap --id android:id/aerr_wait', 'elements']).flat()])
})

test('a label that looks like a Wait button cannot prompt a tap', async () => {
    const fleet = screenCheck([[dialog[0], { label: 'android:id/aerr_wait', enabled: true }]])
    await assert.rejects(verifyTyped(fleet, 'one', []), /text is not on the screen/)
    assert.deepEqual(fleet.actions, ['elements'])
})

const failedFlow = names => 'tether-fleet: ' + JSON.stringify({
    name: 'Fill in the form', status: 'failed',
    steps: names.map((name, i) => ({ name, status: i === names.length - 1 ? 'failed' : 'passed' })),
}) + '\n'

test('a flow stopped while finding the button can continue after the Android dialog disappears before the tap', async () => {
    const fleet = screenCheck([dialog, [form[0]]], 1)
    const read = fleet.device.bind(fleet)
    let attempts = 0
    fleet.device = async (name, args) => {
        if (args[0] !== 'flow') return read(name, args)
        if (++attempts > 1) return { status: 0 }
        const stderr = failedFlow(['launch', 'visible'])
        return { status: 1, stderr, text: stderr }
    }
    const notes = await runFlow(fleet, 'one', 'sign-in.yaml')
    assert.equal(attempts, 2)
    assert.equal(notes.length, 1)
    assert.deepEqual(fleet.actions, ['elements', 'tap --id android:id/aerr_wait', 'elements'])
})

test('an Android alert never causes a second attempt when the edit may already have happened', async () => {
    const before = ['launch', 'visible', 'tap']
    for (const stderr of [failedFlow([...before, 'type']), failedFlow(['type', 'visible']),
        failedFlow(['launch', 'visible']).replace('"failed"', '"passed"'),
        failedFlow(['launch']).replace('"steps"', '"attempts":[{}],"steps"'),
        failedFlow(['launch', 'visible']) + 'extra', 'tether-fleet: {', 'lost connection']) {
        const fleet = screenCheck([dialog, form])
        const read = fleet.device.bind(fleet)
        fleet.logs = '/unused'
        fleet.slotOf = async () => { throw Error('no diagnostic shell') }
        let attempts = 0
        fleet.device = async (name, args, options) => {
            if (args[0] === 'screenshot') return
            if (args[0] !== 'flow') return read(name, args)
            if (++attempts !== 1) return { status: 0 }
            assert.equal(options.status, null)
            return { status: 1, stderr, text: stderr }
        }
        await assert.rejects(runFlow(fleet, 'one', 'sign-in.yaml'), /on the screen/)
        assert.equal(attempts, 1)
        assert.deepEqual(fleet.actions, ['elements'])
    }
})
