// Stand in for a foreground test suite. Use only the native identity the CLI supplied.
import assert from 'node:assert/strict'
import { verifyLogin } from './android-session/receipt.mjs'
import { execFileSync } from 'node:child_process'
import { existsSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

const args = process.argv.slice(2)
const longIdle = args.at(-1) === '--long-idle'
if (longIdle) args.pop()
const measure = args.at(-1) === '--native-size'
if (measure) args.pop()
const [platform, expected, isolation, loginProbe] = args
const { TETHER_DEVICE_ID: id, ANDROID_SERIAL: serial } = process.env
assert.equal(process.env.TETHER_PLATFORM, platform)
for (const key of ['TETHER_HUB_API_TOKEN', 'TETHER_HUB_RUN_TOKEN', 'TETHER_HUB_TOKEN']) {
    assert.ok(!(key in process.env), 'driver inherited a Fleet credential')
}
if (platform === 'android') {
    assert.match(id, /^emulator-\d+$/)
    assert.equal(serial, id)
    const adb = join(process.env.ANDROID_HOME, 'platform-tools/adb')
    const output = execFileSync(adb, ['-s', serial, 'emu', 'avd', 'name'], { timeout: 10000, encoding: 'utf8' })
    assert.deepEqual(output.trim().split(/\r?\n/), [expected, 'OK'])
    if (measure) {
        const screen = execFileSync(adb, ['-s', serial, 'shell', 'wm', 'size'], { timeout: 10000, encoding: 'utf8' })
        const size = /^Physical size: (\d+x\d+)$/m.exec(screen)?.[1]
        assert.ok(size)
        writeFileSync('native-size', size, { flag: 'wx' })
    }
    if (isolation) {
        assert.match(expected, /^Fleet-CI-[0-9a-f-]{36}$/i)
        assert.ok(['seed', 'verify'].includes(isolation))
        const apk = 'isolation.apk'
        const app = 'dev.tether.testapp.debuggable'
        const call = (...args) => execFileSync(adb, ['-s', serial, ...args], { timeout: 20000, encoding: 'utf8' }).trim()
        const shell = (...args) => call('shell', ...args)
        if (loginProbe === 'login') {
            const probe = 'dev.tether.sessionprobe'
            console.error('worker check: login install')
            assert.equal(shell('pm', 'list', 'packages', probe), '')
            assert.match(call('install', 'login.apk'), /Success/)
            const check = (mode, state, granted) => {
                console.error('worker check: login ' + mode)
                const result = shell('am', 'instrument', '-w', '-e', 'mode', mode, probe + '/.SessionProbe')
                verifyLogin(result, state, granted)
            }
            check('fresh', 'empty', false)
            if (isolation === 'seed') {
                shell('pm', 'grant', probe, 'android.permission.RECORD_AUDIO')
                shell('pm', 'grant', probe, 'android.permission.ACCESS_COARSE_LOCATION')
                check('login', 'authenticated', true)
                shell('am', 'force-stop', probe)
                check('resume', 'authenticated', true)
                assert.match(call('install', '-r', 'login.apk'), /Success/)
                check('resume', 'authenticated', true)
                check('fresh', 'inherited', true)
            }
            writeFileSync('login-' + isolation, '', { flag: 'wx' })
        }
        console.error('worker check: fresh install')
        assert.equal(shell('pm', 'list', 'packages', app), '')
        assert.match(call('install', apk), /Success/)
        console.error('worker check: runtime permission')
        const camera = () => {
            const dump = shell('dumpsys', 'package', app)
            console.error('worker check: camera declaration')
            assert.match(dump, /^\s*android\.permission\.CAMERA\s*$/m)
            console.error('worker check: camera user')
            assert.match(dump, /User 0:.*installed=true/)
            console.error('worker check: runtime section')
            assert.match(dump, /runtime permissions:/)
            // A never-granted runtime permission may have no override row.
            // Verify the same parser sees an explicit grant in the seed job.
            const rows = dump.split('\n').filter(line => line.trim().startsWith('android.permission.CAMERA:'))
            console.error('worker check: camera override')
            for (const row of rows) assert.match(row, /granted=(true|false)\b/)
            return rows.some(row => /granted=true\b/.test(row))
        }
        assert.equal(camera(), false)
        const files = (...args) => shell('run-as', app, ...args)
        const proxy = () => shell('settings', 'get', 'global', 'http_proxy')
        const airplane = () => shell('cmd', 'connectivity', 'airplane-mode')
        const ops = () => {
            const result = shell('cmd', 'appops', 'get', app, 'RUN_IN_BACKGROUND')
            // Android may report a UID default before the package override.
            const modes = Array.from(result.matchAll(/RUN_IN_BACKGROUND: ([a-z]+)/g), match => match[1])
            console.error('worker check: background modes ' + modes.join(' '))
            return modes
        }
        console.error('worker check: initial state')
        assert.equal(airplane(), 'disabled')
        console.error('worker check: no inherited proxy')
        assert.ok(['null', ':0', ''].includes(proxy()))
        console.error('worker check: initial background')
        assert.ok(!ops().includes('ignore'))
        console.error('worker check: private storage')
        files('mkdir', '-p', 'files')
        assert.ok(!files('ls', 'files').split(/\s+/).includes('session-marker'))
        if (isolation === 'seed') {
            console.error('worker check: runtime grant')
            shell('pm', 'grant', app, 'android.permission.CAMERA')
            assert.equal(camera(), true)
            files('touch', 'files/session-marker')
            assert.match(files('ls', 'files'), /session-marker/)
            console.error('worker check: background policy')
            shell('cmd', 'appops', 'set', app, 'RUN_IN_BACKGROUND', 'ignore')
            assert.ok(ops().includes('ignore'))
            console.error('worker check: local proxy')
            shell('settings', 'put', 'global', 'http_proxy', '127.0.0.1:9')
            assert.ok(proxy() === '127.0.0.1:9')
            console.error('worker check: airplane mode')
            shell('cmd', 'connectivity', 'airplane-mode', 'enable')
            assert.equal(airplane(), 'enabled')
        }
    }
} else {
    assert.equal(platform, 'ios')
    assert.equal(id, expected)
    assert.equal(serial, undefined)
    const privateIOS = isolation === 'ios-private'
    const set = process.env.TETHER_SIM_DEVICE_SET
    // A job log shows only fixed stage names (fleet-diagnostics.mjs), so a failure before the
    // first probe names its stage instead of leaving a raw error with paths or identifiers.
    const inventory = privateIOS ? 'ios private inventory' : 'ios inventory'
    console.error('worker check: ' + inventory)
    const execute = privateIOS
        ? (await import('./ios-session/private.mjs')).privateCommands(set)
        : execFileSync
    let listing
    try {
        listing = JSON.parse(execute('xcrun', ['simctl', 'list', 'devices', ...(privateIOS ? [] : ['booted']), '-j'], { timeout: 30000 }))
    } catch (error) {
        throw new Error('worker check: ' + inventory + ' ' + (error.code === 'ETIMEDOUT' ? 'timeout' : 'failed'))
    }
    const device = Object.values(listing.devices).flat().find(device => device.udid === id)
    if (!device) throw new Error('worker check: ios device not listed')
    if (measure) {
        // Portrait panel dimensions of the two models created by test-flow-live.sh.
        const sizes = new Map([
            ['com.apple.CoreSimulator.SimDeviceType.iPhone-17', '1206x2622'],
            ['com.apple.CoreSimulator.SimDeviceType.iPhone-16', '1179x2556'],
        ])
        const size = sizes.get(device.deviceTypeIdentifier)
        assert.ok(size, 'unknown test simulator display')
        writeFileSync('native-size', size, { flag: 'wx' })
    }
    if (privateIOS || isolation === 'ios-login') {
        const { checkLogin } = await import('./ios-session/probe.mjs')
        console.error(privateIOS ? 'worker check: ios private identity' : 'worker check: ios identity')
        await checkLogin(id, loginProbe, listing, execFileSync, undefined, privateIOS ? set : undefined)
        writeFileSync('login-ios', '', { flag: 'wx' })
    }
}
writeFileSync('ready', String(process.pid), { flag: 'wx' })
for (let attempt = 0; attempt < (longIdle ? 3400 : 600) && !existsSync('finish'); attempt++) await delay(100)
assert.ok(existsSync('finish'), 'runner did not finish checking the live session')
writeFileSync('suite.xml', '<testsuite><testcase name="Native identity"/><testcase name="Optional check"><skipped/></testcase></testsuite>', { flag: 'wx' })
