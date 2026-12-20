import assert from 'node:assert/strict'
import childProcess from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { syncBuiltinESMExports } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'

const worker = 'Fleet-CI-00000000-0000-0000-0000-000000000001'
const serial = 'emulator-5554'
const boot = '00000000-0000-0000-0000-000000000222'
const app = 'dev.tether.testapp.debuggable'
const probe = 'dev.tether.sessionprobe'

function fixture(t, { replace = false, name = worker } = {}) {
    const root = realpathSync(mkdtempSync(join(tmpdir(), 'android-driver-test-')))
    t.after(() => rmSync(root, { recursive: true, force: true }))
    const sdk = join(root, 'sdk')
    const home = join(root, 'daemon/FleetAVDs')
    const folder = join(home, name + '.avd')
    const headless = join(sdk, 'emulator/qemu/darwin-aarch64/qemu-system-aarch64-headless')
    const running = join(root, 'avd/running')
    mkdirSync(home, { recursive: true, mode: 0o700 })
    mkdirSync(folder)
    mkdirSync(dirname(headless), { recursive: true })
    mkdirSync(running, { recursive: true })
    writeFileSync(headless, '')
    writeFileSync(join(home, name + '.ini'), 'path=' + folder)
    writeFileSync(join(running, 'pid_123.ini'), [
        'avd.id=' + name, 'avd.dir=' + folder, 'port.serial=5554', 'port.adb=5555',
        'cmdline="' + headless + '" "-avd" "' + name + '" "-no-window" "-no-snapshot"',
    ].join('\n'))
    for (const file of ['isolation.apk', 'login.apk', 'finish']) writeFileSync(join(root, file), file)

    const installs = []
    const calls = []
    let replaced = false
    let camera = false
    let marker = false
    let proxy = 'null'
    let airplane = 'disabled'
    let background = 'allow'
    let loggedIn = false
    function shell(args) {
        const command = args.join(' ')
        switch (command) {
            case 'wm size': return 'Physical size: 1080x1920'
            case 'pm list packages ' + app:
                replaced = replace
                return ''
            case 'pm list packages ' + probe: return ''
            case 'dumpsys package ' + app:
                return 'android.permission.CAMERA\nUser 0: installed=true\nruntime permissions:\n' +
                    'android.permission.CAMERA: granted=' + camera
            case 'pm grant ' + app + ' android.permission.CAMERA': camera = true; return ''
            case 'run-as ' + app + ' mkdir -p files': return ''
            case 'run-as ' + app + ' ls files': return marker ? 'session-marker' : ''
            case 'run-as ' + app + ' touch files/session-marker': marker = true; return ''
            case 'settings get global http_proxy': return proxy
            case 'settings put global http_proxy 127.0.0.1:9': proxy = '127.0.0.1:9'; return ''
            case 'cmd connectivity airplane-mode': return airplane
            case 'cmd connectivity airplane-mode enable': airplane = 'enabled'; return ''
            case 'cmd appops get ' + app + ' RUN_IN_BACKGROUND': return 'RUN_IN_BACKGROUND: ' + background
            case 'cmd appops set ' + app + ' RUN_IN_BACKGROUND ignore': background = 'ignore'; return ''
            case 'pm grant ' + probe + ' android.permission.RECORD_AUDIO':
            case 'pm grant ' + probe + ' android.permission.ACCESS_COARSE_LOCATION':
            case 'am force-stop ' + probe: return ''
        }
        assert.deepEqual(args.slice(0, 5), ['am', 'instrument', '-w', '-e', 'mode'])
        assert.equal(args.at(-1), probe + '/.SessionProbe')
        const mode = args[5]
        if (mode === 'login') loggedIn = true
        const fields = {
            session: loggedIn ? mode === 'fresh' ? 'inherited' : 'authenticated' : 'empty',
            cookie: loggedIn ? 'authenticated' : 'empty',
            microphone: loggedIn, location: loggedIn,
        }
        if (args[7] === 'clipboard') fields.clipboard = args[8] === 'check' ? 'checked-empty' : 'round-trip'
        return Object.entries(fields).map(([key, value]) => 'INSTRUMENTATION_RESULT: ' + key + '=' + value)
            .concat('INSTRUMENTATION_CODE: -1').join('\n')
    }
    function execute(binary, args, options) {
        calls.push([binary, ...args])
        if (binary === '/usr/sbin/lsof') {
            return args.includes('-iTCP:5037') ? 'p456' : replaced ? 'p124' : 'p123'
        }
        if (binary === '/bin/ps') return headless
        assert.equal(binary, join(sdk, 'platform-tools/adb'))
        if (args[0] === 'devices') return serial + ' device transport_id:' + (replaced ? '18' : '17')
        assert.deepEqual(args.slice(0, 2), ['-s', serial])
        if (args[2] === 'emu') return name + '\nOK\n'
        if (args[3] === 'getprop') return replaced ? 'Different-Fake-Guest' : name
        if (args[3] === 'cat') return replaced ? '00000000-0000-0000-0000-000000000333' : boot
        if (args[2] === 'install') {
            installs.push({ apk: args.at(-1), guarded: false })
            return 'Success'
        }
        assert.equal(args[2], 'shell')
        if (args[3] !== '-T') return shell(args.slice(3))
        const guarded = args[4]
        assert.ok(guarded.includes(name) && guarded.includes(boot))
        const command = guarded.split('; exec ')[1]
        if (command.startsWith('cmd package install ')) {
            installs.push({ apk: options.input.toString(), guarded: true })
            return 'Success'
        }
        return shell(command.split(' '))
    }
    async function run(...args) {
        const original = { env: process.env, argv: process.argv, cwd: process.cwd(), execute: childProcess.execFileSync }
        try {
            process.env = {
                HOME: root, TMPDIR: root, ANDROID_HOME: sdk, ANDROID_AVD_HOME: home,
                TETHER_DEVICE_ID: serial, ANDROID_SERIAL: serial, TETHER_PLATFORM: 'android',
            }
            process.argv = ['node', 'fleet-driver.mjs', 'android', name, ...args]
            process.chdir(root)
            childProcess.execFileSync = execute
            syncBuiltinESMExports()
            await import('../fleet-driver.mjs?fixture=' + encodeURIComponent(root))
        } finally {
            childProcess.execFileSync = original.execute
            syncBuiltinESMExports()
            process.chdir(original.cwd)
            process.argv = original.argv
            process.env = original.env
        }
    }
    return { run, installs, calls, has: file => existsSync(join(root, file)), replaced: () => replaced }
}

for (const phase of ['seed', 'verify']) {
    test(phase + ' without login refuses a changed fake guest before install', async t => {
        const f = fixture(t, { replace: true })
        const failure = await f.run(phase).catch(error => error)
        assert.equal(f.replaced(), true)
        assert.deepEqual(f.installs, [])
        assert.match(failure?.message ?? '', /Could not verify the private headless Android worker/)
        assert.equal(f.has('ready'), false)
    })

    test(phase + ' without login installs only the isolation APK through the private guest', async t => {
        const f = fixture(t)
        await f.run(phase)
        assert.deepEqual(f.installs, [{ apk: 'isolation.apk', guarded: true }])
        assert.equal(f.has('login-' + phase), false)
        assert.equal(f.has('ready'), true)
        assert.equal(f.has('suite.xml'), true)
    })

    test(phase + ' with login keeps the login receipt and guarded installs', async t => {
        const f = fixture(t)
        await f.run(phase, 'login')
        const apks = phase === 'seed' ? ['login.apk', 'login.apk', 'isolation.apk'] : ['login.apk', 'isolation.apk']
        assert.deepEqual(f.installs, apks.map(apk => ({ apk, guarded: true })))
        assert.equal(f.has('login-' + phase), true)
        assert.equal(f.has('ready'), true)
    })
}

test('ordinary Android measurement uses the shared guest path', async t => {
    const f = fixture(t, { name: 'TetherTest-Fake' })
    await f.run('--native-size')
    assert.deepEqual(f.calls.map(call => call.slice(1)), [
        ['-s', serial, 'emu', 'avd', 'name'],
        ['-s', serial, 'shell', 'wm', 'size'],
    ])
    assert.deepEqual(f.installs, [])
    assert.equal(f.has('native-size'), true)
    assert.equal(f.has('ready'), true)
})
