// Stand in for a foreground test suite. Use only the native identity the CLI supplied.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

const [platform, expected] = process.argv.slice(2)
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
} else {
    assert.equal(platform, 'ios')
    assert.equal(id, expected)
    assert.equal(serial, undefined)
    const listing = JSON.parse(execFileSync('xcrun', ['simctl', 'list', 'devices', 'booted', '-j'], { timeout: 10000 }))
    assert.ok(Object.values(listing.devices).flat().some(device => device.udid === id))
}
writeFileSync('ready', '', { flag: 'wx' })
for (let attempt = 0; attempt < 600 && !existsSync('finish'); attempt++) await delay(100)
assert.ok(existsSync('finish'), 'runner did not finish checking the live session')
writeFileSync('suite.xml', '<testsuite><testcase name="Native identity"/><testcase name="Optional check"><skipped/></testcase></testsuite>', { flag: 'wx' })
