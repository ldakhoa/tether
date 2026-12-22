import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { lstatSync, readFileSync, realpathSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const workerName = /^Fleet-CI-[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i

export function privateGuest(expected, env = process.env, root = process.cwd(), execute = execFileSync) {
    const { TETHER_DEVICE_ID: id, ANDROID_SERIAL: serial, ANDROID_HOME: sdk } = env
    const port = /^emulator-(\d{4})$/.exec(id)?.[1]
    assert.ok(port && Number(port) % 2 === 0 && serial === id && workerName.test(expected),
        'Wrong native Android worker identity')
    assert.ok(!['ADB_SERVER_SOCKET', 'ANDROID_ADB_SERVER_ADDRESS', 'ANDROID_ADB_SERVER_PORT']
        .some(key => env[key]), 'Android worker requires the local ADB server')
    function command(binary, args, stage, input) {
        try {
            return execute(binary, args, { encoding: 'utf8', stdio: 'pipe', timeout: 20000, input }).trim()
        } catch {
            throw new Error('Android worker ' + stage + ' failed')
        }
    }

    const home = join(realpathSync(root), 'daemon', 'FleetAVDs')
    const folder = join(home, expected + '.avd')
    const file = expected + '.ini'
    function privateHome() {
        const stat = lstatSync(home)
        return realpathSync(env.ANDROID_AVD_HOME) === home && realpathSync(home) === home &&
            stat.isDirectory() && stat.uid === process.getuid() && (stat.mode & 0o077) === 0 &&
            lstatSync(folder).isDirectory() && lstatSync(join(home, file)).isFile()
    }
    function listener(target = port) {
        const reply = command('/usr/sbin/lsof', ['-nP', '-a', '-iTCP:' + target, '-sTCP:LISTEN', '-Fp'], 'listener check')
        // Some macOS lsof builds include one f field per descriptor
        // even with -Fp. Require exactly one process record.
        return /^p([1-9]\d*)(?:\nf\d+)*$/.exec(reply)?.[1]
    }
    let pid
    function verifyHeadless() {
        try {
            assert.ok(privateHome())
            const current = listener()
            assert.ok(current && (!pid || pid === current))
            const executable = command('/bin/ps', ['-ww', '-p', current, '-o', 'comm='], 'process check')
            // The SDK's headless executable with -no-window has no Mac clipboard bridge.
            const headless = realpathSync(join(sdk, 'emulator/qemu/darwin-aarch64/qemu-system-aarch64-headless'))
            assert.ok(realpathSync(executable) === headless)
            const announcements = new Set()
            for (const dir of [join(env.HOME, 'Library/Caches/TemporaryItems'), env.TMPDIR || tmpdir()]) {
                const path = join(dir, 'avd', 'running', 'pid_' + current + '.ini')
                try {
                    assert.ok(lstatSync(path).isFile())
                    announcements.add(realpathSync(path))
                } catch (error) {
                    if (error.code !== 'ENOENT') throw error
                }
            }
            assert.ok(announcements.size === 1)
            const lines = readFileSync([...announcements][0], 'utf8').split(/\r?\n/)
            const property = key => {
                const rows = lines.filter(line => line.startsWith(key + '='))
                assert.ok(rows.length === 1)
                return rows[0].slice(key.length + 1)
            }
            const args = property('cmdline').match(/"[^"]*"/g) ?? []
            assert.ok(property('avd.id') === expected && realpathSync(property('avd.dir')) === folder &&
                property('port.serial') === port && property('port.adb') === String(Number(port) + 1) &&
                realpathSync(args[0]?.slice(1, -1)) === headless &&
                args.includes('"-no-window"') && args.includes('"-no-snapshot"'))
            pid = current
        } catch {
            throw new Error('Could not verify the private headless Android worker')
        }
    }
    verifyHeadless()

    const adb = join(sdk, 'platform-tools/adb')
    const server = listener('5037')
    assert.ok(server, 'Missing Android worker ADB server')
    const bySerial = (...args) => command(adb, ['-s', serial, ...args], 'identity check')
    assert.ok(bySerial('emu', 'avd', 'name').split(/\r?\n/).join('\n') ===
        expected + '\nOK', 'Wrong Android worker AVD')
    function mapping() {
        const rows = command(adb, ['devices', '-l'], 'transport check').split(/\r?\n/)
        const matches = rows.filter(line => line.split(/\s/, 1)[0] === serial)
        const transports = matches[0]?.match(/\btransport_id:\S+/g) ?? []
        const transport = /^transport_id:([1-9]\d*)$/.exec(transports[0])?.[1]
        assert.ok(matches.length === 1 && transports.length === 1 && transport &&
            /^\S+\s+device\s/.test(matches[0]) && rows.filter(line => line.split(/\s+/).includes(transports[0])).length === 1,
            'Missing or ambiguous Android worker transport')
        return transport
    }
    const transport = mapping()
    const boot = bySerial('shell', 'cat', '/proc/sys/kernel/random/boot_id')
    assert.ok(/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(boot), 'Invalid Android worker boot identity')
    function verify() {
        verifyHeadless()
        assert.ok(listener('5037') === server && mapping() === transport, 'Android worker transport changed')
        assert.ok(bySerial('shell', 'getprop', 'ro.boot.qemu.avd_name') === expected, 'Wrong Android worker transport')
    }
    function call(kind, ...args) {
        verify()
        let input
        if (kind === 'install') {
            const file = args.pop()
            assert.ok(['login.apk', 'isolation.apk'].includes(file) && (args.length === 0 ||
                (args.length === 1 && args[0] === '-r')), 'Unexpected Android worker install')
            const path = join(root, file)
            assert.ok(lstatSync(path).isFile(), 'Missing Android worker APK')
            input = readFileSync(path)
            args = ['cmd', 'package', 'install', ...args, '-S', String(input.length)]
        } else {
            assert.equal(kind, 'shell')
        }
        assert.ok(args.length > 0 && args.every(arg => typeof arg === 'string' && /^[a-zA-Z0-9_.:/-]+$/.test(arg)),
            'Unexpected Android worker command')
        // ADB can reuse numeric transport IDs. Check the selected guest again inside
        // the very shell that executes the command, including streamed APK installs.
        const guarded = `[ "$(getprop ro.boot.qemu.avd_name)" = "${expected}" ] && ` +
            `[ "$(cat /proc/sys/kernel/random/boot_id)" = "${boot}" ] || exit 73; exec ${args.join(' ')}`
        return command(adb, ['-s', serial, 'shell', '-T', guarded], 'ADB command', input)
    }
    verify()
    return { call, verify }
}
