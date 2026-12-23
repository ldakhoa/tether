// The check itself; run.sh builds what it needs and starts it. See run.sh for what it does.
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:net'
import { join } from 'node:path'
import { account } from './account.mjs'
import { Fleet, LINUX } from './fleet.mjs'
import { collect, needFile, publish } from './machine.mjs'
import { Scrubber, Steps } from './steps.mjs'
import { system } from './system.mjs'

const [part] = process.argv.slice(2)
const parts = { account, system }
if (!parts[part]) throw new Error('Name a part: account or system.')
if (part === 'system' && !LINUX) throw new Error('The system part needs Linux.')

const freePort = () => new Promise((resolve, reject) => {
    const server = createServer().on('error', reject).listen(0, '127.0.0.1', () => {
        const { port } = server.address()
        server.close(() => resolve(port))
    })
})

const minutes = Number(process.env.CHECK_MINUTES || 25)
const out = process.env.CHECK_OUT
if (!out) throw new Error('CHECK_OUT does not name a folder. Start this check with run.sh.')
const scrubber = new Scrubber()
const lines = []
const say = line => {
    lines.push(scrubber.clean(line))
    console.log(lines.at(-1))
}
const steps = new Steps({ say, deadline: Date.now() + minutes * 60_000, annotate: process.env.GITHUB_ACTIONS === 'true' })
// Short, because the socket of adb has to fit in 107 bytes, and not in /tmp, which may be
// a tmpfs without extended attributes.
const folder = mkdtempSync(join(process.env.CHECK_FOLDER || process.env.HOME, '.fleet-check-'))
chmodSync(folder, 0o700)
const abi = process.arch === 'arm64' ? 'arm64-v8a' : 'x86_64'
const own = part === 'system'
const fleet = new Fleet({
    folder, scrubber, sdk: process.env.ANDROID_HOME, dex: needFile('CHECK_DEX'),
    programs: { hub: needFile('CHECK_HUB'), fleet: needFile('CHECK_FLEET') },
    testNames: process.env.CHECK_TEST_NAMES === '1',
    ...own && { account: 'tether-fleet', hubAccount: 'tether-hub' },
})
// Each failure keeps the logs of its moment.
const run = steps.run.bind(steps)
steps.run = (id, title, options, work) => run(id, title, { onFailure: () => collect(fleet, `failed-${id}`), ...options }, work)

const stop = signal => {
    say(`Stopped by ${signal}.`)
    steps.deadline = 0
}
for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => stop(signal))
try {
    await parts[part](fleet, steps, {
        slots: Number(process.env.CHECK_SLOTS || 2), abi, port: LINUX ? 48640 : await freePort(),
        apk: needFile('CHECK_APK'), foreignApk: needFile('CHECK_FOREIGN_APK'),
        // An x86_64 image may translate arm64 code, and none of API 35 runs 32-bit ARM code.
        foreignAbi: 'armeabi-v7a', liveTest: process.env.CHECK_LIVE_TEST,
    })
} catch (error) {
    await steps.run('check', 'the check itself runs to its end', {}, () => { throw error })
}
await collect(fleet, 'end').catch(error => say(`Collecting the logs failed: ${error.message}`))
await fleet.cleanUp?.().catch(error => say(`Cleaning up failed: ${error.message}`))
say('note  reboot: a real restart of the machine is not covered here')
const count = state => steps.results.filter(result => result.state === state).length
say(`${steps.failed ? 'FAILED' : 'PASSED'} ${part}: ${count('ok')} ok, ${count('FAIL')} failed, ${count('skip')} skipped`)
writeFileSync(join(fleet.logs, 'steps.log'), lines.join('\n') + '\n')
publish(fleet.logs, join(out, part), scrubber)
steps.writeSummary(process.env.GITHUB_STEP_SUMMARY, `Fleet Linux worker, part ${part}`, text => scrubber.clean(text))
rmSync(folder, { recursive: true, force: true })
process.exit(steps.failed ? 1 : 0)
