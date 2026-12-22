import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { spawnSync } from 'node:child_process'
import { privateGuest } from './private-guest.mjs'

function fixture(t) {
    const root = mkdtempSync(join(tmpdir(), 'android-worker-test-'))
    t.after(() => rmSync(root, { force: true, recursive: true }))
    const expected = 'Fleet-CI-00000000-0000-0000-0000-000000000001'
    const home = join(root, 'daemon', 'FleetAVDs')
    const folder = join(home, expected + '.avd')
    mkdirSync(join(root, 'daemon'))
    mkdirSync(home, { mode: 0o700 })
    mkdirSync(folder)
    writeFileSync(join(home, expected + '.ini'), 'path=' + folder)
    const running = join(root, 'avd/running')
    mkdirSync(running, { recursive: true })
    const env = {
        TETHER_DEVICE_ID: 'emulator-5554', ANDROID_SERIAL: 'emulator-5554',
        ANDROID_HOME: join(root, 'sdk'), ANDROID_AVD_HOME: home, HOME: root, TMPDIR: root,
    }
    const headless = join(env.ANDROID_HOME, 'emulator/qemu/darwin-aarch64/qemu-system-aarch64-headless')
    mkdirSync(dirname(headless), { recursive: true })
    writeFileSync(headless, '')
    writeFileSync(headless.replace(/-headless$/, ''), '')
    const ini = join(running, 'pid_123.ini')
    const announcement = [
        'avd.id=' + expected, 'avd.dir=' + folder + '/', 'port.serial=5554', 'port.adb=5555',
        'cmdline="' + headless + '" "-avd" "' + expected + '" "-no-window" "-no-snapshot" "-port" "5554"',
    ].join('\n')
    writeFileSync(ini, announcement)
    writeFileSync(join(root, 'login.apk'), 'synthetic bytes')
    const calls = []
    const replies = {
        console: expected + '\r\nOK\r\n',
        transport: 'List of devices attached\n' + env.ANDROID_SERIAL + ' device transport_id:17\n',
        guest: expected,
        boot: '00000000-0000-0000-0000-000000000222',
        process: headless,
        listener: 'p123\n',
        server: 'p234\n',
    }
    function execute(binary, args, options) {
        calls.push(args)
        assert.equal(options.stdio, 'pipe')
        if (binary === '/usr/sbin/lsof') return args.includes('-iTCP:5037') ? replies.server : replies.listener
        if (binary === '/bin/ps') return replies.process
        assert.equal(binary, join(env.ANDROID_HOME, 'platform-tools/adb'))
        if (args[0] === 'devices') return replies.transport
        assert.deepEqual(args.slice(0, 2), ['-s', env.ANDROID_SERIAL])
        if (args[2] === 'emu') return replies.console
        if (args[3] === 'getprop') return replies.guest
        if (args[3] === 'cat') return replies.boot
        assert.deepEqual(args.slice(2, 4), ['shell', '-T'])
        assert.ok(args[4].endsWith('exec cmd package install -S 15'))
        assert.equal(options.input.toString(), 'synthetic bytes')
        return 'Success'
    }
    const open = () => privateGuest(expected, env, root, execute)
    return { announcement, calls, env, ini, open, replies }
}

test('bind clipboard verification to the private AVD, headless process and assigned transport', t => {
    const f = fixture(t)
    const guest = f.open()
    assert.equal(guest.call('install', 'login.apk'), 'Success')
    assert.ok(f.calls.some(args => args.join(' ') === '-s emulator-5554 shell getprop ro.boot.qemu.avd_name'))
    assert.ok(f.calls.some(args => args.at(-1).endsWith('exec cmd package install -S 15')))
    f.replies.listener = 'p999'
    assert.throws(() => guest.verify(), /Could not verify the private headless Android worker/)
})

test('refuse a wrong native identity or non-private, windowed or ambiguous guest before adb', t => {
    const f = fixture(t)
    f.env.ANDROID_SERIAL = 'emulator-5556'
    assert.throws(f.open, /Wrong native Android worker identity/)
    f.env.ANDROID_SERIAL = f.env.TETHER_DEVICE_ID
    const home = f.env.ANDROID_AVD_HOME
    f.env.ANDROID_AVD_HOME = f.env.HOME
    assert.throws(f.open, /Could not verify the private headless Android worker/)
    f.env.ANDROID_AVD_HOME = home
    for (const bad of [
        f.announcement.replace(' "-no-window"', ''),
        f.announcement.replace('port.adb=5555', 'port.adb=5557'),
        f.announcement + '\nport.serial=5554',
        f.announcement.replace(/avd.dir=.*\n/, 'avd.dir=/non-private/guest.avd\n'),
    ]) {
        writeFileSync(f.ini, bad)
        assert.throws(f.open, /Could not verify the private headless Android worker/)
    }
    writeFileSync(f.ini, f.announcement)
    f.replies.process = f.replies.process.replace(/-headless$/, '')
    assert.throws(f.open, /Could not verify the private headless Android worker/)
    assert.ok(f.calls.every(args => args[0] === '-ww' || args[0] === '-nP'))
})

test('refuse an ADB transport that does not prove the same guest', t => {
    const f = fixture(t)
    const original = f.replies.transport
    f.replies.transport = original + original
    assert.throws(f.open, /Missing or ambiguous Android worker transport/)
    f.replies.transport = original
    f.replies.guest = 'synthetic-wrong-guest'
    assert.throws(f.open, { message: 'Wrong Android worker transport' })
    assert.ok(!f.calls.some(args => args.includes('install')))
})

test('revalidate before changing the guest even if the emulator is still listening', t => {
    for (const field of ['server', 'transport', 'listener', 'guest']) {
        const f = fixture(t)
        const guest = f.open()
        f.replies[field] = {
            server: 'p888',
            transport: f.replies.transport.replace('transport_id:17', 'transport_id:18') + 'emulator-5556 device transport_id:17\n',
            listener: 'p999',
            guest: 'different-guest',
        }[field]
        assert.throws(() => guest.call('install', 'login.apk'), /Android worker/)
        assert.ok(!f.calls.some(args => args.some(arg => /install/.test(arg))))
    }
})

test('the guest check and package install share one shell even if identity changes at dispatch', t => {
    const f = fixture(t)
    f.open().call('install', 'login.apk')
    const guarded = f.calls.at(-1)[4]
    // Execute the exact command with fake guest utilities and no SDK on PATH.
    const before = 'getprop() { echo "$GUEST"; }; cat() { echo "$BOOT"; }; '
    const root = f.env.HOME
    writeFileSync(join(root, 'cmd'), '#!/bin/sh\necho installed\n', { mode: 0o700 })
    for (const changed of ['GUEST', 'BOOT', 'neither']) {
        const env = { PATH: root, GUEST: f.replies.guest, BOOT: f.replies.boot }
        if (changed !== 'neither') env[changed] = 'changed'
        const result = spawnSync('/bin/sh', ['-c', before + guarded], { env, encoding: 'utf8' })
        assert.equal(result.status, changed === 'neither' ? 0 : 73)
        assert.equal(result.stdout, changed === 'neither' ? 'installed\n' : '')
    }
})

test('reject a redirected server, ambiguous mapping and unsupported input', t => {
    const f = fixture(t)
    f.env.ADB_SERVER_SOCKET = 'tcp:invalid:5037'
    assert.throws(f.open, /local ADB server/)
    delete f.env.ADB_SERVER_SOCKET
    const guest = f.open()
    assert.throws(() => guest.call('install', 'other.apk'), /Unexpected Android worker install/)
    assert.throws(() => guest.call('shell', 'echo', '$PATH'), /Unexpected Android worker command/)
    f.replies.transport += 'emulator-5556 device transport_id:17\n'
    assert.throws(guest.verify, /ambiguous Android worker transport/)
    assert.ok(!f.calls.some(args => args.includes('-T')))
})

test('one listener process may have descriptor fields but no second owner', t => {
    const f = fixture(t)
    f.replies.listener = 'p123\nf12\nf13\n'
    f.replies.server = 'p234\nf7\n'
    const guest = f.open()
    guest.verify()
    for (const reply of ['p123\nf12\np456\nf13', 'p123\nf12\np123', 'f12', 'p123\nx456', 'p123\nf']) {
        f.replies.listener = reply
        assert.throws(() => guest.verify(), /Could not verify the private headless Android worker/)
    }
})
