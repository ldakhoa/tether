// Verify the installed command through its local daemon, independently of
// the Swift keyboard tests. Never retry an edit, even on transport failure.
import assert from 'node:assert/strict'
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync } from 'node:fs'
import { setTimeout as wait } from 'node:timers/promises'
import { launchSimulatorHost, readSimulatorInventory, simulatorSet } from './fleet-simulator.mjs'
import { waitForKeyboardGuest } from './keyboard-ready.mjs'

const phone = 'com.apple.CoreSimulator.SimDeviceType.iPhone-17'
const requested = ['26.3.1', '27.0']
const bundle = 'dev.tether.a11yfixture'

function installation(suite) {
    switch (suite) {
    case 'installed': return { current: false }
    case 'installed-current': return { current: true }
    case 'installed-current-27': return { current: true, required: '27.0' }
    default: assert.fail('Unknown installed suite')
    }
}

// Select once before checkout and verify the installed source again before building.
function releaseRevision(suite, revision) {
    assert.ok(typeof revision === 'string' && revision.length === 40 && /^[0-9a-f]+$/.test(revision),
        'Expected the full workflow commit')
    return installation(suite).current ? revision : '473c632b9b60fe5fab95f54ce30f1bbf5029f916'
}

// The two dashboard checks also belong to the pinned Release. Use only
// loopback demo hosts for the current build's browser and client handoffs.
function browserChecks(suite) {
    const names = [
        'tablet workspace clears the status bar and home indicator even when scrolling',
        'phone tabs center their icons, keep their names and show labels again in the sidebar',
    ]
    if (installation(suite).current) {
        names.push(
            'an offline Mac stops offering devices to browsers, CLI, MCP and parallel flows',
            'browser cold boot retains a marker until the QA session ends',
            'two browser accounts, an MCP client and queued CI contend without reviving ended sessions',
        )
    }
    // Each title is a literal in both the test filter and the JUnit XPath.
    for (const name of names) assert.match(name, /^[a-zA-Z ,]+$/)
    return names.join('|')
}

export function selectRuntimes({ runtimes }, required) {
    const available = runtimes.filter(row => row.isAvailable === true &&
        row.supportedDeviceTypes?.some(type => type.identifier === phone) &&
        /^com\.apple\.CoreSimulator\.SimRuntime\.iOS-\d+-\d+(-\d+)?$/.test(row.identifier))
    const versions = new Map()
    const ids = new Set()
    for (const { identifier, version } of available) {
        assert.match(version, /^\d+\.\d+(\.\d+)?$/)
        if (parseInt(version, 10) < 26) continue
        const suffix = identifier.split('.iOS-')[1].replaceAll('-', '.')
        assert.ok(version === suffix || version.startsWith(suffix + '.'), 'runtime version mismatch')
        assert.ok(!versions.has(version) && !ids.has(identifier), 'ambiguous iOS runtime')
        versions.set(version, { identifier, version })
        ids.add(identifier)
    }
    if (required) {
        assert.ok(versions.has(required), `This check requires iOS ${required} on iPhone 17`)
        return [versions.get(required)]
    }
    assert.ok(versions.size > 0, 'No installed iPhone 17 runtime for iOS 26 or newer')
    const matches = requested.filter(v => versions.has(v)).map(v => versions.get(v))
    const latest = [...versions.keys()].sort((a, b) => b.localeCompare(a, 'en', { numeric: true }))[0]
    return matches.length ? matches : [versions.get(latest)]
}

function parse(text) {
    try {
        return JSON.parse(text)
    } catch {
        throw new Error('Missing or invalid JSON from the installed CLI')
    }
}

class UnexpectedTypingSuccess extends Error {}

// A failed spawn, declined permission or unrelated tool failure is not
// evidence that a particular edit was refused.
export function receipt(tool, { status, stdout }, refusal) {
    if (tool === 'type_text' && refusal && status === 0) {
        throw new UnexpectedTypingSuccess('The installed CLI reported success for a refused edit.')
    }
    assert.equal(status, refusal ? 1 : 0, `unexpected ${tool} exit`)
    const result = parse(stdout)
    assert.equal(result.isError ?? false, Boolean(refusal), `unexpected ${tool} result`)
    const text = result.content?.find(item => item.type === 'text')?.text
    assert.ok(text && (!refusal || text.includes(refusal)), `missing ${tool} evidence`)
    return text
}

export function fieldVisible({ root, omitted }, expected, { marker, preserved, focus, beforeTap } = {}) {
    assert.ok(root && !omitted, 'incomplete accessibility tree')
    const nodes = [root]
    for (const node of nodes) nodes.push(...(node.children ?? []))
    assert.ok(!nodes.some(node => node.identifier === 'unexpectedPaste'), 'paste attempted')
    const fields = nodes.filter(node => node.identifier === 'codeField')
    assert.ok(fields.length <= 1, 'ambiguous code field')
    if (focus || beforeTap) {
        const focused = nodes.filter(node => Array.isArray(node.traits) && node.traits.includes('focused'))
        const [field] = fields
        if (!field || field.enabled !== true || field.traits?.includes('secure') ||
            !(field.frame?.width > 0 && field.frame?.height > 0)) return false
        if (beforeTap && focused.length !== 0) return false
        // UIKit can expose the field before it verifies the focused text.
        if (focus && (focused.length !== 1 || focused[0] !== field || !field.traits.includes('nonSecure'))) return false
    }
    if (preserved && fields.length) assert.ok(fields[0].value === expected, 'refusal changed the original field')
    return fields.length === 1 && (fields[0].value ?? '') === expected &&
        (!marker || nodes.some(node => node.identifier === marker))
}

const unchanged = 'The focused field did not change after typing. Check the field before trying again.'
const focus = 'Focus a field in an app enabled for direct typing on this Mac.'
export async function exerciseTyping(approved, call, observe) {
    const type = (text, typing, clear, refusal) => call('type_text', { text, typing, clear }, refusal)
    const args = ['--check-typing']
    if (!approved) args.push('--open-keyboard')
    call('launch_app', { bundle_id: bundle, arguments: args, terminate_running: true })
    if (approved) {
        // Follow the native delegate test. Let the app finish presenting the
        // field, then bring up the keyboard with one targeted user action.
        await observe('', { beforeTap: true })
        call('tap', { identifier: 'codeField' })
    }
    await observe('', { focus: true })
    if (approved) {
        // The delegate marks refusedReplacement only after rejecting all four
        // zeros and then seeing a single edit over the original four digits.
        try {
            type('0000', 'keys', false, unchanged)
        } catch (error) {
            if (!(error instanceof UnexpectedTypingSuccess)) throw error
            // Distinguish an incorrect success receipt from missing key
            // delivery without printing text or attempting the edit again.
            try {
                await observe('', { marker: 'rejectedZeros4' })
            } catch {
                throw new Error('Typing reported success. The check could not confirm all four rejected keys.')
            }
            throw new Error('Typing reported success but the delegate rejected all four keys.')
        }
        await observe('', { marker: 'rejectedZeros4' })
    }
    type('1234', 'keys', false)
    await observe('1234')
    if (!approved) {
        type('đổi', 'keys', true, 'Typing with keys enters US keyboard characters only. Use auto typing for this text.')
        await observe('1234', { preserved: true })
        type('đổi', 'auto', true, focus)
        await observe('1234', { preserved: true })
        type('đổi', 'direct', true, 'listed by this Mac\'s operator in TETHER_SIMULATOR_TEXT_APPS. Nothing was typed.')
        await observe('1234', { preserved: true })
        call('fill', { fields: [{ identifier: 'codeField', text: 'đổi' }] }, focus)
        await observe('1234', { preserved: true })
        return
    }
    type('é0', 'direct', true, unchanged)
    await observe('1234', { marker: 'refusedReplacement', preserved: true })
    type('đổi', 'direct', true)
    await observe('đổi')
    type('東京🙂', 'auto', true)
    await observe('東京🙂')
}

async function untilStable(read, count, description, interval = 250) {
    const end = performance.now() + 60_000
    let consecutive = 0
    while (performance.now() < end) {
        consecutive = read() ? consecutive + 1 : 0
        if (consecutive === count) return
        await wait(interval)
    }
    throw new Error(`No stable readback for ${description}`)
}

// Keep the simulator backend on the Xcode used to select and create the guest.
export function daemonEnvironment(bin, approved, { HOME, PATH, TMPDIR, DEVELOPER_DIR }) {
    return {
        HOME, PATH, TMPDIR, TETHER_VIEWPROBE_LIBRARY: bin + '/TetherViewProbe.dylib',
        TETHER_SIMULATOR_TEXT_APPS: approved ? bundle : 'dev.tether.webfixture',
        ...(DEVELOPER_DIR ? { DEVELOPER_DIR } : {}),
    }
}

async function profile(work, id, name, approved) {
    const dir = mkdtempSync(work + '/session-')
    const socket = dir + '/local.sock'
    const bin = work + '/install/share/tether/bin'
    const { PATH } = process.env
    const daemon = launchSimulatorHost(() => spawn(bin + '/tether-daemon', [
        '--socket', socket, '--state-dir', dir, '--platforms', 'ios', '--no-real-devices',
        '--no-device-sound', '--detached', '--offer', id,
        '--allow', 'list_devices,launch_app,describe_ui,type_text,fill' + (approved ? ',tap' : ''),
    ], {
        cwd: dir, stdio: 'ignore',
        env: daemonEnvironment(bin, approved, process.env),
    }))
    const closed = new Promise(resolve => daemon.once('close', resolve))
    let failed = false
    daemon.once('error', () => { failed = true })
    function call(tool, args, refusal) {
        const input = tool === 'list_devices' ? args : { device: id, ...args }
        return receipt(tool, spawnSync(work + '/install/bin/tether', [
            'call', tool, '--args', JSON.stringify(input), '--json',
        ], {
            cwd: dir, encoding: 'utf8', timeout: 90_000, killSignal: 'SIGKILL',
            env: { HOME: dir, PATH, TMPDIR: dir, TETHER_MCP_SOCKET: socket, TETHER_MCP_NO_LAUNCH: '1' },
        }), refusal)
    }
    try {
        await untilStable(() => {
            assert.ok(!failed && daemon.exitCode === null, 'installed daemon unavailable')
            if (!existsSync(socket)) return false
            const { devices } = parse(call('list_devices', { format: 'json', state: 'booted' }))
            if (!devices.length) return false
            assert.ok(devices.length === 1 && devices[0].id === id && devices[0].name === name,
                'installed daemon did not isolate the requested simulator')
            return true
        }, 1, 'booted simulator')
        await exerciseTyping(approved, call, (expected, options = {}) => untilStable(() => {
            const tree = parse(call('describe_ui', { format: 'json' }))
            return fieldVisible(tree, expected, options)
        }, 3, options.focus ? 'code field focus' : options.marker ?? 'code field', options.focus ? 1000 : 250))
        console.log(approved ? 'Verified delegate refusal, direct replacement and automatic Unicode entry.'
            : 'Verified keys, auto, direct and fill refusals with the original field preserved.')
    } finally {
        daemon.kill('SIGTERM')
        const timer = setTimeout(() => daemon.kill('SIGKILL'), 10_000)
        await closed
        clearTimeout(timer)
    }
}

async function exercise(work, name, runtime) {
    assert.ok(process.platform === 'darwin' && process.arch === 'arm64' &&
        process.env.GITHUB_EVENT_NAME === 'workflow_dispatch', 'manual hosted Mac check only')
    const { guestMs, hostMs } = await waitForKeyboardGuest(name, process.env, { settleBeforeProbes: true })
    console.log(`The guest passed the probes in ${guestMs} ms and the final host CPU check took ${hostMs} ms.`)
    const id = process.env.TETHER_SIM_UDID
    const inventory = readSimulatorInventory(execFileSync, true)
    simulatorSet(inventory, { id, name, firstBoot: false })
    assert.ok(inventory.devices[runtime]?.some(row => row.udid === id && row.deviceTypeIdentifier === phone),
        'wrong simulator model or runtime')
    function guest(...args) {
        execFileSync('/usr/bin/xcrun', ['simctl', ...args], { timeout: 60_000, stdio: 'ignore' })
    }
    guest('spawn', id, 'defaults', 'write', 'com.apple.keyboard.preferences', 'DidShowContinuousPathIntroduction', '-bool', 'YES')
    guest('spawn', id, 'defaults', 'write', 'com.apple.Accessibility', 'ApplicationAccessibilityEnabled', '-bool', 'YES')
    for (const key of ['com.apple.accessibility.cache.ax', 'com.apple.accessibility.cache.app.ax']) {
        guest('spawn', id, 'notifyutil', '-p', key)
    }
    guest('install', id, work + '/keyboard/native/TetherA11yFixture.app')
    await profile(work, id, name, false)
    await profile(work, id, name, true)
}

if (import.meta.main) {
    const [, , action, ...args] = process.argv
    if (action === 'revision') {
        console.log(releaseRevision(...args))
    } else if (action === 'browser') {
        console.log(browserChecks(...args))
    } else if (action === 'select') {
        const { required } = installation(args[0])
        const selection = selectRuntimes(JSON.parse(readFileSync(0)), required)
        for (const version of required ? [required] : requested) {
            if (!selection.some(row => row.version === version)) {
                console.error(`::warning::Requested iOS ${version} is absent. This run cannot qualify that runtime.`)
            }
        }
        for (const row of selection) console.log(row.identifier, row.version)
    } else {
        assert.equal(action, 'exercise')
        await exercise(...args)
    }
}
