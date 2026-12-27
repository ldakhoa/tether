import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { readyForFlow, runFlow, verifyTyped } from './customer.mjs'
import { Fleet } from './fleet.mjs'
import { commandsInUnit, emulatorHelper, final, firewallTable, Scrubber, shownWords, Steps, until } from './steps.mjs'

const quiet = options => {
    const lines = []
    return { lines, steps: new Steps({ say: line => lines.push(line), ...options }) }
}

test('the worker uses the requested emulator profile and defaults to phone', async t => {
    const old = process.env.CHECK_PROFILE
    t.after(() => {
        if (old === undefined) delete process.env.CHECK_PROFILE
        else process.env.CHECK_PROFILE = old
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
    await Fleet.prototype.setUp.call(fleet, { slots: 1, abi: 'x86_64' })
    process.env.CHECK_PROFILE = 'small-phone'
    await Fleet.prototype.setUp.call(fleet, { slots: 1, abi: 'x86_64' })
    assert.deepEqual(images, ['phone', 'small-phone'].map(name => `${name}@system-images/android-35/google_apis/x86_64/`))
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

const dialog = [{ identifier: 'android:id/alertTitle' }, { identifier: 'android:id/aerr_wait', enabled: true }]
const form = [{ role: 'Button', label: 'Sign in' }, { role: 'TextField', value: 'someone@example.com' }]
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

test('wait for the same disposable WSL emulator to have spare CPU before submitting a flow', async t => {
    const old = process.env.CHECK_WSL_LOAD
    t.after(() => {
        if (old === undefined) delete process.env.CHECK_WSL_LOAD
        else process.env.CHECK_WSL_LOAD = old
    })
    t.mock.method(console, 'log', () => {})
    const first = { generation: 'first', device: 'test-phone', state: 'ready' }
    let current = first
    const replies = ['dialog', 'unavailable', 'launcher']
    const fleet = {
        ready: () => [{ slot: 1 }],
        shell: (target, command) => {
            assert.deepEqual(target, { slot: 1, device: first.device })
            assert.match(command, /uiautomator dump/)
            assert.ok(replies.length)
            return replies.shift()
        },
        record: slot => { assert.equal(slot, 1); return current },
        emulator: device => { assert.equal(device, first.device); return { pid: 12 } },
    }
    let time = 0
    let total = 0
    const cores = [2.3, 1.1, 0.9, 1.5, 1.2, 1.4, 0.8, 0.8, 0.9, 0.8, 0.7, 0.7, 0.7]
    const check = {
        usage: pid => { assert.equal(pid, 12); return total },
        now: () => time,
        wait: ms => { total += ms * cores.shift(); time += ms },
    }
    delete process.env.CHECK_WSL_LOAD
    await readyForFlow(fleet, check)
    assert.equal(time, 0)
    process.env.CHECK_WSL_LOAD = '1'
    await readyForFlow(fleet, check)
    assert.equal(time, 39_000)
    assert.equal(replies.length, 0)
    await assert.rejects(readyForFlow(fleet, { ...check, wait: ms => { time += ms; total += 2 * ms } }), /did not settle/)
    assert.equal(time, 39_000 + 8 * 60_000)
    await assert.rejects(readyForFlow(fleet, { ...check, wait: ms => {
        time += ms
        current = { ...first, generation: 'next' }
    } }), /emulator changed/)
})
