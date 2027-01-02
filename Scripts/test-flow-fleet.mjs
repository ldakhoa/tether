import assert from 'node:assert/strict'
import { liveTitle } from './fixtures/live-report.mjs'
import { drill, sustainedSeconds } from './fixtures/fleet-sustained.mjs'
import { exerciseAndRelease, frameRefusal, measureTaps } from './fixtures/fleet-input/session.mjs'
import { iosPreparationBudget, prepare, probe } from './fixtures/fleet-input/timing.mjs'
import { listening as waitForHub, processClosed } from './fixtures/fleet-listening.mjs'
import { launchAndroidHost } from './fixtures/android-announcement.mjs'
import { launchSimulatorHost } from './fixtures/fleet-simulator.mjs'
import {
    assertBootInventory,
    assertFreshAndroidBoot,
    assertHeldBrowserSession,
    bootMarkerPresent,
    observeBootMarker,
    bootStageCount,
    cleanupFleetDirectory,
    confirmBootInterrupted,
    confirmNativeShutdown,
    fleetDeviceSessionId,
    interruptShutdown,
    resolvePinnedBootTarget,
    verifyQuarantine,
    waitForNativeBoot,
} from './fixtures/fleet-shutdown.mjs'
import { assertShutdownComplete, readMcpReply, checkedMcpText, suiteExit } from './fixtures/fleet-diagnostics.mjs'
import { admissionSample, inventorySample, ownershipSample, wireSample, proofStages, leaseEndings, lastWorkerCheck, simulatorBootStages, suiteDiagnostics } from './fixtures/fleet-diagnostics.mjs'
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { createHash, randomBytes, randomUUID } from 'node:crypto'
import { once } from 'node:events'
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, renameSync, rmdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import test, { describe } from 'node:test'
import { setTimeout as delay } from 'node:timers/promises'

async function until(description, check, attempts = 120) {
    for (let attempt = 0; attempt < attempts; attempt++) {
        const result = await check()
        if (result) return result
        await delay(100)
    }
    throw new Error(`Timed out waiting for ${description}`)
}

// Check literal test tokens after collecting complete streams, including
// credentials split over multiple writes. Never echo the matching content.
function checkedText(tokens, source, text) {
    for (const token of tokens) {
        if (text.includes(token)) throw new Error('Fleet credential in ' + source)
    }
    return text
}

test('credential check rejects a token split across writes without printing it', () => {
    const token = randomBytes(24).toString('hex')
    const parts = ['prefix ' + token.slice(0, 12), token.slice(12) + ' suffix']
    assert.throws(() => checkedText([token], 'test stream', parts.join('')),
        { message: 'Fleet credential in test stream' })
    assert.equal(checkedText([token], 'test stream', 'safe'), 'safe')
})

async function fleet(context, { android = false, mixed = false, recovery = false, dashboardOnly = false, dedicated = false, cap = 2, leaseLimit, demoState, videoSettings = {}, liveName, deviceSet, preboot, privateIOS = false, suite = false, demoInstall = false, disposableDemo = false } = {}) {
    if (demoInstall) assert.ok(!liveName && !deviceSet && !privateIOS && !suite, 'install approval fixture is demo only')
    if (disposableDemo) assert.ok(demoInstall && leaseLimit && !android, 'only the isolated iPad fixture can opt in')
    const started = Date.now()
    function progress(stage) {
        if (liveName) context.diagnostic(`${stage} after ${Date.now() - started} ms`)
    }
    // A newly booted simulator competes with setup and password hashing on hosted Macs.
    // Bound each request and name the phase without logging credentials or device names.
    async function request(stage, url, options) {
        try {
            return await fetch(url, { ...options, signal: AbortSignal.timeout(liveName ? 20_000 : 5000) })
        } catch (cause) {
            throw new Error(`Fleet ${stage} failed after ${Date.now() - started} ms`, { cause })
        }
    }
    const directory = mkdtempSync(join(tmpdir(), 'tf-'))
    const privateSet = privateIOS && join(realpathSync(directory), 'daemon', 'FleetDevices')
    const ios = privateIOS && await import('./fixtures/ios-session/private.mjs')
    const socket = join(directory, 'demo.sock')
    const worker = android && suite && process.env.TETHER_TEST_FLEET_WORKER === '1'
    const sharedHubLoss = process.env.TETHER_TEST_SHARED_HUB_LOSS === '1'
    const privateLoss = process.env.TETHER_TEST_PRIVATE_COMMAND_LOSS === '1'
    if (privateLoss) assert.ok(privateIOS && suite && !android, 'private interruption requires ios-private-suite')
    const commandLoss = process.env.TETHER_TEST_SHARED_COMMAND_LOSS === '1'
    const longIdle = process.env.TETHER_TEST_AVD_LONG_IDLE === '1'
    const idleExit = longIdle || process.env.TETHER_TEST_AVD_IDLE_EXIT === '1'
    if (idleExit) assert.ok(android && commandLoss, 'idle exit requires Android command loss')
    const sharedBootLoss = process.env.TETHER_TEST_SHARED_BOOT_LOSS === '1'
    const mcpBootLoss = process.env.TETHER_TEST_MCP_BOOT_LOSS === '1'
    const localBootLoss = process.env.TETHER_TEST_LOCAL_BOOT_LOSS === '1'
    const browserBootLoss = process.env.TETHER_TEST_BROWSER_BOOT_LOSS === '1'
    const interruptions = [commandLoss, sharedBootLoss, sharedHubLoss, localBootLoss, mcpBootLoss, browserBootLoss].filter(Boolean)
    if (interruptions.length) {
        assert.equal(interruptions.length, 1, 'run each interruption separately')
        assert.ok(liveName && !worker && suite && !privateIOS, 'interruption requires a shared cold suite')
        if (browserBootLoss || localBootLoss || mcpBootLoss) assert.ok(!dedicated, 'queued boots require a shared Mac')
        assert.notEqual(process.env.TETHER_TEST_SUITE_TIMEOUT, '1', 'run interruption and timeout checks separately')
    }
    const shutdownLoss = process.env.TETHER_TEST_SHUTDOWN_LOSS === '1'
    const shutdownHubLoss = process.env.TETHER_TEST_SHUTDOWN_HUB_LOSS === '1'
    if (shutdownHubLoss) assert.ok(!shutdownLoss, 'interrupt the hub and Mac separately')
    if (shutdownLoss || shutdownHubLoss) assert.equal(process.env.TETHER_TEST_SUITE_TIMEOUT, '1', 'require a second job after recovery')
    const shutdownRace = shutdownLoss || shutdownHubLoss || process.env.TETHER_TEST_SHUTDOWN_RACE === '1'
    if (commandLoss || privateLoss) {
        assert.ok(!shutdownRace && process.env.TETHER_TEST_SUITE_VIDEO !== '1')
    }
    if (sharedHubLoss) {
        assert.ok(!shutdownRace, 'run hub loss separately from shutdown contention')
        for (const key of ['TETHER_TEST_SUITE_VIDEO', 'TETHER_TEST_IOS_LOGIN']) {
            assert.notEqual(process.env[key], '1', 'hub loss needs an unmodified second suite')
        }
    }
    if (shutdownRace) assert.ok(liveName && !worker && suite, 'shutdown contention requires a shared cold suite')
    if (privateIOS) {
        assert.ok(liveName && suite && !android && !deviceSet && !sharedBootLoss && !shutdownRace)
        assert.match(process.env.FLOW_IOS, /^\d{2}-\d+$/)
        assert.notEqual(process.env.TETHER_TEST_SUITE_TIMEOUT, '1')
    }
    const suiteVideo = process.env.TETHER_TEST_SUITE_VIDEO === '1'
    if (suiteVideo) assert.ok(liveName && suite && !worker && !privateIOS, 'suite video requires a disposable shared test device')
    const swiftImport = privateIOS && process.env.TETHER_FRAME_MODE === 'import-suite'
    const iosLogin = (privateIOS && !swiftImport) || process.env.TETHER_TEST_IOS_LOGIN === '1'
    if (iosLogin) assert.ok(liveName && !android && suite, 'iOS login requires a live iOS suite')
    const loginProbe = process.env.TETHER_TEST_FLEET_LOGIN === '1'
    if (loginProbe) assert.ok(worker, 'login isolation requires a private Android worker')
    const privateAVDs = join(directory, 'daemon', 'FleetAVDs')
    const warm = worker && process.env.TETHER_TEST_FLEET_WARM === '1'
    const replenish = process.env.TETHER_TEST_FLEET_REPLENISH === '1'
    if (replenish) assert.ok(warm, 'replenishment needs a warm Android worker')
    const action = process.env.TETHER_TEST_FLEET_ACTION === '1'
    if (action) assert.ok(replenish, 'the action test requires a replenishing private Android worker')
    const workerPool = join(directory, 'worker-pool')
    const poolMarker = join(workerPool, '1', '.tether-occupied')
    const parallel = process.env.TETHER_TEST_TWO_WORKERS === '1'
    if (parallel) assert.ok(worker && !replenish, 'two workers require Android without replenishment')
    const pooled = replenish || parallel
    if (pooled) mkdirSync(join(workerPool, '1'), { recursive: true, mode: 0o700 })
    if (parallel) mkdirSync(join(workerPool, '16'), { mode: 0o700 })
    const storage = process.env.TETHER_TEST_WORKER_STORAGE === '1'
    if (storage) assert.ok(worker && !warm, 'storage test requires a cold Android worker')
    const retireLoss = process.env.TETHER_TEST_WORKER_RETIRE_LOSS === '1'
    if (retireLoss) assert.ok(warm && process.env.TETHER_TEST_WORKER_HOST_LOSS !== '1',
        'retirement loss requires a warm worker without another host crash')
    const hostLoss = retireLoss || process.env.TETHER_TEST_WORKER_HOST_LOSS === '1'
    if (hostLoss) assert.ok(worker && !replenish && !parallel && !storage, 'host loss requires one isolated worker')
    const offlineRetirement = process.env.TETHER_TEST_WORKER_HUB_LOSS === '1'
    if (offlineRetirement) assert.ok(warm && !replenish && !hostLoss, 'hub loss requires a single warm Android worker')
    const interruptedRuns = new Set()
    const deniedWriter = process.env.TETHER_TEST_WORKER_READ_ONLY === '1'
    const bootLoss = process.env.TETHER_TEST_WORKER_BOOT_LOSS === '1'
    const stopBoot = process.env.TETHER_TEST_WORKER_STOP_BOOT === '1'
    if (bootLoss || deniedWriter || stopBoot) assert.ok(worker && !warm && !hostLoss && !storage && !parallel,
        'admission tests require one cold Android worker')
    const workerExpiry = process.env.TETHER_TEST_WORKER_LEASE_EXPIRY === '1'
    if (workerExpiry) assert.ok(warm && !parallel && !replenish && !hostLoss && !offlineRetirement,
        'lease expiry requires a single warm Android worker without fault injection')
    if (worker) {
        assert.equal(process.env.TETHER_ISOLATED_TEST_DEVICES, '1')
        assert.equal(process.env.TETHER_SIM_HELD, '1')
        assert.notEqual(process.env.TETHER_TEST_SUITE_TIMEOUT, '1', 'a single-use worker cannot serve two jobs')
    }
    const videoRoot = suiteVideo && process.env.TETHER_TEST_VIDEO_TMPDIR
    const hubState = videoRoot ? mkdtempSync(join(realpathSync(videoRoot), 'tf-video-')) : join(directory, 'hub')
    const children = []
    let daemon
    let markerAdmitted = false
    let observedBootPid
    const tokens = new Set()
    context.after(async () => {
        for (const child of children.reverse()) {
            if (child.exitCode === null && child.signalCode === null) {
                child.kill('SIGTERM')
                const grace = privateIOS && child === daemon ? 150_000 : worker || privateIOS ? 60_000 : 2000
                await Promise.race([child.done, delay(grace, null, { ref: false })])
                if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL')
            }
            await child.done
        }
        if (worker && (existsSync(privateAVDs) || existsSync(join(directory, 'neighbor', 'FleetAVDs')))) {
            throw new Error('Unconfirmed emulator retirement. Inspect ' + directory)
        }
        if (privateIOS && existsSync(privateSet) && !ios.emptySet(privateSet)) {
            throw new Error('Unconfirmed simulator retirement. Inspect ' + directory)
        }
        let cleanupError
        try {
            cleanupFleetDirectory({
                directory,
                videoRoot,
                hubState,
                retainQuarantine: android && browserBootLoss && (markerAdmitted || Boolean(process.env.ANDROID_AVD_HOME)),
                requireQuarantine: markerAdmitted,
                avdHome: process.env.ANDROID_AVD_HOME,
                markerKey: liveName ? createHash('sha256').update(liveName).digest('hex') : undefined,
            })
        } catch (error) {
            cleanupError = error
        }
        for (const child of children) {
            if (child.output !== undefined) checkedText(tokens, 'process stdout', child.output)
            if (child.errors !== undefined) checkedText(tokens, 'process stderr', child.errors)
        }
        if (cleanupError) throw cleanupError
        if (children.some(child => child.processError)) throw new Error('Fleet test process error')
    })
    function start(binary, args, variables = {}) {
        const binaries = binary === 'tether-fleet' ? 'build/fleet/bin' : 'build/standalone/bin'
        const launch = () => spawn(resolve(binaries, binary), args, {
            cwd: directory,
            stdio: [args[0] === 'mcp' ? 'pipe' : 'ignore', 'pipe', 'pipe'],
            env: {
                HOME: directory, XDG_CONFIG_HOME: directory, XDG_STATE_HOME: directory,
                PATH: process.env.PATH, TETHER_MCP_SOCKET: socket, TETHER_MCP_NO_LAUNCH: '1', ...variables,
            },
        })
        // Recheck immediately before every browser drill daemon launch,
        // including after waiting for the build lock and after host loss.
        const liveHost = binary === 'tether-daemon' && liveName
        const child = liveHost && !android ? launchSimulatorHost(launch)
            : liveHost && browserBootLoss ? launchAndroidHost(launch, { expectedPid: observedBootPid })
            : launch()
        child.output = ''
        child.errors = ''
        child.stdout.on('data', data => { child.output += data })
        child.stderr.on('data', data => { child.errors += data })
        child.done = processClosed(child)
        children.push(child)
        return child
    }
    if (iosLogin) execFileSync('bash', ['Scripts/fixtures/ios-session/build.sh', directory], { timeout: 30000 })
    if (worker) {
        if (loginProbe) {
            execFileSync('bash', ['Scripts/fixtures/android-session/build.sh', join(directory, 'login.apk')],
                { timeout: 60000 })
        }
        execFileSync('python3', ['Packages/TetherAndroid/Scripts/make-test-apk.py', '--fleet',
            join(directory, 'isolation.apk')], { timeout: 15000 })
    }
    let publicOrigin
    const wire = process.env.TETHER_TEST_FLEET_WIRE === '1'
    if (wire) assert.ok(liveName && !suite && process.env.TETHER_TEST_FLEET_KEYBOARD === '1'
        && process.env.TETHER_TEST_FLEET_INPUT === '1', 'wire measurements require the interactive frame fixture')
    // Browser-only workspace checks use the standalone Linux or Mac hub.
    // The full suite continues through the CLI and the device daemon.
    const program = dashboardOnly
        ? resolve(process.env.CARGO_TARGET_DIR || 'Core/target', 'debug', 'tether-hub')
        : 'tether'
    const webRoot = join(directory, 'web')
    if (dashboardOnly) {
        // The hub supplies the dashboard shell. Only the unused device page
        // needs a placeholder index in the temporary web distribution.
        cpSync('Fleet/Web/dist', join(webRoot, 'dashboard'), { recursive: true })
        writeFileSync(join(webRoot, 'index.html'), '<!doctype html><title>No devices</title>')
    }
    const serve = (listen, env) => start(program, [
        ...(dashboardOnly ? ['serve', '--web-root', webRoot] : ['hub', 'serve']),
        '--listen', listen, '--state-dir', hubState,
        '--load-limit', 'off', '--agent-devices', String(cap),
        ...(publicOrigin ? ['--public-origin', publicOrigin, '--trusted-proxies', '127.0.0.1'] : []),
    ], { ...env, TETHER_TEST_PROOF_TIMING: '1', ...(wire && { TETHER_TEST_FLEET_WIRE: '1' }) })
    // A newly booted hosted simulator can delay the first process launch.
    // Bound readiness separately from the subsequent Watch frame deadline.
    const listening = hub => waitForHub(hub, liveName ? 90_000 : 12_000)
    let hub = serve('127.0.0.1:0')
    const address = await listening(hub)
    const origin = `http://${address}`
    progress('Hub listening')
    let cookie = ''
    async function read(path) {
        const response = await fetch(`${origin}/api/v1/${path}`, {
            headers: { cookie }, signal: AbortSignal.timeout(5000), redirect: 'error',
        })
        assert.ok(response.ok, `${path}: ${response.status}`)
        return response
    }
    async function account(body) {
        const endpoint = publicOrigin ?? origin
        const response = await request(`account ${body.action}`, `${endpoint}/api/account`, {
            method: 'POST', headers: { origin: endpoint, cookie, 'content-type': 'application/json' },
            body: JSON.stringify(body), redirect: 'error',
        })
        assert.ok(response.ok, `account setup: ${response.status}`)
        const header = response.headers.get('set-cookie')
        if (publicOrigin && body.action === 'sign_in') {
            const flags = header?.toLowerCase().split(';').slice(1).map(flag => flag.trim()) ?? []
            assert.ok(['secure', 'httponly', 'path=/'].every(flag => flags.includes(flag)))
            assert.ok(!flags.some(flag => flag.startsWith('domain=')))
        }
        cookie = header?.split(';')[0] ?? cookie
        const result = await response.json()
        if (body.action === 'token') {
            assert.ok(typeof result.token === 'string' && result.token.length > 0)
            tokens.add(result.token)
        }
        return result
    }
    async function qaAccess() {
        const email = 'tester@example.com'
        const password = randomBytes(24).toString('hex')
        const invitation = await account({ action: 'invite', email, role: 'qa' })
        const issue = async first => {
            const admin = cookie
            cookie = ''
            try {
                await account(first
                    ? { action: 'accept', secret: invitation.link.split('#')[1], name: 'Tester', password }
                    : { action: 'sign_in', email, password })
                const response = await request('tester profile', origin + '/api/account', { headers: { cookie } })
                assert.ok(response.ok)
                const { profile } = await response.json()
                assert.equal(profile.role, 'qa')
                const credential = await account({ action: 'token', name: 'QA control', host: false, write: false, devices: true })
                return { id: profile.id, credential }
            } finally {
                cookie = admin
            }
        }
        const { id, credential } = await issue(true)
        const role = role => account({ action: 'role', id, role })
        const denied = async () => {
            const response = await request('old QA credential', origin + '/api/v1/devices', {
                headers: { authorization: 'Bearer ' + credential.token }, redirect: 'error',
            })
            await response.body?.cancel()
            assert.equal(response.status, 403)
        }
        const login = page => page.login(origin, { action: 'sign_in', email, password })
        return { credential, role, denied, login, replace: async () => (await issue(false)).credential }
    }
    async function switchToQA() {
        // Keep the QA cookie for subsequent report tokens. The hub only
        // links a Watch when control and reporting belong to one member.
        const invitation = await account({ action: 'invite', role: 'qa', email: 'qa@example.com' })
        cookie = ''
        await account({ action: 'accept', secret: invitation.link.split('#')[1], name: 'QA', password: randomBytes(24).toString('hex') })
        assert.ok(cookie)
        control = await account({ action: 'token', name: 'QA control', host: false, write: false, devices: true })
    }
    async function tokenID(name) {
        const response = await request('account settings', origin + '/api/account', { headers: { cookie } })
        assert.ok(response.ok)
        const token = (await response.json()).tokens.find(item => item.name === name)
        assert.ok(token?.id)
        return token.id
    }
    const adminPassword = randomBytes(24).toString('hex')
    await account({ action: 'setup', name: 'Admin', email: 'admin@example.com', password: adminPassword })
    if (dashboardOnly) return { origin, account, archive, qaAccess }
    const host = await account({ action: 'token', name: 'Demo', host: true, write: false })
    let control = await account({ action: 'token', name: 'Control', host: false, write: false, devices: true })
    const adminControl = control
    if (recovery) {
        const { rehearse } = await import('./fixtures/fleet-restore.mjs')
        return rehearse({
            directory, hub, address, origin, serve, listening, request, read, account, control, tokenID,
            credentials: [host.token, control.token, cookie.slice(cookie.indexOf('=') + 1)],
            settings: async () => {
                const response = await request('account settings', origin + '/api/account', { headers: { cookie } })
                assert.ok(response.ok)
                return response.json()
            },
            login: async () => {
                cookie = ''
                await account({ action: 'sign_in', email: 'admin@example.com', password: adminPassword })
            },
            upload: uploadFixture,
        })
    }
    if (leaseLimit !== undefined) {
        assert.ok(!suite && !dedicated)
        const mac = await tokenID('Demo')
        const token = await tokenID('Control')
        hub.kill('SIGINT')
        await hub.done
        assert.equal(hub.exitCode, 0)
        writeFileSync(join(hubState, 'device-pools.json'), JSON.stringify([{
            mac, mode: 'shared', tokens: [token], max_lease_seconds: leaseLimit,
            ...(disposableDemo ? { profiles: [{
                session_id: fleetDeviceSessionId('demo', 'FAKE-IPAD'), model: 'iPad (A16)',
                os_version: '26.3', traits: 'form=tablet', disposable_qa: true,
            }] } : {}),
        }]), { flag: 'wx' })
        hub = serve(address, { TETHER_HUB_REQUIRE_DEVICE_POOLS: '1' })
        assert.equal(await listening(hub), address)
    }
    if (process.env.TETHER_TEST_FLEET_HTTPS === '1' && liveName) {
        assert.ok(!suite, 'HTTPS test requires a frame run')
        const invitation = await account({ action: 'invite', role: 'qa', email: 'qa@example.com' })
        const { proxy } = await import('./fixtures/fleet-https.mjs')
        const tls = await proxy(context, directory, address, children)
        publicOrigin = tls.origin
        hub.kill('SIGINT')
        await hub.done
        assert.equal(hub.exitCode, 0)
        hub = serve(address)
        assert.equal(await listening(hub), address)
        cookie = ''
        const password = randomBytes(24).toString('hex')
        await account({ action: 'accept', secret: invitation.link.split('#')[1], name: 'QA', password })
        cookie = ''
        await account({ action: 'sign_in', email: 'qa@example.com', password })
        assert.ok(cookie.startsWith('__Host-tether-hub='))
        await tls.rotate()
        progress('Verified replacement certificate on a fresh TLS connection')
        control = await account({ action: 'token', name: 'QA device', host: false, write: false, devices: true })
        // Check the Watch authorization gates before the timed claim.
        const watch = publicOrigin + '/api/watch/' + randomUUID()
        for (const [headers, status] of [
            [{ origin: publicOrigin }, 401],
            [{ origin: 'https://other.invalid', cookie }, 403],
        ]) {
            const denied = await request('watch authorization', watch, { headers, redirect: 'error' })
            await denied.body?.cancel()
            assert.equal(denied.status, status)
        }
        progress('Second account signed in over HTTPS and Watch access checks passed')
    }
    progress('Test credentials issued')
    if (preboot) {
        preboot()
        progress('Verified frame simulator boot')
    }
    const deviceEnv = liveName ? Object.fromEntries(['ANDROID_HOME', 'ANDROID_SDK_ROOT', 'ANDROID_AVD_HOME', 'TMPDIR']
        .filter(key => process.env[key]).map(key => [key, process.env[key]])) : {}
    // The SDK, local adb server and daemon need the same Android user and
    // console identity. Keep the AVD, Fleet state, sockets and reports isolated.
    if (liveName && android) {
        for (const key of ['HOME', 'ANDROID_USER_HOME', 'ANDROID_SDK_HOME']) {
            if (process.env[key]) deviceEnv[key] = process.env[key]
        }
    }
    if (deviceSet || privateIOS) {
        // CoreSimulator and the native suite must use the same Xcode and
        // device set as the simctl that created this isolated test device.
        for (const key of ['HOME', 'USER', 'LOGNAME']) {
            if (process.env[key]) deviceEnv[key] = process.env[key]
        }
        deviceEnv.DEVELOPER_DIR = process.env.DEVELOPER_DIR
            || execFileSync('/usr/bin/xcode-select', ['-p'], { encoding: 'utf8' }).trim()
    }
    let daemonOrigin = origin
    if (process.env.TETHER_TEST_LINK_DELAY_MS !== undefined) {
        assert.ok(liveName && !suite && process.env.TETHER_TEST_FLEET_INPUT === '1')
        const { delayedHub } = await import('./fixtures/fleet-delay.mjs')
        daemonOrigin = await delayedHub(context, address, Number(process.env.TETHER_TEST_LINK_DELAY_MS))
    }
    const probeCredentials = commandLoss && android ? {
        TETHER_AUTH_TOKEN: 'test-auth-sentinel',
        TETHER_HUB_API_TOKEN: 'test-control-sentinel',
        TETHER_HUB_RUN_TOKEN: 'test-writer-sentinel',
    } : {}
    const startDaemon = (credential = host, state = demoState ?? 'daemon', endpoint = socket) => start('tether-daemon', [
        ...(deviceSet ? ['--device-set', deviceSet] : []), ...(liveName ? ['--json'] : []),
        ...(liveName ? [] : ['--demo']), '--no-real-devices', '--no-device-sound', '--detached', '--web-port', '0',
        '--allow-display-sleep', '--hub', daemonOrigin, '--state-dir', state, '--socket', endpoint,
        '--fleet-agent-access', ...(dedicated || worker || privateIOS || idleExit ? ['--fleet-agents-only'] : []),
        ...(idleExit ? ['--fleet-avd-idle-exit'] : []),
        ...(privateIOS ? ['--fleet-worker-idle', '5m', '--fleet-simulator',
            'com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-' + process.env.FLOW_IOS] : []),
        ...(warm ? ['--fleet-worker-warm'] : []),
        ...(replenish ? ['--fleet-worker-limit', '3'] : []),
        ...(action || demoInstall || swiftImport ? ['--allow', 'install_app'] : []),
        ...(pooled ? ['--fleet-worker-pool', workerPool] : []),
        ...(worker ? ['--fleet-worker-idle', '10s', '--fleet-emulator', `phone@system-images/android-${process.env.FLOW_ANDROID_API || '35'}/google_apis/arm64-v8a/`] : []), ...(liveName ? [] : ['--allow', 'boot_device']), ...(android ? ['--android-only'] : []),
        ...(mixed ? ['--boot-avd', 'FAKE-PIXEL'] : []),
    ], { ...probeCredentials, TETHER_TEST_PROOF_TIMING: '1', TETHER_HUB_TOKEN: credential.token, ...deviceEnv, ...videoSettings })
    daemon = startDaemon()
    async function watchFrame(link, sample, duringWatch, receive) {
        const url = new URL(link)
        assert.equal(url.origin, publicOrigin ?? origin)
        assert.equal(url.pathname, '/watch')
        assert.match(url.hash, /^#[a-f0-9-]{36}$/)
        const viewer = url.origin
        const socket = new WebSocket(`${viewer.replace(/^http/, 'ws')}/api/watch/${url.hash.slice(1)}`,
            { headers: { origin: viewer, cookie } })
        socket.binaryType = 'arraybuffer'
        let frame
        let frames = 0
        socket.onmessage = event => {
            if (!(event.data instanceof ArrayBuffer)) return
            frames++
            if (sample) sample.maxPngBytes = Math.max(sample.maxPngBytes ?? 0, event.data.byteLength)
            if (!frame && sample) sample.received = performance.now()
            receive?.(event.data)
            if (frame) return
            frame = Buffer.from(event.data)
        }
        try {
            await until('a live watch frame', () => {
                assert.notEqual(socket.readyState, WebSocket.CLOSED, 'watch closed before its first frame')
                return frame
            })
            assert.ok(frame.length <= 1024 * 1024)
            assert.equal(frame.toString('hex', 0, 8), '89504e470d0a1a0a')
            assert.equal(frame.toString('ascii', 12, 16), 'IHDR')
            assert.ok(frame.readUInt32BE(16) > 0 && frame.readUInt32BE(20) > 0)
            assert.equal(frame.subarray(-12).toString('hex'), '0000000049454e44ae426082')
            if (sample) {
                sample.width = frame.readUInt32BE(16)
                sample.height = frame.readUInt32BE(20)
            }
            if (duringWatch) {
                const before = frames
                await duringWatch(() => assert.equal(socket.readyState, WebSocket.OPEN))
                sample.additionalFrames = frames - before
                // watch_frame suppresses unchanged images. An open socket
                // without new PNGs measures a quiet viewer, not motion FPS.
            }
            return Math.max(frame.readUInt32BE(16), frame.readUInt32BE(20))
        } finally {
            socket.close()
        }
    }
    async function devices() {
        assert.equal(daemon.signalCode, null, 'device host terminated by signal')
        assert.equal(daemon.exitCode, null, 'device host exited')
        return inventoryRows()
    }
    async function inventoryRows() {
        const response = await request('device inventory', `${publicOrigin ?? origin}/api/v1/devices`, {
            headers: { authorization: `Bearer ${control.token}` },
            redirect: 'error',
        })
        assert.ok(response.ok, `listing: ${response.status}`)
        return JSON.parse(checkedText(tokens, 'inventory', await response.text())).items
    }
    function verifyWorkerEvents(terminal) {
        const events = daemon.output.trim().split('\n').map(line => JSON.parse(line))
        const ids = kind => events.filter(row => row.event === kind).map(row => row.worker_generation)
        const generations = ids('provisioned')
        assert.ok(generations.length)
        if (pooled) {
            assert.deepEqual(ids('pool_reserved'), generations)
            for (const row of events.filter(row => row.worker_generation)) assert.equal(row.pool_slot, '1')
            assert.equal(existsSync(poolMarker), terminal !== 'retired')
            if (terminal === 'retired') assert.deepEqual(readdirSync(dirname(poolMarker)), [], 'unexpected pool residue')
        }
        for (const id of generations) assert.match(id, /^[a-f0-9-]{36}$/i)
        assert.equal(new Set(generations).size, generations.length)
        assert.deepEqual(ids(terminal), generations)
        assert.deepEqual(events.filter(row => ['provisioned', terminal].includes(row.event)).map(row => row.event),
            generations.flatMap(() => ['provisioned', terminal]))
        assert.deepEqual(ids(terminal === 'retired' ? 'cleanup_unconfirmed' : 'retired'), [])
        // SIGTERM during preboot can retire a generation before it warms.
        if (ids('warmed').length) assert.deepEqual(ids('warmed'), generations)
    }
    async function confirmLocalRetirement() {
        await until('worker retirement', () => daemon.exitCode !== null || daemon.signalCode !== null,
            privateIOS ? 1500 : 900)
        await daemon.done
        assert.equal(daemon.signalCode, null, 'worker terminated by signal during retirement')
        if (daemon.exitCode !== 0) {
            const reason = ['Unconfirmed cleanup', 'still in use', 'Another emulator', 'Another process',
                'cannot be removed', 'Fleet emulator to exit'].find(hint => (daemon.output + daemon.errors).includes(hint))
            assert.fail('Worker retirement failed: ' + (reason ?? 'unknown reason'))
        }
        verifyWorkerEvents('retired')
        assert.ok(!existsSync(privateAVDs))
    }
    async function confirmRetirement() {
        await confirmLocalRetirement()
        await until('single-use device removed', async () => (await inventoryRows()).length === 0)
    }
    async function liveTarget(generation = 1) {
        const expected = suite && !warm ? 'shutdown' : 'booted'
        let previous
        const target = await until(`${expected} test device`, async () => {
            const inventory = await devices()
            const matches = inventory.filter(device => (worker || privateIOS ? /^Fleet-CI-[a-f0-9-]{36}$/i.test(device.name) : device.name === liveName)
                && device.kind === (android ? 'emulator' : 'simulator'))
            assert.ok(matches.length <= 1, 'duplicate test device')
            const events = new Set()
            for (const line of daemon.output.split('\n').slice(0, -1)) {
                let record
                try { record = JSON.parse(line) } catch { continue }
                const { event, count, backend, message } = record
                if (event === 'simulator_inventory' && /^\d+$/.test(count)) events.add('simulators=' + count)
                if (event === 'backend_unavailable' && backend === 'Simulators') {
                    // Never print raw framework errors, filesystem paths or identifiers in CI.
                    const reason = ['Xcode is not installed', 'SimulatorKit is missing', 'components are not installed', 'Could not load SimulatorKit',
                        'Could not load CoreSimulator', 'device set', 'CoreSimulator could not be loaded']
                        .find(hint => message?.includes(hint))
                    events.add('unavailable=' + (reason ?? 'unknown'))
                }
                if (/^(started|error|hub_(connecting|connected|reconnecting|refused|failed))$/.test(event)) events.add(event)
            }
            const status = `Host ${[...events].join(',') || 'starting'}, ${inventory.length} devices, ${matches.length} matches`
            if (previous !== status) {
                progress(status)
                if (!matches.length && events.has('hub_connected')) {
                    const response = await request('host snapshot', (publicOrigin ?? origin) + '/api/fleet', { headers: { cookie }, redirect: 'error' })
                    assert.ok(response.ok)
                    const { hosts } = await response.json()
                    progress('Connected hosts ' + hosts.filter(host => host.connected).length +
                        ', agent-enabled ' + hosts.filter(host => host.device_agent).length +
                        ', visible devices ' + hosts.reduce((sum, host) => sum + host.devices.length, 0))
                }
            }
            previous = status
            if (matches[0]?.state === expected && !matches[0].busy) return matches[0]
        }, 1200)
        // The provider reports these before a claim, including for a stopped
        // worker. Never probe a guest just to populate discovery.
        for (const name of ['ui_tree', 'apps', 'logs', android ? 'rotation' : 'app_data']) {
            assert.ok(target.capabilities.includes(name), 'provider omitted ' + name)
        }
        assert.ok(!target.capabilities.includes(android ? 'app_data' : 'emulator_events'))
        if (pooled) assert.ok(existsSync(poolMarker), 'ready worker lacks a pool reservation')
        if (!worker && !privateIOS) assert.equal(target.workerImage, undefined)
        if (worker || privateIOS) {
            const image = worker
                ? `android-${process.env.FLOW_ANDROID_API || '35'}.google_apis.arm64-v8a`
                : 'com.apple.CoreSimulator.SimRuntime.iOS-' + process.env.FLOW_IOS
            assert.equal(target.workerImage, image)
            assert.equal((await devices()).length, 1)
            if (warm) {
                const times = daemon.output.split('\n').filter(line => line.includes('"warmed"')).map(line => JSON.parse(line).boot_ms)
                assert.equal(times.length, generation)
                assert.match(times.at(-1), /^\d+$/)
                progress('Private worker boot ms ' + times.at(-1))
            }
            assert.ok(target.capabilities.includes('single_use'))
            assert.ok(target.capabilities.includes('agents_only'))
            assert.ok(target.revision)
            assert.ok(!existsSync(socket))
            if (privateIOS) {
                const execute = ios.privateCommands(privateSet, directory)
                const listing = JSON.parse(execute('xcrun', ['simctl', 'list', 'devices', '-j'], { timeout: 30000 }))
                target.udid = ios.privateTarget(privateSet, target.name, listing, 'Shutdown').udid
            } else assert.ok(existsSync(join(privateAVDs, target.name + '.ini')))
        }
        progress('Test device ready')
        return target
    }
    if (liveName) {
        if (worker) {
            if (replenish) {
                await until('private worker creation', () => /"event"\s*:\s*"provisioned"/.test(daemon.output), 600)
                await delay(1000)
                assert.doesNotMatch(daemon.output, /"event"\s*:\s*"warmed"/)
                assert.ok(daemon.kill('SIGTERM'))
                await confirmRetirement()
                assert.doesNotMatch(daemon.output, /"event"\s*:\s*"(warmed|started|replenishing)"/)
                progress('Termination before admission retired the private worker')
                daemon = startDaemon()
            }
            let verifyReplacement
            if (hostLoss) {
                const { crashWorker } = await import('./fixtures/fleet-host-loss.mjs')
                verifyReplacement = await crashWorker({
                    daemon, target: await liveTarget(), directory, captureAgent, devices, inventoryRows, start,
                    assertWatchEnded, startDaemon, until, warm, retireLoss, watchFrame, progress,
                })
                daemon = startDaemon()
            }
            // Leave one worker unclaimed. The next two must survive the
            // same idle deadline once a suite has taken the lease.
            const idle = await liveTarget()
            if (verifyReplacement) {
                await verifyReplacement(idle)
                progress('Host loss retired Watch, blocked restart and fenced stale claims')
            }
            await confirmRetirement()
            assert.match(daemon.output, /"event"\s*:\s*"waiting"/)
            assert.doesNotMatch(daemon.output, /"event"\s*:\s*"replenishing"/)
            progress('Unclaimed worker retired')
            if (hostLoss && !warm) {
                daemon = startDaemon()
                const stopped = await liveTarget()
                assert.equal(stopped.state, 'shutdown')
                assert.match(stopped.name, /^Fleet-CI-[a-f0-9-]{36}$/i)
                const sentinel = join(privateAVDs, 'unexpected-' + randomUUID())
                writeFileSync(sentinel, 'fixture', { flag: 'wx' })
                assert.ok(daemon.kill('SIGTERM'))
                await until('retirement refused', () => daemon.exitCode !== null)
                await daemon.done
                assert.equal(daemon.exitCode, 1)
                verifyWorkerEvents('cleanup_unconfirmed')
                assert.equal(readFileSync(sentinel, 'utf8'), 'fixture')
                await until('unconfirmed worker offline', async () => (await inventoryRows()).length === 0)
                // Only this fixture's stopped, never-claimed worker, after process exit.
                renameSync(privateAVDs, join(directory, 'quarantined-' + stopped.name))
                progress('Unconfirmed retirement reported without deleting changed storage')
            }
            if (parallel) {
                const { checkRoom, parallelWorkers } = await import('./fixtures/fleet-workers.mjs')
                await checkRoom(directory, warm, progress)
                daemon = startDaemon()
                const left = await liveTarget()
                await parallelWorkers({ directory, workerPool, warm, account, startDaemon, captureAgent, left, devices: inventoryRows,
                    hub, daemon, until, watchFrame, confirmLocalRetirement, progress })
            }
            if (storage) {
                const { withWorkerVolume } = await import('./fixtures/fleet-storage.mjs')
                await withWorkerVolume(async (state, pressure) => {
                    daemon = startDaemon(host, state)
                    const row = await until('cold storage worker', async () =>
                        (await devices()).find(device => device.capabilities.includes('single_use')))
                    assert.equal(row.state, 'shutdown')
                    assert.ok(existsSync(join(state, 'FleetAVDs', row.name + '.ini')))
                    const { agent, call } = await captureAgent()
                    const claim = failure => call(row.sessionId, 'connect_device', { revision: row.revision }, failure)
                    // Healthy volume, but private storage changed since
                    // discovery. Only the harness removes its own sentinel.
                    const sentinel = join(state, 'FleetAVDs', 'unexpected-' + randomUUID())
                    writeFileSync(sentinel, 'fixture', { flag: 'wx' })
                    try {
                        assert.match(await claim(true), /could not confirm this worker is ready/)
                        assert.equal(readFileSync(sentinel, 'utf8'), 'fixture')
                    } finally {
                        rmSync(sentinel)
                    }
                    assert.ok((await devices()).some(device => device.sessionId === row.sessionId
                        && device.revision === row.revision && !device.busy))
                    progress('Changed private AVD home refused at grant without consuming the lease')
                    const { before, low } = await pressure(async () => {
                        assert.match(await claim(true), /free disk space and memory/)
                    })
                    assert.equal((await claim(false)).sessionId, row.sessionId)
                    await call(row.sessionId, 'disconnect_device')
                    agent.stdin.end()
                    await confirmRetirement()
                    progress(`Storage refusal and recovery verified at ${before} and ${low} MiB`)
                })
            }
            if (deniedWriter) {
                daemon = startDaemon()
                await interruptBoot(await liveTarget(), 'read-only')
            }
            if (stopBoot) {
                daemon = startDaemon()
                await interruptBoot(await liveTarget(), 'stop')
            }
            if (bootLoss) {
                for (const fault of ['cancel', 'restart']) {
                    daemon = startDaemon()
                    await interruptBoot(await liveTarget(), fault)
                }
            }
            if (offlineRetirement) {
                daemon = startDaemon()
                const interrupted = await liveTarget()
                const { agent, call } = await captureAgent()
                const original = await call(interrupted.sessionId, 'connect_device', { revision: interrupted.revision })
                assert.ok(await watchFrame(original.watchUrl))
                await crashHub()
                // Keep the hub offline until the Mac independently confirms disposal.
                await confirmLocalRetirement()
                await restartHub()
                assert.deepEqual(await inventoryRows(), [])
                await assertWatchEnded(original.watchUrl)
                await call(interrupted.sessionId, 'query_ui_tree', {}, true)
                agent.stdin.end()
                progress('Private worker retired while the hub was offline')
                daemon = startDaemon()
                await interruptRetirement(await liveTarget())
            }
            if (process.env.TETHER_TEST_WORKER_DRAIN === '1') {
                assert.ok(replenish, 'maintenance requires a replenishing pooled worker')
                const pool = async (action, draining, occupied) => {
                    const cli = start('tether-fleet', ['pool', action, workerPool, '--json'])
                    await cli.done
                    assert.equal(cli.exitCode, 0)
                    assert.deepEqual(JSON.parse(cli.output), { draining, occupied, slots: 1 })
                }
                daemon = startDaemon()
                const current = await liveTarget()
                const { agent, call } = await captureAgent({ pulseScreenshots: true })
                const lease = await call(current.sessionId, 'connect_device', { revision: current.revision })
                await pool('drain', true, [1])
                assert.ok(await watchFrame(lease.watchUrl))
                assert.ok(await call(current.sessionId, 'screenshot'))
                // A newly booted launcher can still be animating. Only repeat
                // this read, and only for an explicit device operation failure.
                await until('first settled worker UI tree', async () => {
                    try {
                        return await call(current.sessionId, 'query_ui_tree')
                    } catch (error) {
                        if (!error.message.startsWith('query_ui_tree reported device operation failed after ')) throw error
                        progress('Worker UI tree unavailable during startup')
                        await delay(1500)
                        return false
                    }
                }, 7)
                await call(current.sessionId, 'disconnect_device')
                agent.stdin.end()
                await confirmRetirement()
                await assertWatchEnded(lease.watchUrl)
                assert.doesNotMatch(daemon.output, /"event"\s*:\s*"replenishing"/)
                assert.match(daemon.output, /"event"\s*:\s*"worker_drained"/)
                await pool('status', true, [])
                daemon = startDaemon()
                await until('drained worker startup', () => daemon.exitCode !== null)
                await daemon.done
                assert.equal(daemon.exitCode, 0)
                assert.match(daemon.output, /"event"\s*:\s*"worker_drained"/)
                assert.doesNotMatch(daemon.output, /"event"\s*:\s*"(pool_reserved|provisioned|warmed|started)"/)
                assert.ok(!existsSync(privateAVDs))
                await pool('resume', false, [])
                progress('Active worker finished under drain, stale Watch ended and no fresh guest started')
            }
            if (replenish) {
                daemon = startDaemon()
                const interrupted = await liveTarget()
                const { agent, call } = await captureAgent()
                await call(interrupted.sessionId, 'connect_device', { revision: interrupted.revision })
                await until('active lease before shutdown', async () => (await devices()).some(device =>
                    device.sessionId === interrupted.sessionId && device.busy))
                assert.ok(daemon.kill('SIGTERM'))
                await confirmRetirement()
                assert.doesNotMatch(daemon.output, /"event"\s*:\s*"replenishing"/)
                agent.stdin.end()
                progress('Termination during an active lease stopped replenishment')
            }
            daemon = startDaemon()
        }
        const target = await liveTarget()
        if (worker || privateIOS) {
            const { sessionId, revision, workerImage } = target
            const require = 'image=' + workerImage
            const image = start('tether-fleet', ['devices', 'explain', '--hub', origin, '--json',
                '--session', sessionId, '--revision', revision, '--require', require],
            { TETHER_HUB_API_TOKEN: control.token })
            await image.done
            assert.equal(image.exitCode, 0)
            const report = JSON.parse(checkedText(tokens, 'image', image.output))
            assert.deepEqual(report.items[0].requirements.image, { actual: workerImage, source: 'connector' })
            const { call, agent } = await captureAgent({ uploadBuild: false })
            try {
                const match = await call(sessionId, 'explain_devices', { revision, require })
                assert.deepEqual(match.items[0].requirements, report.items[0].requirements)
                const mismatch = await call(sessionId, 'explain_devices', { revision, require: 'image=other' })
                assert.equal(mismatch.status, 'incompatible')
                assert.deepEqual(mismatch.items[0].missing, ['image'])
            } finally {
                agent.stdin.end()
            }
            const unchanged = (await devices()).find(row => row.sessionId === sessionId)
            assert.equal(unchanged.revision, revision)
            assert.equal(unchanged.state, target.state)
            assert.equal(unchanged.busy, false)
            progress('CLI and MCP verified the catalog image without claiming and refused a mismatch')
        }
        async function checkSuite() {
            if (swiftImport) {
                const { checkSwiftImport } = await import('./fixtures/ios-session/swift-import.mjs')
                await checkSwiftImport({
                    directory, origin, control, target, start, until, uploadFixture, progress,
                    async retire() {
                        await confirmRetirement()
                        assert.ok(ios.emptySet(privateSet))
                    },
                    provision() {
                        daemon = startDaemon()
                        return liveTarget()
                    },
                })
                progress('Both reviewed Swift tests passed on distinct private iPhones and both retired')
                return
            }
            const first = await externalSuite(target)
            if (privateLoss) return
            if (privateIOS) {
                for (const file of ['ready', 'finish', 'suite.xml', 'login-ios']) rmSync(join(directory, file))
                await switchToQA()
                daemon = startDaemon()
                const second = await liveTarget()
                assert.notEqual(second.name, target.name)
                assert.notEqual(second.sessionId, target.sessionId)
                assert.notEqual(second.udid, target.udid)
                await externalSuite(second, first)
                progress('Two accounts used distinct private iOS devices and both retired')
                return
            }
            if (localBootLoss || browserBootLoss || mcpBootLoss) return interruptQueuedBoot(target)
            if (sharedHubLoss) {
                interruptedRuns.add(first)
                await interruptBoot(target, 'shared-hub')
                const fresh = await liveTarget()
                assert.equal(fresh.sessionId, target.sessionId)
                assert.notEqual(fresh.revision, target.revision)
                const challenger = await captureAgent({ newToken: true })
                await assertStaleRevision(challenger, target)
                challenger.agent.stdin.end()
                for (const file of ['ready', 'finish', 'suite.xml']) rmSync(join(directory, file))
                await externalSuite(fresh)
                assert.ok(!existsSync(join(directory, 'unexpected-dispatch')))
                progress('Fresh job completed after hub restart with stale revision refused')
                return
            }
            if (sharedBootLoss) {
                interruptedRuns.add(first)
                return interruptBoot(target, 'shared-loss')
            }
            if (!worker) return
            for (const file of ['ready', 'finish', 'suite.xml']) rmSync(join(directory, file))
            if (replenish) {
                const second = await liveTarget(2)
                assert.notEqual(second.name, target.name)
                assert.notEqual(second.sessionId, target.sessionId)
                await externalSuite(second, first)
                // Start discovery while the Mac is offline between devices.
                assert.deepEqual(await inventoryRows(), [])
                writeFileSync(join(directory, 'fresh.yml'), 'steps: [{absent: MissingExample}]\n')
                if (action) {
                    const { runFleetAction } = await import('./fixtures/fleet-action.mjs')
                    const writer = await account({ action: 'token', name: 'CI', host: false, write: true })
                    await runFleetAction({ directory, start, until, origin, control, writer, read })
                    progress('Action uploaded a build, queued for a disposable worker and published its report')
                } else {
                    const queued = start('tether-fleet', [
                        'flow', 'run', 'fresh.yml', '--hub', origin, '--parallel', '1', '--platform', 'android',
                        '--capabilities', 'single_use', '--queue-seconds', '120', '--no-record', '--json',
                    ], { TETHER_HUB_API_TOKEN: control.token })
                    await until('queued Android job', () => queued.exitCode !== null, 1800)
                    await queued.done
                    assert.equal(queued.exitCode, 0, queued.errors)
                    assert.equal(JSON.parse(queued.output).flows[0].status, 'passed')
                }
                await confirmRetirement()
                const events = daemon.output.trim().split('\n').map(line => JSON.parse(line).event)
                const lifecycle = ['provisioned', 'warmed', 'retired', 'replenishing', 'stopped']
                assert.deepEqual(events.filter(event => lifecycle.includes(event)), [
                    'provisioned', 'warmed', 'retired', 'replenishing',
                    'provisioned', 'warmed', 'retired', 'replenishing',
                    'provisioned', 'warmed', 'retired', 'stopped',
                ])
                progress('Two native jobs and one queued flow retired three devices')
                return
            }
            // Rotate the device grant while the host is fully retired.
            // The previous token stays valid for the account but may no
            // longer discover, inspect or claim the replacement worker.
            const mac = await tokenID('Demo')
            const previous = control.token
            await switchToQA()
            const qa = await tokenID('QA control')
            async function restartPool(max_lease_seconds) {
                hub.kill('SIGINT')
                await until('hub shutdown', () => hub.exitCode !== null || hub.signalCode !== null)
                await hub.done
                assert.equal(hub.exitCode, 0)
                writeFileSync(join(hubState, 'device-pools.json'),
                    JSON.stringify([{ mac, mode: 'single_use', tokens: [qa], max_lease_seconds }]),
                    { flag: max_lease_seconds ? 'w' : 'wx' })
                hub = serve(address, { TETHER_HUB_REQUIRE_DEVICE_POOLS: '1' })
                assert.equal(await listening(hub), address)
                daemon = startDaemon()
            }
            await restartPool()
            const second = await liveTarget()
            const denied = path => request('previous device token', origin + '/api/v1/' + path, {
                headers: { authorization: 'Bearer ' + previous }, redirect: 'error',
            })
            const list = await denied('devices')
            assert.equal(list.status, 200)
            assert.deepEqual((await list.json()).items, [])
            for (const path of ['devices/' + second.sessionId, 'sessions/' + second.sessionId + '/screenshot']) {
                const response = await denied(path)
                assert.equal(response.status, 404)
                await response.body.cancel()
            }
            progress('Previous token excluded after policy restart')
            assert.notEqual(second.name, target.name)
            assert.notEqual(second.sessionId, target.sessionId)
            await externalSuite(second, first)
            if (workerExpiry) {
                await restartPool(10)
                await expireCommand(await liveTarget())
            }
        }
        async function checkInspection(held) {
            if (!publicOrigin) return
            // The admin and QA tokens belong to different accounts. Verify
            // the same admin request both during QA control and after release.
            const response = await request('admin inspection', publicOrigin + '/api/v1/sessions/' + target.sessionId + '/screenshot', {
                headers: { authorization: `Bearer ${adminControl.token}` }, redirect: 'error',
            })
            assert.equal(response.status, held ? 409 : 200)
            if (held) {
                await response.body?.cancel()
                return
            }
            assert.equal(response.headers.get('content-type'), 'image/png')
            const png = Buffer.from(await response.arrayBuffer())
            assert.ok(png.length <= 8 * 1024 * 1024)
            assert.equal(png.toString('hex', 0, 8), '89504e470d0a1a0a')
            await until('inspection release', async () => (await devices()).some(device =>
                device.sessionId === target.sessionId && device.revision === target.revision && !device.busy))
            progress('HTTPS admin inspection refused during QA control and allowed after release')
        }
        async function browserWire(call) {
            assert.ok(wire && !publicOrigin && target.name === liveName && target.state === 'booted')
            const { checkRemoteWire } = await import('./fixtures/fleet-browser.mjs')
            const { sessionId, revision } = target
            const held = async busy => (await devices()).some(row =>
                row.sessionId === sessionId && row.revision === revision && row.busy === busy)
            assert.ok(await held(false))
            const invitation = await account({ action: 'invite', email: 'picture@example.com', role: 'qa' })
            const sample = await checkRemoteWire({
                origin, name: liveName, invite: invitation.link.split('#')[1], until, held,
                challenge: async () => {
                    const refusal = await call(sessionId, 'connect_device', { revision }, true)
                    assert.ok(typeof refusal === 'string' && refusal.includes('already in use'),
                        'expected the held device to reject MCP as busy')
                },
            })
            context.diagnostic('Fleet Web Remote sample ' + JSON.stringify({ platform: android ? 'android' : 'ios', ...sample }))
        }
        return { directory, target, devices, watchFrame, browserWire, checkExpiry, recoverHub, raceClaims, handoffs, sustainedDrill, captureAgent, checkInspection, externalSuite: checkSuite, hub, daemon }
    }
    const cold = await until('stopped demo device', async () =>
        (await devices()).find(device => device.state === 'shutdown' && !device.busy
            && device.kind === (android ? 'emulator' : 'simulator')))
    if (dedicated) {
        assert.ok(!existsSync(socket), 'local agent socket opened')
        const pairing = await fetch(origin + '/api/hosts/demo/pairing', {
            method: 'POST', headers: { origin, cookie, 'content-type': 'application/json' },
            body: '{}', signal: AbortSignal.timeout(5000),
        })
        assert.equal(pairing.status, 403)
        assert.match(await pairing.text(), /This Mac is reserved for automation\./)
    }
    writeFileSync(join(directory, 'smoke.yml'), 'steps: [{absent: MissingExample}]\n')
    writeFileSync(join(directory, 'turn.yml'), 'steps: [{rotate: landscape_left}, {rotate: right}, {absent: MissingExample}]\n')
    writeFileSync(join(directory, 'video.yml'), 'steps: [{tap: [0.5, 0.4]}, {absent: MissingExample}]\n')
    writeFileSync(join(directory, 'hold.yml'), 'steps: [{visible: {label: MissingExample, within: 45}}]\n')
    const reportTokens = []
    async function recordedFlow(...args) {
        const writer = await account({ action: 'token', name: 'Report', host: false, write: true })
        reportTokens.push(writer.token)
        return start('tether', ['flow', 'run', '--hub', origin, '--json', ...args], {
            TETHER_HUB_API_TOKEN: control.token, TETHER_HUB_RUN_TOKEN: writer.token,
        })
    }
    function run(...args) {
        return start('tether', [
            'flow', 'run', '--hub', origin, '--json', '--no-record', ...args,
        ], { TETHER_HUB_API_TOKEN: control.token })
    }
    async function finish(child, expected, released = cold, state = 'shutdown') {
        await until('flow completion', () => child.exitCode !== null || child.signalCode !== null)
        await child.done
        for (const secret of [host.token, control.token, ...reportTokens]) {
            assert.ok(!child.output.includes(secret) && !child.errors.includes(secret), 'credential in CLI output')
        }
        assert.equal(child.exitCode, expected, child.errors)
        const result = JSON.parse(child.output)
        assert.equal(result.exit_code, expected)
        await until('hold and start cleanup', async () => {
            const list = await devices()
            return list.some(device => device.sessionId === released.sessionId && device.state === state && !device.busy)
        })
        return result.flows
    }
    function archive() {
        const app = join(directory, 'Notes.app')
        mkdirSync(app)
        writeFileSync(join(app, 'Info.plist'), '<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>Program</string><key>CFBundleIdentifier</key><string>com.example.Notes</string><key>CFBundleVersion</key><string>42</string></dict></plist>')
        writeFileSync(join(app, 'Program'), 'demo fixture', { mode: 0o755 })
        return execFileSync('/usr/bin/zip', ['-qr', '-', 'Notes.app'], { cwd: directory, env: {} })
    }
    async function uploadFixture(data = archive(), name = 'Notes.app.zip') {
        const body = new FormData()
        body.append('file', new Blob([data]), name)
        const response = await request('upload build', origin + '/api/v1/builds', {
            method: 'POST', headers: { cookie, origin }, body, redirect: 'error',
        })
        assert.ok(response.ok, 'upload: ' + response.status)
        return (await response.json()).id
    }
    async function sharedPreviews() {
        const reply = await request('Live Grid', origin + '/api/account/live', { headers: { cookie }, redirect: 'error' })
        assert.equal(reply.status, 200)
        return (await reply.json()).items
    }
    async function captureAgent({ grid = false, ownerOnly = false, uploadBuild = true, newToken = false, credential = control, pulseScreenshots = false, installs = false } = {}) {
        if (installs) assert.ok(!liveName, 'demo install agent only')
        const buildId = !liveName && uploadBuild ? await uploadFixture() : undefined
        if (newToken) credential = await account({ action: 'token', name: 'Second control token', host: false, write: false, devices: true })
        const agent = start('tether-fleet', ['mcp', '--hub', origin, '--allow-devices', ownerOnly ? '--watch-private' : '--share-live',
            ...(installs ? ['--allow-installs'] : []),
            ...(grid ? ['--live-grid'] : []),
            ...(pulseScreenshots ? ['--allow-screenshots'] : []),
            ...(liveName || ownerOnly ? [] : ['--allow-clear-state', '--share-verified-flows'])], {
            TETHER_HUB_API_TOKEN: credential.token,
        })
        let sequence = 0
        async function ask(method, params, timeout = 12000) {
            const id = ++sequence
            agent.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`)
            // Read on the data event so a 100 ms polling interval cannot
            // dominate short grant times. The output collector runs first.
            const signal = AbortSignal.timeout(timeout)
            let reply
            while (!reply) {
                reply = readMcpReply(agent, id)
                if (!reply) await once(agent.stdout, 'data', { signal })
            }
            return reply.result
        }
        await ask('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'demo', version: '1' } })
        progress('MCP initialized')
        agent.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        async function call(sessionId, name, fields = {}, failure = false, timeout) {
            const started = performance.now()
            const reply = await ask('tools/call', { name, arguments: { sessionId, ...fields } }, timeout).catch(error => {
                if (!pulseScreenshots) throw error
                const reason = error?.name === 'AbortError' ? 'reply timeout' : 'missing reply'
                throw new Error(name + ' ' + reason + ' after ' + Math.round(performance.now() - started) + ' ms')
            })
            if (pulseScreenshots && reply.isError && !failure) {
                throw new Error(name + ' reported ' + frameRefusal(reply.content?.[0]?.text) +
                    ' after ' + Math.round(performance.now() - started) + ' ms')
            }
            if (pulseScreenshots && name === 'screenshot') {
                assert.ok(!reply.isError && reply.content[0].type === 'image')
                assert.equal(reply.content[0].mimeType, 'image/png')
                const image = Buffer.from(reply.content[0].data, 'base64')
                assert.equal(image.toString('hex', 0, 8), '89504e470d0a1a0a')
                assert.ok(image.length <= 8 * 1024 * 1024)
                return image.length
            }
            return checkedMcpText(reply, failure)
        }
        const claim = (sessionId, revision) => ask('tools/call', {
            name: 'connect_device', arguments: { sessionId, revision },
        })
        return { agent, call, buildId, claim }
    }
    async function assertWatchEnded(link) {
        const url = new URL(link)
        const retired = new WebSocket(url.origin.replace(/^http/, 'ws') + '/api/watch/' + url.hash.slice(1),
            { headers: { origin: url.origin, cookie } })
        try {
            const [message] = await once(retired, 'message', { signal: AbortSignal.timeout(5000) })
            assert.equal(JSON.parse(message.data).state, 'ended')
        } finally {
            retired.close()
        }
    }
    async function crashHub() {
        assert.ok(hub.kill('SIGKILL'))
        await hub.done
        assert.equal(hub.signalCode, 'SIGKILL')
    }
    async function restartHub() {
        hub = serve(address)
        assert.equal(await listening(hub), address)
    }
    async function assertStaleRevision(agent, { sessionId, revision }) {
        // MCP intentionally sanitizes handshake errors. Check the hub's exact
        // conflict status too, so a dead connection cannot stand in for fencing.
        const response = await request('stale revision', origin + '/api/v1/devices/' + sessionId + '?revision=' + revision, {
            headers: { authorization: 'Bearer ' + control.token }, redirect: 'error',
        })
        await response.body?.cancel()
        assert.equal(response.status, 409)
        await agent.call(sessionId, 'connect_device', { revision }, true)
    }
    async function recoverHub({ sessionId, revision }) {
        const old = await captureAgent({ uploadBuild: false })
        const next = await captureAgent({ uploadBuild: false, newToken: true })
        const original = await old.call(sessionId, 'connect_device', { revision })
        assert.ok(await watchFrame(original.watchUrl))
        await crashHub()
        await restartHub()
        const fresh = await until('device after hub restart', async () =>
            (await devices()).find(row => row.sessionId === sessionId && !row.busy), 600)
        assert.notEqual(fresh.revision, revision)
        await assertStaleRevision(next, { sessionId, revision })
        const successor = await next.call(sessionId, 'connect_device', { revision: fresh.revision })
        try {
            assert.equal(successor.sessionId, sessionId)
            assert.notEqual(successor.watchUrl, original.watchUrl)
            await assertWatchEnded(original.watchUrl)
            await old.call(sessionId, 'query_ui_tree', {}, true)
            assert.ok(await watchFrame(successor.watchUrl))
        } finally {
            await next.call(sessionId, 'disconnect_device')
        }
        await until('release after hub restart', async () => (await devices()).some(row =>
            row.sessionId === sessionId && row.revision === fresh.revision && !row.busy))
        progress('Hub restart fenced the earlier revision and owner')
    }
    async function checkExpiry(row) {
        assert.equal(row.maxLeaseSeconds, leaseLimit)
        const { sessionId, revision } = row
        const first = await captureAgent({ uploadBuild: false })
        const second = await captureAgent({ uploadBuild: false })
        const start = performance.now()
        const session = await first.call(sessionId, 'connect_device', { revision })
        assert.ok(await watchFrame(session.watchUrl))
        const busy = async () => (await devices()).find(device => device.sessionId === sessionId && device.revision === revision)?.busy
        assert.equal(await busy(), true)
        await until('pool deadline', async () => (await busy()) === false, (leaseLimit + 8) * 10)
        const elapsed = Math.round(performance.now() - start)
        assert.ok(elapsed >= leaseLimit * 1000, 'hold ended before its limit')
        progress('Request to observed pool release ms ' + elapsed)
        await assertWatchEnded(session.watchUrl)
        const next = await second.call(sessionId, 'connect_device', { revision })
        try {
            assert.notEqual(session.watchUrl, next.watchUrl)
            await first.call(sessionId, 'query_ui_tree', {}, true)
            assert.equal(await busy(), true)
            assert.ok(await watchFrame(next.watchUrl))
        } finally {
            await second.call(sessionId, 'disconnect_device')
        }
        await until('successor release', async () => (await busy()) === false)
        progress('Lease expired, Watch ended and stale MCP client denied during successor hold')
    }
    async function handoffs({ sessionId, revision }, count, platform) {
        assert.ok(publicOrigin && control !== adminControl)
        const clients = await Promise.all([control, adminControl].map(credential =>
            captureAgent({ uploadBuild: false, credential })))
        const { sampleWindow } = await import('./fixtures/fleet-resources.mjs')
        const [qa, admin] = clients.map(client => client.agent)
        const initial = await clients[0].call(sessionId, 'connect_device', { revision })
        assert.ok(initial.sessionId === sessionId && await watchFrame(initial.watchUrl))
        let previous = initial.watchUrl
        // One fixed window, overlapping the start of the series. CPU is
        // cumulative process time, RSS includes shared pages.
        const resources = sampleWindow({ hub, daemon, qa, admin })
        const series = async () => {
            for (let i = 0; i < count; i++) {
                const owner = clients[i % 2]
                const next = clients[(i + 1) % 2]
                const start = performance.now()
                let releasing
                const [grant, confirmed] = await Promise.all([
                    next.call(sessionId, 'connect_device', { revision, waitSeconds: 8 }).then(session => {
                        assert.ok(releasing !== undefined, 'another account acquired a held device')
                        const at = performance.now()
                        assert.ok(session.sessionId === sessionId && session.watchUrl !== previous)
                        const sample = {}
                        return watchFrame(session.watchUrl, sample).then(bytes => {
                            assert.ok(bytes)
                            return { session, at, sample }
                        })
                    }),
                    delay(100).then(async () => {
                        releasing = performance.now()
                        await owner.call(sessionId, 'disconnect_device')
                        return performance.now()
                    }),
                ])
                const { session: current, sample } = grant
                await assertWatchEnded(previous)
                previous = current.watchUrl
                const ms = value => +value.toFixed(2)
                context.diagnostic('Fleet handoff ' + JSON.stringify({
                    platform, attempt: i + 1, requestToReleaseStartMs: ms(releasing - start),
                    requestToGrantMs: ms(grant.at - start), releaseAckMs: ms(confirmed - releasing),
                    grantToPngMs: ms(sample.received - grant.at), width: sample.width, height: sample.height,
                }))
            }
            await clients[count % 2].call(sessionId, 'disconnect_device')
            await assertWatchEnded(previous)
            await until('final handoff release', async () => (await devices()).some(row =>
                row.sessionId === sessionId && row.revision === revision && !row.busy))
        }
        const [sample] = await Promise.all([resources, series()])
        context.diagnostic('Fleet handoff resources ' + JSON.stringify({ platform, ...sample }))
    }

    // Hours of shared use, then faults, with an outside sampler reading the ledger in `state`.
    function sustainedDrill(seconds, state) {
        return drill({
            seconds, directory: state,
            ops: {
                name: liveName, hubState,
                newClient: async () => captureAgent({ uploadBuild: false, newToken: true }),
                rows: () => inventoryRows(),
                watch: (link, sample, during) => watchFrame(link, sample, during),
                stopHub: async () => {
                    hub.kill('SIGINT')
                    await hub.done
                    assert.equal(hub.exitCode, 0)
                },
                crashHub, restartHub,
                killDaemon: async () => {
                    assert.ok(daemon.kill('SIGKILL'))
                    await daemon.done
                },
                startDaemon: () => { daemon = startDaemon() },
                pids: () => ({ hub: hub.pid, daemon: daemon.pid, emulator: Number(process.env.TETHER_EMULATOR_PID) }),
            },
        })
    }

    async function raceClaims({ sessionId, revision }) {
        const clients = await Promise.all([
            captureAgent({ uploadBuild: false }),
            captureAgent({ uploadBuild: false, credential: adminControl, newToken: adminControl === control }),
        ])
        const replies = await Promise.all(clients.map(client => client.claim(sessionId, revision)))
        assert.equal(replies.filter(reply => !reply.isError).length, 1)
        const winner = replies.findIndex(reply => !reply.isError)
        const loser = 1 - winner
        assert.match(replies[loser].content[0].text, /already in use/)
        const original = JSON.parse(replies[winner].content[0].text)
        assert.equal(original.sessionId, sessionId)
        assert.ok(await watchFrame(original.watchUrl))
        const checkQueue = publicOrigin && (await import('./fixtures/fleet-https.mjs')).queueProbe
        // Submit the competing account's token, never the current holder's.
        const token = loser === 0 ? control.token : adminControl.token
        if (checkQueue) {
            await checkQueue(publicOrigin, token, { sessionId, revision }, true)
            await checkQueue(publicOrigin, token, { sessionId, revision }, true, true)
        }
        const next = clients[loser]
        assert.match(await next.call(sessionId, 'connect_device', { revision, waitSeconds: 1 }, true), /queue wait expired/)
        const owner = clients[winner].agent
        const [successor] = await Promise.all([
            next.call(sessionId, 'connect_device', { revision, waitSeconds: 8 }).then(session => {
                assert.ok(owner.killed, 'second grant before the first owner was killed')
                return session
            }),
            delay(150).then(async () => {
                assert.ok(owner.kill('SIGKILL'))
                await owner.done
                assert.equal(owner.signalCode, 'SIGKILL')
            }),
        ])
        try {
            assert.equal(successor.sessionId, sessionId)
            assert.notEqual(successor.watchUrl, original.watchUrl)
            await assertWatchEnded(original.watchUrl)
            assert.ok(await watchFrame(successor.watchUrl))
        } finally {
            await next.call(sessionId, 'disconnect_device')
        }
        await until('successor release', async () => (await devices()).some(row =>
            row.sessionId === sessionId && row.revision === revision && !row.busy))
        if (checkQueue) {
            await checkQueue(publicOrigin, token, { sessionId, revision }, false)
            await until('WSS queue release', async () => (await devices()).some(row =>
                row.sessionId === sessionId && row.revision === revision && !row.busy))
            progress('WSS queue expired while held and confirmed grant and release after handoff')
        }
        progress('Concurrent pinned claims, owner loss, retired Watch and successor release verified')
    }
    async function interruptRetirement(target) {
        const { guestPID, gone } = await import('./fixtures/fleet-host-loss.mjs')
        const { agent, call } = await captureAgent({ uploadBuild: false })
        const { sessionId, revision, name } = target
        const { watchUrl } = await call(sessionId, 'connect_device', { revision })
        assert.ok(await watchFrame(watchUrl))
        const pid = guestPID(daemon.pid, name)
        await call(sessionId, 'disconnect_device')
        await until('spent worker removed from inventory', async () => (await inventoryRows()).length === 0)
        await crashHub()
        assert.ok(!gone(pid) && existsSync(privateAVDs), 'missed retirement interruption window')
        await restartHub()
        assert.deepEqual(await inventoryRows(), [])
        await call(sessionId, 'connect_device', { revision }, true)
        await confirmRetirement()
        assert.ok(gone(pid))
        await assertWatchEnded(watchUrl)
        agent.stdin.end()
        progress('Hub restarted during retirement without readmitting the spent worker')
    }
    async function interruptQueuedBoot(target) {
        const native = android ? target.name : process.env.TETHER_SIM_UDIDS
        assert.ok(target.name === liveName, 'boot device name changed')
        assert.ok(native && existsSync(socket))
        const key = createHash('sha256').update(native).digest('hex')
        const marker = join(directory, 'daemon', 'FleetShutdown', key)
        assert.ok(!existsSync(marker), 'first boot did not retire')
        const challenger = await captureAgent({ newToken: true })
        const trackAndroidBrowserBoot = android && browserBootLoss
        const receiptPath = trackAndroidBrowserBoot
            ? join(process.env.ANDROID_AVD_HOME, 'browser-boot-loss.json')
            : undefined
        const boot = {
            android,
            since: bootStageCount(daemon),
            ...(trackAndroidBrowserBoot && {
                requireReceipt: true,
                expectedAvd: target.name,
                checkRow: async () => (await inventoryRows()).find(item => item.sessionId === target.sessionId),
            }),
        }
        const fleetHosts = async () => {
            const response = await request('boot holder', origin + '/api/fleet', { headers: { cookie }, redirect: 'error' })
            assert.ok(response.ok)
            const { hosts } = await response.json()
            assert.ok(Array.isArray(hosts))
            return hosts
        }
        let pinned
        async function interrupt(child, browserSession) {
            await until('boot admission', () => {
                if (child) assert.equal(child.exitCode, null, 'local CLI exited before boot admission')
                const present = bootMarkerPresent(marker)
                if (present && trackAndroidBrowserBoot) markerAdmitted = true
                if (present) boot.checkMarker = observeBootMarker(marker)
                return present
            })
            if (browserBootLoss) {
                assert.ok(pinned && browserSession, 'missing browser boot target')
                assert.ok(browserSession.hostId === pinned.hostId, 'browser boot host changed')
                assert.ok(browserSession.deviceId === pinned.deviceId, 'browser boot device changed')
                assert.ok(fleetDeviceSessionId(pinned.hostId, pinned.deviceId) === target.sessionId, 'boot target mismatch')
                boot.checkHeld = async () => {
                    assertBootInventory(await inventoryRows(), target, android)
                    assert.equal(assertHeldBrowserSession(await fleetHosts(), {
                        hostId: pinned.hostId,
                        host: target.host,
                        deviceId: pinned.deviceId,
                        inventorySessionId: target.sessionId,
                        allowBooted: !android,
                        ...browserSession,
                    }), true, 'boot session not held')
                }
            }
            const observed = await waitForNativeBoot({
                android, daemon, target, deviceSet, liveName, until, progress, since: boot.since,
                ...(trackAndroidBrowserBoot && { receiptPath, inventoryRows, fleetHosts, expectedSession: browserSession }),
            })
            if (trackAndroidBrowserBoot) {
                boot.receipt = observed
                observedBootPid = observed.pid
                boot.recheckBeforeKill = () => assertFreshAndroidBoot({
                    daemon,
                    pid: observed.pid,
                    avd: target.name,
                    announcementDir: observed.announcementDir,
                    env: process.env,
                })
            }
            if (child) assert.equal(child.exitCode, null)
            await verifyQuarantine({
                start, daemon, marker, pending: target, challenger, inventoryRows, until, progress, boot,
                restart: () => { daemon = startDaemon(); return daemon },
            })
            challenger.agent.stdin.end()
            boot.checkMarker()
        }
        if (browserBootLoss) {
            pinned = resolvePinnedBootTarget(await fleetHosts(), {
                hostName: target.host,
                deviceId: native,
                inventorySessionId: target.sessionId,
            })
            const { checkBrowserBoot } = await import('./fixtures/fleet-browser.mjs')
            const invitation = await account({ action: 'invite', role: 'qa', email: 'boot@example.com' })
            await checkBrowserBoot({
                origin, invite: invitation.link.split('#')[1], until, liveName,
                hostId: pinned.hostId,
                deviceId: pinned.deviceId,
                interrupt: browserSession => interrupt(undefined, browserSession),
            })
            progress(android
                ? 'QA browser boot interrupted (last observed hub state was booting; native Android boot completion is not directly reported), replacement denied the device and retained its marker'
                : 'QA browser boot interrupted, replacement denied the device and retained its marker')
            return
        }
        if (mcpBootLoss) {
            const { agent, call } = await captureAgent({ uploadBuild: false })
            const { sessionId, revision } = await liveTarget()
            assert.ok(sessionId === target.sessionId, 'boot target mismatch')
            const { watchUrl } = await call(sessionId, 'connect_device', { revision })
            await Promise.all([call(sessionId, 'boot_device', {}, true), interrupt(agent)])
            await assertWatchEnded(watchUrl)
            await call(sessionId, 'query_ui_tree', {}, true)
            agent.stdin.end()
            progress('Fleet MCP boot interrupted, old Watch ended and replacement retained quarantine')
            return
        }
        // Use only this temporary daemon socket and an exact native id.
        const child = start('tether', ['--no-launch', '--socket', socket, 'call', 'boot_device', 'device=' + native])
        await interrupt(child)
        await until('interrupted local CLI exit', () => child.exitCode !== null)
        assert.notEqual(child.exitCode, 0)
        assert.ok(existsSync(marker))
        progress('Local CLI boot interrupted, replacement denied the device and retained its marker')
    }
    async function interruptBoot(target, fault) {
        const writer = await account({ action: 'token', name: 'Interrupted boot ' + fault, host: false, write: fault !== 'read-only' })
        const marker = join(directory, 'unexpected-dispatch')
        const boot = { android, since: bootStageCount(daemon) }
        const child = start('tether-fleet', ['run', '--hub', origin, '--session', target.sessionId,
            ...(worker ? ['--capabilities', 'single_use'] : []), '--', '/usr/bin/touch', marker], {
            ...deviceEnv, ...(worker ? { ANDROID_AVD_HOME: privateAVDs } : {}),
            TETHER_HUB_API_TOKEN: control.token, TETHER_HUB_RUN_TOKEN: writer.token,
        })
        if (fault === 'read-only') {
            await until('reporting permission denial', () => child.exitCode !== null, 300)
            await child.done
            assert.equal(child.exitCode, 2)
            assert.ok(child.errors.includes('Cannot create the Fleet run. The command did not start.'))
            await confirmRetirement()
            assert.ok(!existsSync(marker))
            assert.deepEqual((await (await read('runs')).json()).items, [])
            progress('Read-only reporting token refused before command dispatch')
            return
        }
        let pending
        if (fault === 'shared-loss' || fault === 'shared-hub') {
            const key = createHash('sha256').update(android ? target.name : process.env.TETHER_SIM_UDIDS).digest('hex')
            pending = join(directory, 'daemon', 'FleetShutdown', key)
        }
        let prior
        await until('claimed worker booting', async () => {
            assert.equal(child.exitCode, null, 'runner exited before boot interruption')
            const row = (await devices()).find(row => row.sessionId === target.sessionId)
            if (pending && row) {
                const phase = row.state + ', busy=' + row.busy + ', marker=' + existsSync(pending)
                if (prior !== phase) progress('Second boot ' + phase)
                prior = phase
                if (row.busy && existsSync(pending) && row.state !== 'booted') return true
            }
            assert.notEqual(row?.state, 'booted', 'missed boot interruption window')
            return row?.state === 'booting' && row.busy
        }, 300)
        const items = (await (await read('runs')).json()).items.filter(item => !interruptedRuns.has(item.id))
        assert.equal(items.length, 1)
        const interruptedRun = items[0].id
        interruptedRuns.add(interruptedRun)
        const detail = async () => (await read('runs/' + interruptedRun)).json()
        const preparing = await detail()
        assert.equal(preparing.status, 'running')
        assert.equal(preparing.flows[0].status, 'pending')
        assert.deepEqual(preparing.watchSessionIds, [])
        // Give the guest time to start. Refuse to report boot coverage
        // if this host has already moved past the requested phase.
        let interruptedGuest
        if (worker) {
            // Keep the delayed interruption that exposed the shutdown race,
            // but require proof the exact guest actually launched by then.
            await delay(3000)
            const guest = await import('./fixtures/fleet-host-loss.mjs')
            const pid = await until('private guest launch', () => guest.guestPID(daemon.pid, target.name, { launching: true }))
            interruptedGuest = { guest, pid }
            assert.ok((await devices()).some(row => row.sessionId === target.sessionId
                && row.state === 'booting' && row.busy), 'lost boot interruption window')
        }
        if (fault === 'shared-hub') {
            const guest = android ? await import('./fixtures/fleet-host-loss.mjs') : undefined
            const pid = await waitForNativeBoot({ android, daemon, target, deviceSet, liveName, until, progress, since: boot.since })
            assert.ok(existsSync(pending))
            assert.equal(child.exitCode, null)
            assert.ok(!existsSync(marker))
            // The hub is killed as crashHub starts: read the Mac's stages then, not once it has gone.
            const crashed = crashHub()
            await confirmBootInterrupted({ ...boot, daemon })
            await crashed
            await restartHub()
            await until('shared cleanup after hub loss', async () => {
                const row = (await devices()).find(item => item.sessionId === target.sessionId)
                if (!row) return
                assert.notEqual(row.revision, target.revision)
                if (row.busy || row.state === 'unavailable') return
                assert.equal(row.state, 'shutdown')
                assert.ok(!existsSync(pending), 'device advertised before cleanup')
                confirmNativeShutdown({ guest, pid, deviceSet, liveName })
                return true
            }, 1200)
            progress('Hub restarted during native boot and Mac confirmed shutdown before reuse')
        } else if (fault === 'shared-loss') {
            const challenger = await captureAgent({ newToken: true })
            await waitForNativeBoot({ android, daemon, target, deviceSet, liveName, until, progress, since: boot.since })
            assert.equal(child.exitCode, null)
            assert.equal((await detail()).flows[0].status, 'pending')
            assert.ok(!existsSync(marker))
            await verifyQuarantine({
                start, daemon, marker: pending, pending: target, challenger, inventoryRows, until, progress, boot,
                restart: () => { daemon = startDaemon(); return daemon },
            })
            challenger.agent.stdin.end()
        } else if (fault === 'cancel') {
            assert.ok(child.kill('SIGINT'))
        } else if (fault === 'stop') {
            assert.ok(daemon.kill('SIGTERM'))
        } else {
            await crashHub()
            await restartHub()
        }
        await until('interrupted admission', () => child.exitCode !== null, 600)
        await child.done
        assert.equal(child.exitCode, fault === 'cancel' ? 130 : 2)
        if (worker) {
            await confirmRetirement()
            confirmNativeShutdown(interruptedGuest)
            progress('Interrupted Android worker guest exit confirmed')
        }
        assert.ok(!existsSync(marker))
        assert.ok(child.errors.includes('The command did not start. Device cleanup is unconfirmed.'))
        // The hub can still be offline when the runner sends its final
        // report. In that case the persisted heartbeat deadline closes it.
        const final = await until('interrupted preparation report', async () => {
            const row = await detail()
            if (row.status !== 'running') return row
            await delay(1000)
        }, 190)
        assert.equal(final.status, 'aborted')
        if (fault === 'cancel') {
            assert.equal(final.finishedBy, 'client')
            assert.equal(final.exitCode, 130)
            assert.equal(final.failureKind, null)
        } else {
            assert.equal(final.failureKind, 'environment')
            if (fault === 'stop') {
                assert.equal(final.finishedBy, 'client')
                assert.equal(final.exitCode, 2)
            }
        }
        assert.match(final.errorMessage, /cleanup is unconfirmed/)
        if (fault === 'shared-loss') {
            assert.equal(final.finishedBy, 'client')
            assert.match(final.errorMessage, /Boot result unknown\. Release was not confirmed\./)
            assert.match(final.errorMessage, /The command did not start\./)
            progress('Runner reported unknown boot outcome and no command dispatch')
        }
        assert.equal(final.flows[0].status, 'not-run')
        assert.equal(final.flows[0].startedAt, null)
        progress('Interrupted report closed by ' + final.finishedBy)
        const outcome = worker ? 'retired the worker'
            : fault === 'shared-hub' ? 'stopped the device' : 'quarantined the device'
        progress(fault + ' during cold boot ' + outcome + ' without dispatching the command')
    }
    async function expireCommand(target) {
        assert.equal(target.maxLeaseSeconds, 10)
        const writer = await account({ action: 'token', name: 'Expiry', host: false, write: true })
        const marker = join(directory, 'expiry.pid')
        const started = performance.now()
        const child = start('tether-fleet', ['run', '--hub', origin, '--session', target.sessionId,
            '--capabilities', 'single_use', '--share-live', '--', '/bin/sh', '-ec',
            'echo $$ >> expiry.pid; exec /bin/sleep 120'], {
            ...deviceEnv, ANDROID_AVD_HOME: privateAVDs,
            TETHER_HUB_API_TOKEN: control.token, TETHER_HUB_RUN_TOKEN: writer.token,
        })
        await until('native command start', () => {
            assert.equal(child.exitCode, null)
            return existsSync(marker) && readFileSync(marker, 'utf8').trim()
        })
        const runs = (await (await read('runs')).json()).items
        assert.equal(runs.length, 3)
        const active = runs.filter(run => run.status === 'running')
        assert.equal(active.length, 1)
        const detail = async () => (await read('runs/' + active[0].id)).json()
        const live = await detail()
        assert.equal(live.watchSessionIds.length, 1)
        await until('lease interruption', () => child.exitCode !== null, 350)
        assert.ok(performance.now() - started >= 10000)
        assert.equal(child.exitCode, suiteExit.HOLD_LOST)
        const pid = readFileSync(marker, 'utf8')
        assert.match(pid, /^[1-9][0-9]*\n$/)
        assert.throws(() => process.kill(Number(pid), 0), { code: 'ESRCH' })
        const final = await detail()
        assert.equal(final.status, 'aborted')
        assert.equal(final.failureKind, 'environment')
        assert.equal(final.watchSessionIds, undefined)
        await assertWatchEnded(origin + '/watch#' + live.watchSessionIds[0])
        await confirmRetirement()
        progress('Lease expiry interrupted one native command and retired its private device')
    }
    async function externalSuite(target, previousRun) {
        // A shutdown-loss drill may replace the daemon before the suite returns.
        const relayProcess = hub
        const hostProcess = daemon
        const hubOffset = relayProcess.errors.length
        const hostOffset = hostProcess.errors.length
        const monitor = iosLogin ? (await import('./fixtures/fleet-resources.mjs')).monitorRunner() : null
        try {
            return await runExternalSuite(target, previousRun)
        } finally {
            if (monitor) context.diagnostic('Suite runner ' + JSON.stringify(monitor()))
            const relay = proofStages(relayProcess.errors.slice(hubOffset), 'hub')
            const hostLog = hostProcess.errors.slice(hostOffset)
            const host = proofStages(hostLog, 'host')
            const callback = proofStages(hostLog, 'callback')
            const endings = leaseEndings(hostLog)
            if (endings.length) context.diagnostic('Lease endings ' + JSON.stringify(endings))
            if (relay || host || callback) context.diagnostic('Ownership stages ' + JSON.stringify({ relay, host, callback }))
        }
    }
    async function runExternalSuite(target, previousRun) {
        const interruption = privateLoss && await import('./fixtures/ios-session/interruption.mjs')
        const pin = privateLoss && interruption.pinSimulator(directory, privateSet, target)
        const writer = await account({ action: 'token', name: 'Suite', host: false, write: true })
        const args = ['run', '--hub', origin, '--session', target.sessionId, '--admission-timeout', '30']
        if (worker || privateIOS) args.push('--capabilities', 'single_use')
        const env = { ...deviceEnv, TETHER_HUB_API_TOKEN: control.token, TETHER_HUB_RUN_TOKEN: writer.token }
        if (worker) env.ANDROID_AVD_HOME = privateAVDs
        if (privateIOS) env.TETHER_SIM_DEVICE_SET = privateSet
        if (suiteVideo) args.push('--share-video')
        const driver = resolve('Scripts/fixtures/fleet-driver.mjs')
        const launched = performance.now()
        const child = start('tether-fleet', [...args, '--timings', '--junit', 'suite.xml', '--share-live', '--',
            process.execPath, driver, android ? 'android' : 'ios', android ? target.name : privateIOS ? target.udid : process.env.TETHER_SIM_UDIDS,
            ...(worker ? [previousRun ? 'verify' : 'seed'] : []), ...(loginProbe ? ['login'] : []),
            ...(privateIOS ? ['ios-private', target.name] : iosLogin ? ['ios-login', liveName] : []),
            ...(longIdle ? ['--long-idle'] : []), ...(suiteVideo ? ['--native-size'] : [])], env)
        let reported = 0
        // Name the stage a failed boot stopped in. A suite after an earlier boot on the same
        // daemon reports only its own stages.
        let bootCount = android ? 0 : simulatorBootStages(daemon.output).length
        await until('suite driver to confirm its native device', async () => {
            if (child.exitCode !== null || child.signalCode !== null) {
                await Promise.race([child.done, delay(1000)])
                const inventory = inventorySample(child.errors)
                if (inventory) progress('Simulator inventory timing ' + JSON.stringify(inventory))
                const proof = ownershipSample(child.errors)
                if (proof) progress('Ownership timing ' + JSON.stringify(proof))
                for (const label of suiteDiagnostics(child.errors)) progress('Suite CLI ' + label)
                assert.equal(child.signalCode, null, 'suite CLI terminated by signal')
            }
            if (!android) {
                const stages = simulatorBootStages(daemon.output)
                const kind = privateIOS ? 'Private' : 'Shared'
                for (const stage of stages.slice(bootCount)) progress(kind + ' simulator boot ' + stage)
                bootCount = stages.length
            }
            if (iosLogin) {
                const times = child.errors.match(/probe timing (?:bootstatus|install|get-app-container|launch|privacy|terminate|spawn) (?:seed|resume|reinstall) [0-9]{1,6}(?=\r?\n)/g) ?? []
                for (const sample of times.slice(reported)) progress(sample + ' ms')
                reported = times.length
            }
            const stage = child.exitCode !== null ? lastWorkerCheck(child.errors) : undefined
            assert.equal(child.exitCode, null, stage || 'suite ended before checking the assigned device')
            return existsSync(join(directory, 'ready'))
        }, iosLogin ? 6500 : 2200)
        if (iosLogin) {
            assert.ok(existsSync(join(directory, 'login-ios')))
            if (privateIOS) {
                progress('Private simulator clipboard empty before seed and marker retained through reinstall')
                progress('Private simulator proxy fields and HTTP cache fresh, seeded and retained through reinstall')
            }
            progress('iOS sandbox, Keychain, login cookie, camera, microphone and location fresh at first launch and retained on reinstall')
        }
        if (loginProbe) {
            assert.ok(existsSync(join(directory, previousRun ? 'login-verify' : 'login-seed')))
            progress(previousRun ? 'Replacement Android worker clipboard initially empty, positive control verified and removed'
                : 'First Android worker clipboard initially empty, positive control verified and marker retained')
            progress(previousRun ? 'Replacement has no login token, key or WebView cookie'
                : 'Signed login and WebView cookie survived process restart and reinstall')
        }
        const items = (await (await read('runs')).json()).items.filter(item => !interruptedRuns.has(item.id))
        assert.equal(items.length, previousRun ? 2 : 1)
        const run = items.find(item => item.id !== previousRun)
        const report = async () => (await read(`runs/${run.id}`)).json()
        const active = await report()
        assert.equal(active.status, 'running')
        assert.equal(active.flows[0].status, 'running')
        assert.equal(active.deviceReset.devices[0].cold, !warm)
        assert.ok(!child.errors.includes('live view not linked to the run'), 'Watch owner mismatch')
        assert.equal(active.watchSessionIds.length, 1)
        const frame = {}
        const watching = performance.now()
        assert.ok(await watchFrame(`${origin}/watch#${active.watchSessionIds[0]}`, frame) > 0)
        const held = () => devices().then(list => list.find(device => device.sessionId === target.sessionId))
        await until('exclusive suite hold', async () => (await held())?.busy)
        const contender = start('tether-fleet', [...args, '--', '/usr/bin/touch', 'conflict'], env)
        await until('competing runner refusal', () => contender.exitCode !== null)
        assert.equal(contender.exitCode, suiteExit.NO_DEVICE)
        assert.ok(!existsSync(join(directory, 'conflict')))
        const guest = android ? await import('./fixtures/fleet-host-loss.mjs') : undefined
        let pid = guest?.guestPID(daemon.pid, target.name)
        if (commandLoss || privateLoss) {
            const challenger = await captureAgent({ newToken: true })
            const driverPID = Number(readFileSync(join(directory, 'ready'), 'utf8'))
            assert.ok(Number.isSafeInteger(driverPID) && driverPID > 1)
            process.kill(driverPID, 0)
            assert.equal(child.exitCode, null)
            let inherited
            if (guest) {
                // Observe only this disposable child. Never include its environment in diagnostics.
                const { stdout: listing, status } = spawnSync('/bin/ps', ['-Eww', '-p', String(pid), '-o', 'command='],
                    { encoding: 'utf8', timeout: 3000 })
                assert.equal(status, 0)
                assert.ok(listing.includes('ANDROID_AVD_HOME=' + process.env.ANDROID_AVD_HOME))
                assert.ok(!listing.includes(host.token), 'emulator inherited host token')
                inherited = Object.values(probeCredentials).filter(value => listing.includes(value)).length
            }
            if (longIdle) {
                // Let the native command run without a Watch subscriber for
                // longer than two SDK timer periods, then demand another frame.
                const startIdle = performance.now()
                while (performance.now() - startIdle < 250_000) {
                    await delay(5000)
                    assert.equal(child.exitCode, null)
                    assert.equal(child.signalCode, null)
                    assert.ok(!guest.gone(pid))
                    const current = await held()
                    assert.equal(current?.revision, target.revision)
                    assert.ok(current.busy)
                }
                assert.equal(guest.guestPID(daemon.pid, target.name), pid)
                assert.equal((await report()).status, 'running')
                assert.ok(await watchFrame(origin + '/watch#' + active.watchSessionIds[0]) > 0)
                progress('Same managed AVD and active lease delivered another frame after 250 seconds without Watch')
            }
            const interruptedAt = performance.now()
            let row, marker, dispose
            if (privateLoss) {
                dispose = await interruption.interruptSimulator({
                    pin, daemon, inventoryRows, startDaemon, until, start, directory,
                    checkActive() {
                        process.kill(driverPID, 0)
                        assert.equal(child.exitCode, null)
                        assert.equal(child.signalCode, null)
                    },
                })
            } else {
                const key = createHash('sha256').update(android ? target.name : process.env.TETHER_SIM_UDIDS).digest('hex')
                marker = join(directory, 'daemon', 'FleetShutdown', key)
                row = (await verifyQuarantine({
                    start, daemon, marker, pending: target, challenger, inventoryRows, until, progress,
                    restart: () => { daemon = startDaemon(); return daemon },
                })).row
            }
            await until('interrupted command exit', () => child.exitCode !== null, 300)
            await child.done
            assert.equal(child.exitCode, suiteExit.HOLD_LOST)
            assert.throws(() => process.kill(driverPID, 0), { code: 'ESRCH' })
            assert.ok(!existsSync(join(directory, 'suite.xml')))
            await assertWatchEnded(origin + '/watch#' + active.watchSessionIds[0])
            if (privateLoss) {
                await challenger.call(target.sessionId, 'connect_device', { revision: target.revision }, true)
            } else await assertStaleRevision(challenger, target)
            challenger.agent.stdin.end()
            // A shared guest can outlive its daemon. Keep the marker in place.
            // The disposable device wrapper verifies process exit after teardown.
            if (guest) {
                writeFileSync(join(process.env.ANDROID_AVD_HOME, 'command-loss.pid'), String(pid), { flag: 'wx' })
                for (let i = 0; i < (idleExit ? 245 : 30) && !guest.gone(pid); i++) {
                    await delay(1000)
                    assert.equal((await row())?.state, 'unavailable')
                    assert.ok(existsSync(marker))
                }
                if (idleExit) {
                    assert.ok(guest.gone(pid), 'managed AVD survived its SDK idle deadline')
                    progress('Managed AVD exited before wrapper cleanup after ' + Math.ceil(performance.now() - interruptedAt) + ' ms')
                } else progress(guest.gone(pid) ? 'Shared emulator exited before teardown'
                    : 'Shared emulator still running after 30 seconds, external cleanup required')
            }
            if (privateLoss) {
                await dispose()
                assert.ok(ios.emptySet(privateSet))
                progress('Restart refused before and after explicit test simulator removal')
            } else {
                assert.equal((await row()).state, 'unavailable')
                assert.ok(existsSync(marker))
            }
            const final = await report()
            assert.equal(final.status, 'aborted')
            assert.equal(final.watchSessionIds, undefined)
            assert.equal(final.flows[0].failureKind, 'environment')
            assert.equal(final.failureKind, 'environment')
            assert.equal(final.errorMessage, final.flows[0].failureMessage)
            assert.match(final.errorMessage, /release was not confirmed/i)
            if (guest) assert.equal(inherited, 0, 'emulator inherited Fleet credentials')
            progress('Interrupted driver exited, Watch ended and run recorded unconfirmed release')
            return run.id
        }
        const challenger = shutdownRace ? await captureAgent({ newToken: true }) : undefined
        writeFileSync(join(directory, 'finish'), '')
        if (challenger) {
            // Only count refusal while the original cold shutdown is still in progress.
            const key = createHash('sha256').update(android ? target.name : process.env.TETHER_SIM_UDIDS).digest('hex')
            const marker = join(directory, 'daemon', 'FleetShutdown', key)
            const pending = await until('unowned device in shutdown', async () => {
                const row = await held()
                return row?.state === 'unavailable' && !row.busy && existsSync(marker) && row
            })
            assert.ok(pending.revision)
            assert.match(await challenger.call(pending.sessionId, 'connect_device', { revision: pending.revision }, true), /already in use/)
            assert.ok(existsSync(marker), 'missed shutdown window before the competing claim returned')
            progress('Pinned MCP claim refused during unowned native shutdown')
            if (shutdownLoss || shutdownHubLoss) {
                await until('original CLI release before interruption', () => child.exitCode !== null)
                assert.equal(child.exitCode, 0)
                assert.ok(existsSync(marker), 'shutdown finished before interruption')
            }
            if (shutdownHubLoss) {
                await crashHub()
                assert.ok(existsSync(marker), 'shutdown finished before hub exit')
                await restartHub()
                let sawPending = false
                await until('safe inventory after hub restart during shutdown', async () => {
                    const row = await held()
                    if (!row) return
                    assert.notEqual(row.revision, pending.revision)
                    assert.equal(row.busy, false)
                    if (row.state === 'unavailable') {
                        sawPending = true
                        return
                    }
                    assert.equal(row.state, 'shutdown')
                    assert.ok(!existsSync(marker), 'device available before shutdown marker cleared')
                    confirmNativeShutdown({ guest, pid, deviceSet, liveName })
                    return true
                }, 1200)
                await assertStaleRevision(challenger, pending)
                progress('Hub restarted during shutdown, stale revision refused, first inventory ' +
                    (sawPending ? 'unavailable' : 'already stopped'))
            } else if (shutdownLoss) {
                await interruptShutdown({
                    start, daemon, marker, pending, challenger, inventoryRows, until, progress,
                    native: { guest, pid, deviceSet, liveName },
                    restart: () => { daemon = startDaemon(); return daemon },
                })
            }
            challenger.agent.stdin.end()
        }
        await until('suite completion', () => child.exitCode !== null, 300)
        await child.done
        // Keep arbitrary driver output and credentials out of failure logs.
        const releaseFailed = child.errors.includes('The Mac did not confirm device release')
            || child.errors.includes('Release was not confirmed.')
        assert.equal(child.exitCode, 0, releaseFailed ? 'Suite ended without confirmed device release' : 'Suite command failed')
        const completed = await report()
        assert.equal(completed.status, 'passed')
        assert.deepEqual(completed.flows.map(flow => [flow.name, flow.status]), [
            ['Native identity', 'passed'], ['Optional check', 'skipped'],
        ])
        if (replenish) {
            await until('replacement after retirement', () =>
                daemon.output.match(/"replenishing"/g)?.length === (previousRun ? 2 : 1), 900)
            assert.equal(daemon.exitCode, null)
        } else if (worker || privateIOS) {
            await confirmRetirement()
            if (privateIOS) assert.ok(ios.emptySet(privateSet))
        } else {
            await until('suite hold release', async () => (await held())?.busy === false)
        }
        if (worker) {
            // Inventory removal and an empty AVD home alone do not prove
            // that the native process left before the next generation.
            confirmNativeShutdown({ guest, pid })
            progress('Retired Android worker guest exit confirmed')
        }
        assert.equal(completed.watchSessionIds, undefined)
        const retired = new WebSocket(`ws://${address}/api/watch/${active.watchSessionIds[0]}`, { headers: { origin, cookie } })
        try {
            const [message] = await once(retired, 'message', { signal: AbortSignal.timeout(5000) })
            assert.equal(JSON.parse(message.data).state, 'ended')
        } finally {
            retired.close()
        }
        async function confirmShutdown(phase) {
            await until(phase, async () => {
                const row = await held()
                return row?.state === 'shutdown' && !row.busy
            }, 1200)
            // The Mac has advertised a reusable device. Check the same guest independently
            // before the harness teardown can mask an incomplete shutdown.
            assertShutdownComplete(join(directory, 'daemon', 'FleetShutdown'))
            confirmNativeShutdown({ guest, pid, deviceSet, liveName })
            progress(phase + ' confirmed by ' + (guest ? 'Android guest exit' : 'CoreSimulator') + ' with no pending shutdown markers')
        }
        if (!worker && !privateIOS) await confirmShutdown('first cold device shutdown')
        if (suiteVideo) {
            const [first, skipped] = completed.flows
            assert.equal(first.suiteRecording, true)
            assert.equal(first.video?.ended, true)
            assert.equal(first.video.endReason, 'done')
            assert.ok(!skipped.video && !skipped.suiteRecording)
            const response = await read(`runs/${run.id}/flows/0/video`)
            assert.equal(response.status, 200)
            const bytes = Buffer.from(await response.arrayBuffer())
            assert.equal(bytes.length, first.video.bytes)
            const movie = join(directory, 'suite.mp4')
            writeFileSync(movie, bytes, { flag: 'wx', mode: 0o600 })
            const dimensions = execFileSync('xcrun', ['swift', 'Scripts/fixtures/check-suite-video.swift', movie],
                { timeout: 60000, encoding: 'utf8', stdio: 'pipe' }).trim()
            assert.match(dimensions, /^[1-9]\d*x[1-9]\d*$/)
            assert.equal(dimensions, readFileSync(join(directory, 'native-size'), 'utf8'))
            progress('Decoded native silent H.264 suite recording ' + dimensions)
        }
        if (process.env.TETHER_TEST_SUITE_TIMEOUT === '1') {
            const hung = start('tether-fleet', [...args, '--command-timeout', '1', '--junit', 'partial.xml', '--',
                '/bin/sh', '-ec', 'echo partial > partial.xml; sleep 30'], env)
            if (guest) {
                await until('timed command started', () => existsSync(join(directory, 'partial.xml')) || hung.exitCode !== null, 2200)
                assert.equal(hung.exitCode, null)
                pid = guest.guestPID(daemon.pid, target.name)
            }
            await until('external suite timeout', () => hung.exitCode !== null, 2200)
            assert.equal(hung.exitCode, 2)
            assert.equal(readFileSync(join(directory, 'partial.xml'), 'utf8'), 'partial\n')
            const runs = (await (await read('runs')).json()).items
            assert.equal(runs.length, 2)
            const aborted = runs.find(run => run.id !== items[0].id)
            assert.equal(aborted.status, 'aborted')
            const detail = await (await read(`runs/${aborted.id}`)).json()
            assert.equal(detail.flows.length, 1)
            assert.equal(detail.flows[0].failureMessage, 'External command exceeded its time limit.')
            await confirmShutdown('timed out device shutdown')
        }
        const proof = ownershipSample(child.errors)
        assert.ok(proof && proof.checks >= 2 && proof.lastReplyUs !== null, 'missing ownership checks')
        context.diagnostic('Ownership timing ' + JSON.stringify(proof))
        const timing = admissionSample(child.errors)
        assert.ok(timing, 'missing or ambiguous admission sample')
        if (!android) {
            const inventory = inventorySample(child.errors)
            assert.ok(inventory, 'missing or ambiguous simulator inventory sample')
            context.diagnostic('Simulator inventory timing ' + JSON.stringify(inventory))
        }
        assert.equal(timing.bootRequestUs === null, warm)
        context.diagnostic('Fleet suite timing ' + JSON.stringify({
            platform: android ? 'android' : 'ios', warm, ...timing, width: frame.width, height: frame.height,
            launchToWatchPngUs: Math.round((frame.received - launched) * 1000),
            watchToPngUs: Math.round((frame.received - watching) * 1000),
        }))
        return run.id
    }
    async function standalone() {
        const writer = await account({ action: 'token', name: 'Writer', host: false, write: true })
        writeFileSync(join(directory, 'Notes.app.zip'), archive())
        mkdirSync(join(directory, 'flows'))
        for (const file of ['second.yml', 'first.yaml']) {
            writeFileSync(join(directory, 'flows', file), 'steps: [{absent: MissingExample}]\n')
        }
        return async function invoke(args, { write = false, expected = 0, background = false } = {}) {
            const child = start('tether-fleet', [...args, '--json'], {
                TETHER_HUB_API_TOKEN: write ? writer.token : control.token,
                ...(args[0] === 'flow' ? { TETHER_HUB_RUN_TOKEN: writer.token } : {}),
            })
            if (background) return child
            await until('standalone completion', () => child.exitCode !== null || child.signalCode !== null)
            await child.done
            for (const secret of [host.token, control.token, writer.token]) {
                assert.ok(!child.output.includes(secret) && !child.errors.includes(secret), 'credential in standalone output')
            }
            assert.equal(child.exitCode, expected, child.errors)
            return expected === 0 ? JSON.parse(child.output) : child.errors
        }
    }
    async function stopDemoMac() {
        assert.ok(!liveName)
        daemon.kill('SIGTERM')
        await daemon.done
        assert.equal(daemon.exitCode, 0)
        await until('primary Mac offline', async () => !(await inventoryRows()).some(row => row.host === 'Demo'))
        return async () => {
            daemon = startDaemon()
            return until('fresh demo host', async () => (await devices()).find(row => row.host === 'Demo' && row.state === 'booted'))
        }
    }
    async function addDemoMac(number = 0) {
        assert.ok(!liveName)
        const name = 'Neighbor' + (number || '')
        const state = name.toLowerCase()
        const other = await account({ action: 'token', name, host: true, write: false })
        startDaemon(other, state, join(directory, state + '.sock'))
        return until('additional demo Mac', async () => (await devices()).find(row => row.host === name && row.state === 'booted'))
    }
    async function browserContention() {
        const { checkMemberTabs } = await import('./fixtures/fleet-browser.mjs')
        const invitation = await account({ action: 'invite', role: 'qa', email: 'qa@example.com' })
        const phone = (await devices()).find(d => d.name === 'Fake iPhone' && d.state === 'booted')
        assert.ok(phone)
        const busy = async () => (await devices()).find(d => d.sessionId === phone.sessionId)?.busy
        const inspect = () => request('admin inspection', origin + '/api/v1/sessions/' + phone.sessionId + '/screenshot', {
            headers: { authorization: 'Bearer ' + adminControl.token }, redirect: 'error',
        })
        const { agent, call } = await captureAgent({ uploadBuild: false })
        const previous = await captureAgent({ uploadBuild: false, newToken: true })
        const claim = () => previous.call(phone.sessionId, 'connect_device', { revision: phone.revision })
        async function replaceAgent() {
            await previous.call(phone.sessionId, 'disconnect_device')
            await call(phone.sessionId, 'connect_device', { revision: phone.revision, waitSeconds: 5 })
            previous.agent.stdin.end()
        }
        const query = (failure = false) => call(phone.sessionId, 'query_ui_tree', {}, failure)
        async function stopAgent() {
            agent.stdin.end()
            await until('displaced MCP process exit', () => agent.exitCode !== null)
        }
        async function queueCI() {
            assert.ok(phone.model)
            const args = ['hold.yml', '--parallel', '1', '--platform', 'ios', '--model', phone.model, '--queue-seconds']
            const denied = run(...args, '1')
            await until('CI deadline behind QA', () => denied.exitCode !== null)
            await denied.done
            assert.equal(denied.exitCode, 2)
            assert.match(denied.output + denied.errors, /admission timed out/)
            const job = run(...args, '20')
            await delay(350)
            assert.equal(job.exitCode, null)
            const driving = async () => {
                assert.equal(job.exitCode, null)
                const response = await request('CI holder', origin + '/api/fleet', { headers: { cookie } })
                assert.ok(response.ok)
                const { hosts } = await response.json()
                return hosts.flatMap(host => host.devices).some(device =>
                    device.name === phone.name && device.session?.holder === 'agent')
            }
            const confirmExit = async () => {
                await until('CI exits after QA takeover', () => job.exitCode !== null)
                await job.done
                assert.equal(job.exitCode, 2)
                const report = JSON.parse(job.output)
                assert.equal(report.flows.length, 1)
                assert.equal(report.flows[0].problem.kind, 'environment')
                assert.doesNotMatch(job.output + job.errors, /admission timed out/)
            }
            return { driving, confirmExit }
        }
        await checkMemberTabs({ origin, adminPassword, invite: invitation.link.split('#')[1],
            busy, inspect, until, claim, replaceAgent, query, stopAgent, queueCI })
    }
    return { directory, archive, sharedPreviews, qaAccess, switchToQA, account, tokenID, assertWatchEnded, browserContention, checkExpiry, recoverHub, raceClaims, run, recordedFlow, finish, cold, devices, captureAgent, standalone, origin, read, watchFrame, addDemoMac, stopDemoMac, report: () => checkedText(tokens, 'JUnit', readFileSync(join(directory, 'report.xml'), 'utf8')) }
}

if (process.env.TETHER_LIVE_FRAME) {
    const privateIOS = ['private-suite', 'import-suite'].includes(process.env.TETHER_FRAME_MODE)
    const suite = privateIOS || process.env.TETHER_FRAME_MODE === 'suite'
    const warm = process.env.TETHER_TEST_FLEET_WARM === '1'
    const title = liveTitle(process.env)
    const suiteTimeout = privateIOS ? 1_800_000 : process.env.TETHER_TEST_SUITE_TIMEOUT === '1' ? 810_000 : process.env.TETHER_TEST_FLEET_WORKER === '1' ? 720_000
        : process.env.TETHER_TEST_AVD_LONG_IDLE === '1' ? 850_000
        : process.env.TETHER_TEST_AVD_IDLE_EXIT === '1' ? 575_000
        : process.env.TETHER_TEST_IOS_LOGIN === '1' ? 780_000 : 330_000
    // The bounded Python boot (30s inventory + 360s bootstatus) used to run
    // outside Node. Keep the original frame budget for everything else.
    const iosFrame = !suite && process.env.TETHER_LIVE_FRAME === 'ios'
    const frameBudget = 180_000
    const preparation = iosFrame && process.env.TETHER_TEST_FLEET_INPUT === '1' ? iosPreparationBudget : 0
    // A sustained run adds its own time, and half an hour for the faults that follow.
    const sustained = sustainedSeconds(process.env)
    const sustainedBudget = sustained ? (sustained + 1800) * 1000 : 0
    test(title, { timeout: suite ? suiteTimeout : frameBudget + (iosFrame ? 390_000 : 0) + preparation + sustainedBudget }, async context => {
        const started = performance.now()
        let prepared = 0
        let preboot
        const { TETHER_LIVE_FRAME: platform, TETHER_FRAME_NAME: liveName } = process.env
        assert.equal(process.env.TETHER_ISOLATED_TEST_DEVICES, '1')
        assert.equal(process.env.TETHER_SIM_HELD, '1')
        assert.match(liveName, /^TetherTest-Flow-[a-f0-9]{8}-[a-f0-9]{3}$/i)
        assert.ok(['ios', 'android'].includes(platform))
        let deviceSet
        const keyboard = process.env.TETHER_TEST_FLEET_KEYBOARD === '1'
        const android = platform === 'android'
        if (privateIOS) {
            assert.ok(!android && suite && !warm)
            for (const flag of ['TETHER_TEST_LEASE_EXPIRY', 'TETHER_TEST_FLEET_WORKER', 'TETHER_TEST_SUITE_TIMEOUT',
                'TETHER_TEST_SHARED_HUB_LOSS', 'TETHER_TEST_SHARED_BOOT_LOSS', 'TETHER_TEST_LOCAL_BOOT_LOSS', 'TETHER_TEST_MCP_BOOT_LOSS', 'TETHER_TEST_BROWSER_BOOT_LOSS',
                'TETHER_TEST_SHUTDOWN_RACE', 'TETHER_TEST_SHUTDOWN_LOSS']) {
                assert.notEqual(process.env[flag], '1', flag)
            }
            assert.equal(execFileSync('/usr/bin/defaults', ['read', 'com.apple.iphonesimulator', 'PasteboardAutomaticSync'],
                { encoding: 'utf8' }).trim(), '0', 'Disable Simulator pasteboard sync on the dedicated worker first')
        } else if (android) {
            assert.equal(process.env.TETHER_EMULATOR_AVD, liveName)
            assert.ok(process.env.ANDROID_AVD_HOME)
            assert.equal(Boolean(process.env.TETHER_EMULATOR_PID), !suite)
        } else {
            const { simulatorSet, bootFrameSimulator, readSimulatorInventory } = await import('./fixtures/fleet-simulator.mjs')
            const firstBoot = suite && process.env.TETHER_TEST_IOS_LOGIN === '1'
            const id = process.env.TETHER_SIM_UDIDS
            const listing = readSimulatorInventory()
            deviceSet = simulatorSet(listing, { id, name: liveName, firstBoot: firstBoot || iosFrame })
            if (iosFrame) {
                assert.equal(process.env.TETHER_HEAVY_HELD, '1')
                preboot = () => {
                    const before = performance.now()
                    assert.ok(before - started < frameBudget, 'frame setup exceeded budget')
                    const boot = bootFrameSimulator({ id, name: liveName }, deviceSet)
                    const verified = performance.now()
                    context.diagnostic('Frame inventory checks took ' + Math.round(verified - before - boot) + ' ms')
                    assert.ok(verified - started - boot < frameBudget, 'frame inventory exceeded runtime budget')
                    context.after(() => {
                        assert.ok(performance.now() - started - boot - prepared < frameBudget, 'frame exceeded runtime budget')
                    })
                }
            }
            if (firstBoot) context.diagnostic('Verified stopped simulator before Fleet first boot')
            else if (suite) execFileSync('/usr/bin/xcrun', ['simctl', 'shutdown', id],
                { timeout: 60_000, killSignal: 'SIGKILL' })
        }
        if (sustained) {
            assert.ok(!suite && android && process.env.TETHER_SUSTAINED_DIR?.startsWith('/'), 'a sustained run needs an Android frame target and an absolute TETHER_SUSTAINED_DIR')
            for (const flag of ['TETHER_HANDOFF_SAMPLES', 'TETHER_FRAME_SAMPLES', 'TETHER_WATCH_RESOURCES', 'TETHER_TEST_FLEET_HTTPS',
                'TETHER_TEST_FLEET_INPUT', 'TETHER_TEST_FLEET_RACE', 'TETHER_TEST_HUB_RESTART', 'TETHER_TEST_LEASE_EXPIRY']) {
                assert.ok(!process.env[flag] || process.env[flag] === '0', 'a sustained run cannot combine with ' + flag)
            }
        }
        const transfers = Number(process.env.TETHER_HANDOFF_SAMPLES ?? 0)
        if (process.env.TETHER_HANDOFF_SAMPLES !== undefined) {
            assert.ok(Number.isInteger(transfers) && transfers >= 1 && transfers <= 100)
            assert.ok(!suite && !process.env.TETHER_FRAME_SAMPLES)
            assert.equal(process.env.TETHER_TEST_FLEET_HTTPS, '1')
            for (const flag of ['TETHER_TEST_HUB_RESTART', 'TETHER_TEST_FLEET_RACE', 'TETHER_WATCH_RESOURCES',
                'TETHER_TEST_FLEET_INPUT', 'TETHER_TEST_LEASE_EXPIRY']) assert.notEqual(process.env[flag], '1', flag)
        }
        const expiry = process.env.TETHER_TEST_LEASE_EXPIRY === '1'
        if (expiry) {
            assert.ok(!suite && !process.env.TETHER_FRAME_SAMPLES)
            for (const flag of ['TETHER_TEST_HUB_RESTART', 'TETHER_TEST_FLEET_RACE', 'TETHER_WATCH_RESOURCES',
                'TETHER_TEST_FLEET_INPUT', 'TETHER_TEST_FLEET_HTTPS']) {
                assert.notEqual(process.env[flag], '1', flag)
            }
        }
        const { directory, target, devices, captureAgent, watchFrame, browserWire, checkInspection, externalSuite,
            hub, daemon, raceClaims, handoffs, sustainedDrill, recoverHub, checkExpiry } = await fleet(context, {
            android, liveName, deviceSet, preboot, privateIOS, suite, leaseLimit: expiry ? 10 : undefined,
        })
        if (sustained) {
            const result = await sustainedDrill(sustained, process.env.TETHER_SUSTAINED_DIR)
            context.diagnostic('Fleet sustained run ' + JSON.stringify(result))
            const { turns, errors, refused, inputErrors } = result.summary
            assert.ok(turns > 0, 'no client finished a turn')
            assert.deepEqual({ errors, refused, inputErrors }, { errors: 0, refused: 0, inputErrors: 0 }, 'a turn, a queued request or an input failed')
            assert.ok(result.device_free && result.busy === 0, 'the device did not come back free')
            return
        }
        if (transfers) return handoffs(target, transfers, platform)
        if (expiry) return checkExpiry(target)
        const testInput = process.env.TETHER_TEST_FLEET_INPUT === '1'
        if (testInput) {
            assert.ok(!suite && !process.env.TETHER_FRAME_SAMPLES)
            assert.notEqual(process.env.TETHER_TEST_HUB_RESTART, '1')
            assert.notEqual(process.env.TETHER_WATCH_RESOURCES, '1')
        }
        if (process.env.TETHER_TEST_HUB_RESTART === '1') {
            assert.ok(!suite, 'hub restart needs a booted frame target')
            assert.notEqual(process.env.TETHER_TEST_FLEET_RACE, '1', 'run the owner and hub loss cases separately')
            assert.notEqual(process.env.TETHER_WATCH_RESOURCES, '1')
            assert.equal(process.env.TETHER_FRAME_SAMPLES, undefined)
            return recoverHub(target)
        }
        if (process.env.TETHER_TEST_FLEET_RACE === '1') {
            assert.ok(!suite, 'contention needs a booted frame target')
            await raceClaims(target)
        }
        if (suite) return externalSuite()
        // Only install on the verified test guest after both racing claims have ended.
        let input
        if (testInput) {
            const start = performance.now()
            const decode = prepare(directory, platform, liveName)
            if (iosFrame && keyboard && process.env.TETHER_TEST_IOS_STABILITY === '1') {
                context.diagnostic('Pulse iOS readiness ' + JSON.stringify(await decode.settle()))
            }
            input = probe(decode)
            if (decode.preferenceTimes) {
                context.diagnostic('Pulse iOS preferences ms ' + JSON.stringify(decode.preferenceTimes))
            }
            if (iosFrame) {
                prepared = performance.now() - start
                assert.ok(prepared < preparation, 'Pulse iOS preparation deadline')
                context.diagnostic('Pulse iOS inventory ' + JSON.stringify(decode.inventory))
                context.diagnostic('Pulse iOS prepared in ' + Math.round(prepared) + ' ms')
            }
        }
        const { call, agent } = await captureAgent({ pulseScreenshots: keyboard })
        if (process.env.TETHER_TEST_FLEET_BROWSER_WIRE === '1') await browserWire(call)
        const qualified = await call(undefined, 'list_devices', {
            platform, capabilities: android ? 'logs,ui_tree,rotation' : 'logs,ui_tree,app_data',
        })
        assert.ok(qualified.items.some(row => row.sessionId === target.sessionId && row.revision === target.revision))
        assert.ok(!qualified.items.some(row => row.kind === 'physical'))
        const count = Number(process.env.TETHER_FRAME_SAMPLES ?? 1)
        assert.ok(Number.isInteger(count) && count >= 1 && count <= 20)
        let measure
        if (process.env.TETHER_WATCH_RESOURCES === '1') {
            assert.ok(count <= 3, 'resource sampling supports at most three sequential leases')
            assert.notEqual(process.env.TETHER_TEST_FLEET_HTTPS, '1', 'resource sampling needs the initial loopback hub')
            const { sampleWindow } = await import('./fixtures/fleet-resources.mjs')
            measure = async (phase, attempt, check) => {
                const result = await sampleWindow({ hub, daemon, agent }, check)
                context.diagnostic('Fleet resources ' + JSON.stringify({ platform, phase, attempt, ...result }))
            }
            await measure('idle', 0)
        }
        const monitorFrame = iosFrame && keyboard
            ? (await import('./fixtures/fleet-resources.mjs')).monitorRunner : null
        for (let attempt = 1; attempt <= count; attempt++) {
            const sample = {}
            const hostOffset = daemon.errors.length
            const wireStart = process.env.TETHER_TEST_FLEET_WIRE === '1' ? hub.errors.length : null
            const start = performance.now()
            const session = await call(target.sessionId, 'connect_device', { revision: target.revision })
            const granted = performance.now()
            let endSample
            await exerciseAndRelease(async () => {
                endSample = monitorFrame?.()
                const observe = input ? async check => {
                    const taps = Number(process.env.TETHER_TEST_INPUT_SAMPLES ?? 10)
                    sample.inputMs = await measureTaps(input, check, taps, {
                        call: (name, fields) => call(target.sessionId, name, fields),
                        platform, keyboard, diagnostic: message => context.diagnostic(message),
                    })
                    if (keyboard) {
                        const { checkKeyboard, firstIOSRead } = await import('./fixtures/fleet-input/keyboard.mjs')
                        if (iosFrame) {
                            const first = timeout => call(target.sessionId, 'query_ui_tree', {}, false, timeout)
                            sample.firstTreeMs = await firstIOSRead(first, check)
                            context.diagnostic('First Pulse iOS accessibility read in ' + sample.firstTreeMs + ' ms')
                        }
                        const send = (name, fields, timeout) => call(target.sessionId, name, fields, false, timeout)
                        Object.assign(sample, await checkKeyboard(platform, send, check, {
                            onReadFailure: observation => { sample.failedTree = observation },
                        }))
                        check()
                        sample.screenshotBytes = await send('screenshot')
                        check()
                    }
                } : measure && (check => measure('watch', attempt, check))
                assert.ok(await watchFrame(session.watchUrl, sample, observe, input?.receive) > 0)
                if (measure || input) {
                    assert.ok((await devices()).some(device => device.sessionId === target.sessionId
                        && device.revision === target.revision && device.busy), 'Watch lost its reservation')
                }
                await checkInspection(true)
            }, () => call(target.sessionId, 'disconnect_device')).catch(error => {
                if (keyboard && input?.keyboardEvents) {
                    try { context.diagnostic('Pulse input events ' + JSON.stringify(input.keyboardEvents())) }
                    catch { context.diagnostic('Pulse input events unavailable') }
                }
                context.diagnostic('Frame session failed ' + JSON.stringify({
                    platform, attempt, elapsedMs: Math.round(performance.now() - granted),
                    receivedFrame: Boolean(sample.width), verifiedTaps: sample.inputMs?.length,
                    verifiedKeyboard: sample.keyboard === 'verified', screenshot: Boolean(sample.screenshotBytes),
                    failedTree: sample.failedTree,
                    endings: leaseEndings(daemon.errors.slice(hostOffset)),
                }))
                throw error
            }).finally(() => {
                if (endSample) context.diagnostic('Frame runner ' + JSON.stringify(endSample()))
            })
            await until('device release', async () => (await devices()).some(device =>
                device.sessionId === target.sessionId && device.revision === target.revision && !device.busy))
            if (wireStart !== null) {
                const legs = await until('two complete hub circuit reports within 64 KiB per message',
                    () => wireSample(hub.errors.slice(wireStart)), 50)
                context.diagnostic('Fleet wire sample ' + JSON.stringify({ platform, attempt, ...legs }))
            }
            await checkInspection(false)
            if (measure) await measure('released', attempt)
            context.diagnostic('Fleet Watch ' + JSON.stringify({
                transport: process.env.TETHER_TEST_FLEET_HTTPS === '1' ? 'loopback MCP + Caddy WSS' : 'loopback MCP + WS',
                daemonOneWayDelayMs: Number(process.env.TETHER_TEST_LINK_DELAY_MS ?? 0),
                maxPngBytes: sample.maxPngBytes, screenshotBytes: sample.screenshotBytes,
                keyboard: sample.keyboard, firstTreeMs: sample.firstTreeMs, maxTreeBytes: sample.maxTreeBytes,
                focusMs: sample.focusMs, keyboardStableMs: sample.keyboardStableMs,
                typeReplyMs: sample.typeReplyMs, keyboardHiddenAfterTyping: sample.keyboardHiddenAfterTyping,
                platform, attempt, inputMs: sample.inputMs, width: sample.width, height: sample.height, additionalFrames: sample.additionalFrames,
                requestToGrantMs: +(granted - start).toFixed(2),
                grantToPngMs: +(sample.received - granted).toFixed(2),
            }))
        }
    })
}

test('offline snapshot restores build bytes and requires replaying post-backup revocations',
    { timeout: 45000 }, context => fleet(context, { recovery: true }))

function dashboardTests(dashboardOnly) {
    const openHub = context => fleet(context, { dashboardOnly })
    test('tablet workspace clears the status bar and home indicator even when scrolling', async context => {
        const { browser } = await import('./fixtures/fleet-browser.mjs')
        const { origin, account } = await openHub(context)
        const invitation = await account({ action: 'invite', role: 'qa', email: 'qa@example.com' })
        const qa = browser()
        try {
            qa.login(origin, { action: 'accept', secret: invitation.link.split('#')[1], name: 'QA', password: randomBytes(24).toString('hex') })
            qa.run(['set', 'viewport', '820', '1180'])
            await until('tablet dashboard', () => qa.evaluate('!!document.querySelector("#fleet-shell .fleet-title")?.offsetWidth'))
            const bounds = qa.evaluate(String.raw`(async () => {
                // Desktop browsers report zero insets. Exercise the shipped CSS with all four edges.
                const css = await (await fetch('/dashboard/ui.css')).text()
                const insets = { top: 32, right: 24, bottom: 20, left: 16 }
                const sheet = new CSSStyleSheet()
                sheet.replaceSync(css.replace(/env\(safe-area-inset-(\w+)[^)]*\)/g, (_, edge) => insets[edge] + 'px'))
                document.adoptedStyleSheets = [sheet]
                const shell = document.getElementById('fleet-shell')
                const main = document.querySelector('body > main')
                const rect = shell.getBoundingClientRect()
                const content = main.getBoundingClientRect()
                main.style.minHeight = '200vh'
                scrollTo(0, 200)
                return { top: content.top, right: innerWidth - content.right, left: rect.left,
                    start: rect.top, bottom: innerHeight - rect.bottom,
                    scrolled: scrollY, sticky: shell.getBoundingClientRect().top }
            })()`)
            assert.deepEqual(bounds, { top: 40, right: 24, left: 16, start: 32, bottom: 20, scrolled: 200, sticky: 32 })
        } finally {
            qa.run(['close'])
        }
    })

    for (const [width, height] of [[1440, 900], [390, 844]]) {
        test(`workspace appearance and logo replacement at ${width}px`, async context => {
            const { checkWorkspaceAppearance } = await import('./fixtures/fleet-team.mjs')
            const { origin, account } = await openHub(context)
            await checkWorkspaceAppearance({ context, origin, account, until, width, height })
        })

        test(`review after contributor removal at ${width}px`, async context => {
            const { checkContributorRemoval } = await import('./fixtures/fleet-team.mjs')
            const { origin, account, archive } = await openHub(context)
            await checkContributorRemoval({ context, origin, account, archive, until, width, height })
        })
    }

    for (const action of ['role', 'remove']) {
        for (const [width, height] of [[1440, 900], [390, 844]]) {
            test(`stale Team ${action} refusal at ${width}px`, async context => {
                const { checkTeamRefusal } = await import('./fixtures/fleet-team.mjs')
                const { origin, account, qaAccess } = await openHub(context)
                await checkTeamRefusal({ context, origin, account, qaAccess, until, action, width, height })
            })
        }
    }

    test('phone tabs center their icons, keep their names and show labels again in the sidebar', async context => {
        const { browser } = await import('./fixtures/fleet-browser.mjs')
        const { origin, account } = await openHub(context)
        const invitation = await account({ action: 'invite', role: 'qa', email: 'qa@example.com' })
        const qa = browser()
        try {
            qa.login(origin, { action: 'accept', secret: invitation.link.split('#')[1], name: 'QA', password: randomBytes(24).toString('hex') })
            qa.run(['set', 'viewport', '390', '844'])
            const builds = '.fleet-tabbar [href$="#builds"]'
            await until('phone tabs', () => qa.evaluate(`!!document.querySelector('${builds}')?.offsetWidth`))
            const tabs = qa.run(['snapshot', '-i', '-s', '.fleet-tabbar'])
            for (const name of ['Devices', 'Sessions', 'Builds', 'Runs', 'Resources']) {
                assert.ok(tabs.includes(`link "${name}"`), `missing accessible tab name: ${name}`)
            }
            qa.run(['click', builds])
            await until('selected Builds tab', () => qa.evaluate(`
                document.querySelector('${builds}')?.ariaCurrent === 'page' &&
                document.getElementById('library-title')?.offsetWidth
            `))
            const iconsOnly = qa.evaluate(`[...document.querySelectorAll('.fleet-tabbar .fleet-link')].every(link => {
                const target = link.getBoundingClientRect()
                const icon = link.querySelector('svg').getBoundingClientRect()
                return target.width >= 44 && target.height >= 48 && icon.width > 0 &&
                    link.querySelector('span').offsetWidth <= 1 &&
                    Math.abs(icon.x + icon.width / 2 - target.x - target.width / 2) < 1 &&
                    Math.abs(icon.y + icon.height / 2 - target.y - target.height / 2) < 1
            })`)
            assert.ok(iconsOnly, 'each phone tab has one centered icon and no visible label')
            qa.run(['set', 'viewport', '768', '1024'])
            await until('Builds label in the sidebar', () => qa.evaluate(`
                document.querySelector('.fleet-nav:not(.fleet-tabbar) [href$="#builds"] span')?.offsetWidth > 1
            `))
        } finally {
            qa.run(['close'])
        }
    })

    test('stale Team proxy errors preserve the mutation result after a failed refresh', async context => {
        const { checkTeamProxyErrors } = await import('./fixtures/fleet-team.mjs')
        const { origin, account } = await openHub(context)
        await checkTeamProxyErrors({ origin, account, until })
    })
}

if (process.env.TETHER_TEST_FLEET_BROWSER === 'dashboard') {
    describe('Loopback dashboard', () => dashboardTests(true))
}

if (process.env.TETHER_TEST_FLEET_BROWSER === '1') {
    dashboardTests(false)

    test('private Watch shows the agent’s screen only to its owner and ends on disconnect', async context => {
        const { browser } = await import('./fixtures/fleet-browser.mjs')
        const { devices, account, qaAccess, captureAgent, assertWatchEnded, origin } = await fleet(context)
        const owner = await qaAccess()
        const invitation = await account({ action: 'invite', email: 'colleague@example.com', role: 'qa' })
        const agent = await captureAgent({ uploadBuild: false, credential: owner.credential, ownerOnly: true })
        const member = browser()
        const other = browser()
        const ended = page => page.evaluate('document.querySelector("#watch-status")?.dataset.state === "ended"')
        try {
            owner.login(member)
            other.login(origin, { action: 'accept', secret: invitation.link.split('#')[1], name: 'Colleague', password: randomBytes(24).toString('hex') })
            const { sessionId, revision } = (await devices()).find(row => row.state === 'booted')
            const hold = await agent.call(sessionId, 'connect_device', { revision })
            assert.equal(hold.watchAudience, 'owner')
            assert.equal(new URL(hold.watchUrl).origin, origin)
            try {
                other.run(['open', hold.watchUrl])
                await until('an ended link for a different member', () => ended(other))
                assert.ok(other.evaluate('document.querySelector("#watch-canvas").hidden'))
                // The administrator cannot view this link either.
                await assertWatchEnded(hold.watchUrl)
                member.run(['open', hold.watchUrl])
                await until('a decoded frame in the owner’s browser', () => member.evaluate(
                    'document.querySelector("#watch-status")?.dataset.state === "live" && !!document.querySelector("#watch-canvas:not([hidden])")?.offsetWidth'))
                assert.ok(ended(other))
            } finally {
                await agent.call(sessionId, 'disconnect_device')
            }
            await until('owner Watch ending with its hold', () => ended(member))
        } finally {
            try { member.run(['close']) } finally { other.run(['close']) }
        }
    })

    test('an offline Mac stops offering devices to browsers, CLI, MCP and parallel flows', async context => {
        const { browser } = await import('./fixtures/fleet-browser.mjs')
        const { origin, account, devices, addDemoMac, stopDemoMac, standalone, captureAgent } = await fleet(context)
        const left = (await devices()).find(row => row.state === 'booted')
        const right = await addDemoMac()
        assert.equal(left.name, 'Fake iPhone')
        assert.ok(left.model && left.model === right.model && left.name === right.name)
        const invoke = await standalone()
        await invoke(['login', origin])
        const { call } = await captureAgent({ uploadBuild: false })
        const pins = rows => rows.map(row => [row.sessionId, row.revision]).sort()
        const listing = async () => {
            const cli = (await invoke(['devices', 'list'])).items
            const mcp = (await call(undefined, 'list_devices')).items
            assert.deepEqual(pins(cli), pins(mcp))
            return cli
        }
        const invitation = await account({ action: 'invite', role: 'qa', email: 'qa@example.com' })
        const qa = browser()
        try {
            qa.login(origin, { action: 'accept', secret: invitation.link.split('#')[1], name: 'QA', password: randomBytes(24).toString('hex') })
            qa.run(['fill', 'input[aria-label="Find devices"]', left.name])
            const dashboard = online => qa.evaluate(`(() => {
                const labels = [...document.querySelectorAll('button[aria-label]')].map(b => b.ariaLabel)
                return labels.includes('Open Fake iPhone on Neighbor') &&
                    labels.includes('Open Fake iPhone on Demo') === ${online}
            })()`)
            await until('both dashboard devices', () => dashboard(true))
            const both = await listing()
            assert.deepEqual(pins(both), pins(await devices()))
            // Keep the tab, the CLI profile and the MCP session across both transitions.
            const restart = await stopDemoMac()
            await until('only the connected device remains on the dashboard', () => dashboard(false))
            const remaining = both.filter(row => row.host === 'Neighbor')
            assert.ok(remaining.some(row => row.sessionId === right.sessionId))
            assert.deepEqual(pins(await listing()), pins(remaining))
            await call(left.sessionId, 'connect_device', { revision: left.revision }, true)
            await invoke(['flow', 'run', 'smoke.yml', '--session', left.sessionId], { expected: 2 })
            const flags = ['--parallel', '1', '--platform', 'ios', '--model', left.model, '--queue-seconds', '5']
            const pending = await invoke(['flow', 'run', 'hold.yml', ...flags], { background: true })
            try {
                await until('automatic flow held only on the live neighbor', async () => {
                    assert.equal(pending.exitCode, null)
                    const rows = (await invoke(['devices', 'list'])).items
                    assert.deepEqual(pins(rows), pins(remaining))
                    return rows.some(row => row.sessionId === right.sessionId && row.busy)
                })
            } finally {
                if (pending.exitCode === null) pending.kill('SIGINT')
                await pending.done
            }
            assert.equal(pending.exitCode, 130)
            await until('cleanup after cancellation', async () => (await listing()).every(row => !row.busy))
            assert.equal((await invoke(['flow', 'run', 'smoke.yml', ...flags])).flows[0].status, 'passed')

            await until('smoke flow cleanup', async () => (await listing()).every(row => !row.busy))
            const fresh = await restart()
            assert.equal(fresh.sessionId, left.sessionId)
            assert.notEqual(fresh.revision, left.revision)
            await until('both devices return without dashboard reload', () => dashboard(true))
            assert.deepEqual(pins(await listing()), pins(await devices()))
            await call(left.sessionId, 'connect_device', { revision: left.revision }, true)
            assert.ok((await devices()).every(row => !row.busy))
            await call(fresh.sessionId, 'connect_device', { revision: fresh.revision })
            await call(fresh.sessionId, 'disconnect_device')
        } finally {
            qa.run(['close'])
        }
    })

    test('browser cold boot retains a marker until the QA session ends', async context => {
        const { checkBrowserBoot } = await import('./fixtures/fleet-browser.mjs')
        const { account, cold, devices, directory, origin } = await fleet(context)
        assert.equal(cold.name, 'Fake iPad')
        const invitation = await account({ action: 'invite', role: 'qa', email: 'qa@example.com' })
        const marker = join(directory, 'daemon', 'FleetShutdown', createHash('sha256').update('FAKE-IPAD').digest('hex'))
        const current = async () => (await devices()).find(row => row.sessionId === cold.sessionId)
        assert.ok(!existsSync(marker))
        await checkBrowserBoot({
            origin, invite: invitation.link.split('#')[1], until,
            active: async () => {
                const row = await current()
                return row?.state === 'booted' && row.busy && existsSync(marker)
            },
            released: async () => {
                const row = await current()
                return row?.state === 'shutdown' && !row.busy && !existsSync(marker)
            },
        })
    })

    test('two browser accounts, an MCP client and queued CI contend without reviving ended sessions', async context => {
        const { browserContention } = await fleet(context)
        await browserContention()
    })
}

if (process.env.TETHER_TEST_RUN_EXPIRY === '1') {
    test('a killed runner releases its device before the independent reporting deadline', { timeout: 260_000 }, async context => {
        const { standalone, origin, cold, devices, read } = await fleet(context)
        const invoke = await standalone()
        await invoke(['login', origin])
        const child = await invoke(['flow', 'run', 'hold.yml', '--session', cold.sessionId], { background: true })
        const target = async () => (await devices()).find(row => row.sessionId === cold.sessionId)
        await until('active device', async () => (await target())?.busy)
        const [run] = (await (await read('runs')).json()).items
        assert.equal(run.status, 'running')
        const detail = async () => (await read('runs/' + run.id)).json()
        // Cross one 30 s heartbeat before killing the real CLI. Check that
        // the original 180 s deadline was extended, then wait for expiry.
        await delay(35_000)
        assert.ok(child.kill('SIGKILL'))
        await child.done
        assert.equal(child.signalCode, 'SIGKILL')
        await until('Mac cleanup', async () => {
            const row = await target()
            return row && !row.busy && row.state === 'shutdown'
        })
        const afterOriginal = (run.createdAt + 195) * 1000
        await delay(Math.max(0, afterOriginal - Date.now()))
        assert.equal((await detail()).status, 'running')
        const final = await until('report expiry', async () => {
            const report = await detail()
            if (report.status === 'aborted') return report
            await delay(1000)
        }, 40)
        assert.equal(final.finishedBy, 'hub')
        assert.equal(final.failureKind, 'environment')
        assert.match(final.errorMessage, /cleanup is unconfirmed/)
    })
}

test('provider device features filter CLI and MCP results on one mixed Mac without claiming a neighbor', async context => {
    const { devices, captureAgent, standalone, origin } = await fleet(context, { mixed: true })
    const invoke = await standalone()
    await invoke(['login', origin])
    const { call } = await captureAgent({ uploadBuild: false })
    const rows = await devices()
    const expected = rows.filter(row => row.kind === 'emulator')
    assert.equal(expected.length, 2)
    assert.equal(rows.filter(row => row.kind === 'simulator').length, 2)
    const apple = rows.find(row => row.kind === 'simulator' && row.state === 'booted')
    const before = rows.map(row => [row.sessionId, row.revision, row.busy, row.state])
    const capabilities = 'emulator_events,ui_tree,logs'
    const filtered = await invoke(['devices', 'list', '--capabilities', capabilities])
    const mcp = await call(undefined, 'list_devices', { capabilities })
    const pins = items => items.map(({sessionId, revision}) => [sessionId, revision]).sort()
    assert.deepEqual(pins(filtered.items), pins(expected))
    assert.deepEqual(pins(mcp.items), pins(expected))
    assert.deepEqual((await call(undefined, 'list_devices', { platform: 'ios', capabilities })).items, [])
    assert.deepEqual((await invoke(['devices', 'list', '--capabilities', 'foldable'])).items, [])
    await invoke(['flow', 'run', 'flows', '--session', apple.sessionId, '--capabilities', capabilities], { expected: 2 })
    assert.deepEqual((await devices()).map(row => [row.sessionId, row.revision, row.busy, row.state]), before)
    const chosen = mcp.items.find(row => row.state === 'booted')
    await call(chosen.sessionId, 'connect_device', { revision: chosen.revision })
    try {
        const listing = await devices()
        assert.deepEqual(listing.filter(row => row.busy).map(row => row.sessionId), [chosen.sessionId])
    } finally {
        await call(chosen.sessionId, 'disconnect_device')
    }
    await until('matched device released', async () => !(await devices()).some(row => row.busy))
})

test('standalone CLI uses the hub exclusively, separates scopes and records a parallel run', async context => {
    const { standalone, origin, cold, devices, report, read } = await fleet(context)
    const invoke = await standalone()
    assert.equal((await invoke(['login', origin])).origin, origin)
    const list = await invoke(['devices', 'list'])
    assert.ok(list.items.some(item => item.sessionId === cold.sessionId))
    assert.match(await invoke(['devices', 'list'], { write: true, expected: 10 }), /403/)
    const upload = ['builds', 'upload', 'Notes.app.zip', '--label', 'smoke', '--comment', 'Test run']
    assert.match(await invoke(upload, { expected: 10 }), /403/)
    const build = await invoke(upload, { write: true })
    assert.equal(build.bundle_id, 'com.example.Notes')
    const builds = await invoke(['builds', 'list', '--platform', 'ios', '--app-id', String(build.app_id)])
    assert.deepEqual(builds.items.map(item => item.version_label), ['smoke'])
    const result = await invoke(['flow', 'run', 'flows', '--build', String(build.id), '--no-install', '--parallel', '2', '--junit', 'report.xml'])
    assert.deepEqual(result.flows.map(flow => flow.file), ['flows/first.yaml', 'flows/second.yml'])
    assert.ok(result.flows.every(flow => flow.status === 'passed'))
    assert.match(report(), /tests="2"/)
    await until('released devices', async () => (await devices()).every(item => !item.busy))
    const runs = await invoke(['runs', 'list', '--build', String(build.id), '--status', 'passed'])
    assert.deepEqual(runs.items.map(run => run.passed), [2])
    assert.match(runs.items[0].client, /^tether-fleet\//)
    const detail = await (await read(`runs/${runs.items[0].id}`)).json()
    assert.ok(detail.flows.every(flow => flow.video === null))
    assert.equal((await invoke(['logout'])).ok, true)
    assert.match(await invoke(['devices', 'list'], { expected: 2 }), /TETHER_HUB_URL/)
})

for (const android of [false, true]) {
    test(`standalone shares a silent ${android ? 'emulator' : 'simulator'} flow video with timed steps`, async context => {
        const { standalone, origin, cold, read } = await fleet(context, { android })
        const invoke = await standalone()
        await invoke(['login', origin])
        const settings = await (await read('settings')).json()
        if (settings.video_effective_cap_bytes < 1024 * 1024) return context.skip('disk reserve')
        const result = await invoke(['flow', 'run', 'video.yml', 'smoke.yml', '--session', cold.sessionId,
            '--share-video', ...(android ? ['--share-live'] : ['--share-screenshots'])])
        assert.deepEqual(result.flows.map(flow => flow.status), ['passed', 'passed'])
        const [run] = (await invoke(['runs', 'list'])).items
        const detail = await (await read(`runs/${run.id}`)).json()
        assert.ok(detail.flows.every(flow => flow.hasScreenshot === !android))
        assert.equal(detail.flows[1].video?.endReason, 'done')
        const second = await (await read(`runs/${run.id}/flows/1/video/index`)).json()
        assert.equal(second.meta.stepStartsMs.length, 1)
        assert.deepEqual(second.meta.gestures, [])
        const clip = detail.flows[0].video
        assert.equal(clip?.endReason, 'done')
        assert.equal(clip.ended, true)
        const path = `runs/${run.id}/flows/0/video`
        const index = await (await read(`${path}/index`)).json()
        assert.deepEqual(index.gaps, [])
        assert.equal(index.meta.stepStartsMs.length, 2)
        assert.ok(index.meta.stepStartsMs[0] <= index.meta.stepStartsMs[1])
        assert.equal(index.meta.gestures.length, 1)
        assert.ok(!JSON.stringify(index.meta).includes('MissingExample'))
        const movie = Buffer.from(await (await read(path)).arrayBuffer())
        assert.equal(movie.length, clip.bytes)
        assert.equal(movie.toString('ascii', 4, 8), 'ftyp')
        assert.ok(movie.includes('avc1') && movie.includes('moov') && movie.includes('mdat'))
        assert.ok(!movie.includes('soun'))
    })
}

for (const [expected, videoSettings] of [
    [1280, {}],
    [768, { TETHER_IOS_MAX_SIZE: '769', TETHER_MAX_SIZE: '1024', TETHER_MAX_SIZE_LAN: '480' }],
]) {
    test(`an authenticated MCP viewer receives a ${expected}px picture directly from the demo Mac`, async context => {
        const { devices, captureAgent, watchFrame } = await fleet(context, { videoSettings })
        const phone = (await devices()).find(device => device.kind === 'simulator' && device.state === 'booted')
        const { call } = await captureAgent()
        const session = await call(phone.sessionId, 'connect_device')
        try {
            assert.equal(await watchFrame(session.watchUrl), expected)
        } finally {
            await call(phone.sessionId, 'disconnect_device')
        }
    })
}

test('a replacement QA member can link its own device Watch to a live report', async context => {
    const { switchToQA, devices, recordedFlow, read, watchFrame, origin } = await fleet(context)
    await switchToQA()
    const row = (await devices()).find(device => device.state === 'booted')
    const child = await recordedFlow('hold.yml', '--session', row.sessionId, '--share-live')
    const live = await until('QA Watch linked', async () => {
        assert.equal(child.exitCode, null)
        assert.ok(!child.errors.includes('live view not linked to the run'), 'Watch owner mismatch')
        const [run] = (await (await read('runs')).json()).items
        if (!run) return
        const detail = await (await read('runs/' + run.id)).json()
        if (detail.watchSessionIds?.length) return detail
    })
    assert.equal(live.watchSessionIds.length, 1)
    assert.ok(await watchFrame(origin + '/watch#' + live.watchSessionIds[0]) > 0)
    assert.ok(child.kill('SIGINT'))
    await until('QA flow cancellation', () => child.exitCode !== null || child.signalCode !== null)
    await child.done
    const finished = await (await read('runs/' + live.id)).json()
    assert.equal(finished.status, 'aborted')
    assert.equal(finished.watchSessionIds, undefined)
})

test('pool lifetime ends a live Watch and fences the expired agent from its successor', async context => {
    const { devices, checkExpiry } = await fleet(context, { leaseLimit: 4 })
    await checkExpiry((await devices()).find(device => device.state === 'booted'))
})

test('pool lifetime interrupts an active flow as an environment failure', async context => {
    const { devices, recordedFlow, finish, read, report } = await fleet(context, { leaseLimit: 3 })
    const row = (await devices()).find(device => device.state === 'booted')
    const child = await recordedFlow('hold.yml', '--session', row.sessionId, '--junit', 'report.xml')
    await until('live flow hold', async () => (await devices()).some(device =>
        device.sessionId === row.sessionId && device.busy))
    const flows = await finish(child, 2, row, 'booted')
    assert.equal(flows.length, 1)
    assert.equal(flows[0].problem.kind, 'environment')
    const result = JSON.parse(child.output)
    assert.equal(result.release_unconfirmed, true)
    assert.match(report(), /<testcase name="Fleet device release"/)
    const run = await (await read('runs/' + result.run_id)).json()
    assert.equal(run.status, 'aborted')
    assert.equal(run.failureKind, 'environment')
    assert.equal(run.finishedBy, 'client')
    assert.match(run.errorMessage, /release was not confirmed/)
})

test('hub process loss fences the prior owner and generation on the surviving Mac', async context => {
    const { devices, recoverHub } = await fleet(context)
    await recoverHub((await devices()).find(row => row.state === 'booted'))
})

test('simultaneous pinned claims recover after killing the winning MCP process', async context => {
    const { devices, raceClaims } = await fleet(context)
    await raceClaims((await devices()).find(row => row.state === 'booted'))
})

if (process.env.TETHER_TEST_JOURNAL_FULL === '1') {
    test('full shutdown journal refuses a cold boot and recovers after restart', async context => {
        const { withJournalVolume } = await import('./fixtures/fleet-storage.mjs')
        await withJournalVolume(async (demoState, pressure) => {
            await context.test('cold start under APFS pressure', async child => {
                const { devices, cold, stopDemoMac, run, finish } = await fleet(child, { demoState })
                assert.equal(cold.name, 'Fake iPad')
                const tablet = async () => (await devices()).find(row => row.sessionId === cold.sessionId)
                const journal = join(demoState, 'FleetShutdown')
                await pressure(async () => {
                    const attempt = run('smoke.yml', '--session', cold.sessionId)
                    const flows = await finish(attempt, 2, cold, 'unavailable')
                    assert.equal(flows.length, 1)
                    assert.equal(flows[0].problem.kind, 'environment')
                    assert.equal(flows[0].problem.message, 'The Mac could not record this start. Check Fleet storage before retrying.')
                    assert.deepEqual(flows[0].steps, [])
                    assert.deepEqual(readdirSync(journal), [])
                })
                assert.equal((await tablet()).state, 'unavailable')
                const restart = await stopDemoMac()
                await restart()
                const restored = await tablet()
                assert.notEqual(restored.revision, cold.revision)
                assert.equal(restored.state, 'shutdown')
                const flows = await finish(run('smoke.yml', '--session', cold.sessionId), 0)
                assert.equal(flows[0].status, 'passed')
                assert.deepEqual(readdirSync(journal), [])
            })
        })
    })
}

test('a shared shutdown marker blocks only its device through Mac restart until operator recovery', async context => {
    const { directory, devices, cold, stopDemoMac, captureAgent, run, finish } = await fleet(context)
    assert.equal(cold.name, 'Fake iPad')
    const tablet = async () => (await devices()).find(row => row.sessionId === cold.sessionId)
    // Seed only the interrupted shutdown record. The Swift exit test covers its creation during SIGKILL.
    const restart = await stopDemoMac()
    const marker = join(directory, 'daemon', 'FleetShutdown', createHash('sha256').update('FAKE-IPAD').digest('hex'))
    mkdirSync(marker, { mode: 0o700 })
    const phone = await restart()
    const blocked = await tablet()
    assert.equal(blocked.state, 'unavailable')
    assert.notEqual(blocked.revision, cold.revision)
    const pinned = run('smoke.yml', '--session', blocked.sessionId)
    await finish(pinned, 2, blocked, 'unavailable')
    assert.match(pinned.output, /no matching fleet device available/)
    const { call } = await captureAgent({ uploadBuild: false })
    assert.match(await call(blocked.sessionId, 'connect_device', { revision: blocked.revision }, true), /already in use/)
    await call(phone.sessionId, 'connect_device', { revision: phone.revision })
    await call(phone.sessionId, 'query_ui_tree')
    await call(phone.sessionId, 'disconnect_device')
    assert.equal((await tablet()).state, 'unavailable')

    const recover = await stopDemoMac()
    rmdirSync(marker)
    await recover()
    const restored = await tablet()
    assert.equal(restored.state, 'shutdown')
    assert.notEqual(restored.revision, blocked.revision)
    await call(restored.sessionId, 'connect_device', { revision: blocked.revision }, true)
    const flows = await finish(run('smoke.yml', '--session', restored.sessionId), 0)
    assert.equal(flows[0].status, 'passed')
    await until('confirmed shutdown after recovery', async () => {
        const row = await tablet()
        return row?.state === 'shutdown' && !row.busy && !existsSync(marker)
    })
})

test('reconnecting a Mac fences old MCP actions and preserves its neighbor', async context => {
    const { devices, captureAgent, addDemoMac, stopDemoMac } = await fleet(context)
    const left = (await devices()).find(row => row.state === 'booted')
    assert.equal(left.host, 'Demo')
    const right = await addDemoMac()
    const [old, neighbor, next] = await Promise.all(Array.from({ length: 3 }, () => captureAgent({ uploadBuild: false })))
    await old.call(left.sessionId, 'connect_device', { revision: left.revision })
    await neighbor.call(right.sessionId, 'connect_device', { revision: right.revision })
    const restart = await stopDemoMac()
    await neighbor.call(right.sessionId, 'query_ui_tree')
    const fresh = await restart()
    assert.equal(fresh.sessionId, left.sessionId)
    assert.notEqual(fresh.revision, left.revision)
    await next.call(left.sessionId, 'connect_device', { revision: left.revision }, true)
    await next.call(fresh.sessionId, 'connect_device', { revision: fresh.revision })
    await old.call(left.sessionId, 'query_ui_tree', {}, true)
    await next.call(fresh.sessionId, 'query_ui_tree')
    await neighbor.call(right.sessionId, 'query_ui_tree')
    await next.call(fresh.sessionId, 'disconnect_device')
    await neighbor.call(right.sessionId, 'disconnect_device')
    await until('both Macs released', async () => {
        const rows = await devices()
        return [fresh, right].every(target => rows.some(row =>
            row.sessionId === target.sessionId && row.revision === target.revision && !row.busy))
    })
})

test('MCP warm routing needs explicit alternatives and preserves the primary by default', async context => {
    const { devices, cold, captureAgent, addDemoMac } = await fleet(context)
    const warm = await addDemoMac()
    assert.equal(warm.state, 'booted')
    const { call } = await captureAgent({ uploadBuild: false })
    const options = { revision: cold.revision, waitSeconds: 5,
        alternatives: [{ sessionId: warm.sessionId, revision: warm.revision }] }
    for (const [policy, expected] of [[{ routing: 'warm' }, warm], [{}, cold]]) {
        const granted = await call(cold.sessionId, 'connect_device', { ...options, ...policy })
        assert.equal(granted.sessionId, expected.sessionId)
        const inventory = await devices()
        assert.deepEqual(inventory.filter(row => row.busy).map(row => row.sessionId), [expected.sessionId])
        assert.equal(inventory.find(row => row.sessionId === cold.sessionId).state, 'shutdown')
        await call(expected.sessionId, 'disconnect_device')
        await until('one reservation released', async () => !(await devices()).some(row => row.busy))
    }
})

test('one MCP queue request takes only the first released candidate across two Macs', async context => {
    const { devices, captureAgent, addDemoMac } = await fleet(context)
    const left = (await devices()).find(row => row.state === 'booted')
    const right = await addDemoMac()
    const [first, second, next] = await Promise.all(Array.from({ length: 3 }, () => captureAgent({ uploadBuild: false })))
    await first.call(left.sessionId, 'connect_device', { revision: left.revision })
    await second.call(right.sessionId, 'connect_device', { revision: right.revision })
    const options = { revision: left.revision, waitSeconds: 5,
        alternatives: [{ sessionId: right.sessionId, revision: right.revision }] }
    const waiting = next.call(left.sessionId, 'connect_device', options)
    await delay(150)
    await second.call(right.sessionId, 'disconnect_device')
    assert.equal((await waiting).sessionId, right.sessionId)
    await first.call(left.sessionId, 'disconnect_device')
    await until('losing ticket removed', async () => (await devices()).some(row => row.sessionId === left.sessionId && !row.busy))
    await first.call(left.sessionId, 'connect_device', { revision: left.revision })
    await next.call(right.sessionId, 'disconnect_device')
    await first.call(left.sessionId, 'disconnect_device')
})

test('MCP queue recovers a saturated alternative after sibling token revocation', async context => {
    const { devices, captureAgent, addDemoMac, account, tokenID } = await fleet(context)
    const left = (await devices()).find(row => row.state === 'booted')
    const right = await addDemoMac()
    const credential = await account({ action: 'token', name: 'Burst', host: false, write: false, devices: true })
    const id = await tokenID('Burst')
    const [first, second, next, ...burst] = await Promise.all(Array.from({ length: 8 }, (_, i) =>
        captureAgent({ uploadBuild: false, credential: i < 3 ? undefined : credential })))
    await first.call(left.sessionId, 'connect_device', { revision: left.revision })
    await second.call(right.sessionId, 'connect_device', { revision: right.revision })
    // The fifth refusal proves four active tickets on the left Mac.
    const claims = burst.map(client => client.call(left.sessionId, 'connect_device',
        { revision: left.revision, waitSeconds: 10 }, true))
    const drained = Promise.allSettled(claims)
    assert.match(await Promise.race(claims), /queue is full/)
    const waiting = next.call(right.sessionId, 'connect_device', { revision: right.revision, waitSeconds: 6,
        alternatives: [{ sessionId: left.sessionId, revision: left.revision }] })
        .then(result => ({ result }), error => ({ error }))
    await delay(150)
    await account({ action: 'revoke', id })
    const replies = await drained
    assert.ok(replies.every(reply => reply.status === 'fulfilled' && !reply.value.includes('queue wait expired')))
    assert.equal(replies.filter(reply => reply.value.includes('queue is full')).length, 1)
    await first.call(left.sessionId, 'disconnect_device')
    const { result, error } = await waiting
    if (error) throw error
    assert.equal(result.sessionId, left.sessionId)
    assert.ok((await devices()).find(row => row.sessionId === right.sessionId)?.busy)
    await second.call(right.sessionId, 'disconnect_device')
    await next.call(left.sessionId, 'disconnect_device')
    await until('no leftover tickets', async () => {
        const rows = await devices()
        return [left, right].every(target => rows.some(row => row.sessionId === target.sessionId && !row.busy))
    })
})

test('two accounts keep making progress through repeated grants on two demo Macs', async context => {
    const { devices, captureAgent, addDemoMac, qaAccess } = await fleet(context)
    const targets = [(await devices()).find(row => row.state === 'booted'), await addDemoMac()]
    const qa = await qaAccess()
    const clients = await Promise.all(Array.from({ length: 6 }, (_, i) =>
        captureAgent({ uploadBuild: false, credential: i % 2 ? qa.credential : undefined })))
    const connect = (i, target, fields = {}) =>
        clients[i].call(target.sessionId, 'connect_device', { revision: target.revision, ...fields })
    const owners = [0, 1]
    await Promise.all(targets.map((target, i) => connect(i, target)))
    const pending = new Map()
    const wins = clients.map(() => 0)
    const joined = clients.map(() => 0)
    let longest = 0
    const enqueue = (i, turn) => {
        joined[i] = turn
        assert.ok(!pending.has(i) && !owners.includes(i))
        const [left, right] = targets
        pending.set(i, connect(i, left, { waitSeconds: 8,
            alternatives: [{ sessionId: right.sessionId, revision: right.revision }] })
            .then(result => ({ i, result }), error => ({ i, error })))
    }
    for (let i = 2; i < clients.length; i++) enqueue(i, 0)
    // Maintain four competing requests until the last four handoffs.
    // Drain all waiters so a leaked or starved ticket fails the test.
    for (let turn = 0; turn < 48; turn++) {
        const slot = turn % targets.length
        const { sessionId } = targets[slot]
        const old = owners[slot]
        await clients[old].call(sessionId, 'disconnect_device')
        const { i, result, error } = await Promise.race(pending.values())
        if (error) throw error
        assert.equal(result.sessionId, sessionId)
        pending.delete(i)
        owners[slot] = i
        wins[i]++
        longest = Math.max(longest, turn + 1 - joined[i])
        if (turn < 44) enqueue(old, turn + 1)
        await clients[i].call(sessionId, 'query_ui_tree')
    }
    assert.equal(pending.size, 0)
    context.diagnostic('Grants per client, alternating admin and QA: ' + wins.join(', '))
    context.diagnostic('Longest wait including winning grant: ' + longest)
    assert.ok(wins.every(count => count > 0))
    // Allow scheduling jitter, but no request should sit out half the test.
    assert.ok(longest < 24)
    await Promise.all(targets.map(({ sessionId }, i) => clients[owners[i]].call(sessionId, 'disconnect_device')))
    await until('both queues empty', async () => {
        const rows = await devices()
        return targets.every(target => rows.some(row => row.sessionId === target.sessionId && !row.busy))
    })
})

test('parallel flow queue respects model, competing claims and pinned targets', async context => {
    const { devices, captureAgent, addDemoMac, run, finish } = await fleet(context)
    const left = (await devices()).find(row => row.state === 'booted')
    const right = await addDemoMac()
    assert.ok(left.model)
    assert.equal(left.model, right.model)
    const [first, second] = await Promise.all([captureAgent(), captureAgent({ uploadBuild: false })])
    await first.call(left.sessionId, 'connect_device', { revision: left.revision })
    await second.call(right.sessionId, 'connect_device', { revision: right.revision })
    const pinned = run('smoke.yml', '--session', left.sessionId, '--queue-seconds', '2')
    await pinned.done
    assert.notEqual(pinned.exitCode, 0)
    assert.match(pinned.output + pinned.errors, /queue-seconds requires --parallel/)
    const args = ['smoke.yml', '--parallel', '1', '--platform', 'ios', '--model', left.model, '--queue-seconds']
    for (const flags of [['0'], ['3601'], ['1.5'], ['2', '--admission-timeout', '1'], ['2', '--queue-seconds', '2']]) {
        const invalid = run(...args, ...flags)
        await invalid.done
        assert.notEqual(invalid.exitCode, 0)
        assert.match(invalid.output + invalid.errors, /queue-seconds/)
    }
    // The command allows an hour. This hub allows what its settings say.
    const long = run(...args, '301')
    await long.done
    assert.equal(long.exitCode, 2, long.errors)
    assert.match(long.errors, /This hub lets a request wait 5m at most/)
    const expired = run(...args, '1')
    await expired.done
    assert.equal(expired.exitCode, 2, expired.errors)
    assert.match(expired.output + expired.errors, /admission timed out/)
    const cancelled = run(...args, '10')
    await delay(300)
    assert.equal(cancelled.exitCode, null)
    cancelled.kill('SIGINT')
    await cancelled.done
    assert.equal(cancelled.exitCode, 130)
    const job = run(...args, '5')
    await delay(200)
    assert.equal(job.exitCode, null, job.errors)
    await second.call(right.sessionId, 'disconnect_device')
    const flows = await finish(job, 0, right, 'booted')
    assert.equal(flows[0].status, 'passed')
    assert.ok((await devices()).find(row => row.sessionId === left.sessionId).busy)
    await first.call(left.sessionId, 'disconnect_device')
})

test('two waiting workers can use both devices freed on one Mac', async context => {
    const { devices, captureAgent, addDemoMac, recordedFlow, read } = await fleet(context)
    const neighbor = await addDemoMac()
    const rows = (await devices()).filter(row => row.kind === 'simulator' && !row.hidden)
    assert.equal(rows.length, 4)
    const owners = await Promise.all(rows.map(async row => {
        const owner = await captureAgent({ uploadBuild: false })
        await owner.call(row.sessionId, 'connect_device', { revision: row.revision })
        return { row, release: () => owner.call(row.sessionId, 'disconnect_device') }
    }))
    const onNeighbor = owners.filter(({ row }) => row.host === neighbor.host)
    assert.equal(onNeighbor.length, 2)
    await until('both hosts fully booked', async () => (await devices()).filter(row => row.busy).length === 4)
    const job = await recordedFlow('hold.yml', 'hold.yml', '--parallel', '2', '--platform', 'ios',
        '--queue-seconds', '2', '--share-live')
    await until('parallel run registered', async () => (await (await read('runs')).json()).items.length === 1)
    await delay(200)
    assert.equal(job.exitCode, null, job.errors)
    await Promise.all(onNeighbor.map(owner => owner.release()))
    await until('two live workers on a single available Mac', async () => {
        assert.equal(job.exitCode, null, job.errors)
        const [run] = (await (await read('runs')).json()).items
        const detail = await (await read('runs/' + run.id)).json()
        return detail.watchSessionIds?.length === 2 && detail.flows.filter(f => f.status === 'running').length === 2
    }, 65)
    assert.ok(job.kill('SIGINT'))
    await job.done
    assert.equal(job.exitCode, 130)
    await until('only the two original owners left', async () => {
        const active = (await devices()).filter(row => row.busy)
        return active.length === 2 && active.every(row => row.host !== neighbor.host)
    })
    await Promise.all(owners.filter(({ row }) => row.host !== neighbor.host).map(owner => owner.release()))
})

test('parallel workers can adopt an unused queue alternative after a sibling wins', async context => {
    const { devices, captureAgent, addDemoMac, recordedFlow, read } = await fleet(context)
    const idle = (await devices()).find(row => row.state === 'booted')
    assert.ok(idle.model)
    const owners = []
    for (const number of [1, 2]) {
        const row = await addDemoMac(number)
        assert.equal(row.model, idle.model)
        const owner = await captureAgent({ uploadBuild: false })
        await owner.call(row.sessionId, 'connect_device', { revision: row.revision })
        owners.push({ row, owner })
    }
    const [released, held] = owners
    const earlier = await captureAgent({ uploadBuild: false })
    const waiting = earlier.call(released.row.sessionId, 'connect_device', {
        revision: released.row.revision, waitSeconds: 15,
    }).then(result => result, error => ({ error }))
    await delay(200)
    // The first worker gets the idle device. Its other choice is initially
    // excluded from the sibling's discovery, but neither busy device was claimed.
    const job = await recordedFlow('hold.yml', 'hold.yml', '--parallel', '2', '--platform', 'ios',
        '--model', idle.model, '--queue-seconds', '15', '--share-live')
    const running = async count => {
        assert.equal(job.exitCode, null, job.errors)
        const [run] = (await (await read('runs')).json()).items
        if (!run) return false
        const detail = await (await read('runs/' + run.id)).json()
        return detail.watchSessionIds?.length === count
            && detail.flows.filter(flow => flow.status === 'running').length === count
    }
    await until('first worker running', () => running(1))
    await until('unused alternative returned to sibling discovery', () => job.errors.includes('added a queue candidate'), 65)
    await released.owner.call(released.row.sessionId, 'disconnect_device')
    const granted = await waiting
    if (granted.error) throw granted.error
    assert.equal(granted.sessionId, released.row.sessionId)
    assert.ok(await running(1), 'a later worker must not bypass the earlier ticket')
    await earlier.call(released.row.sessionId, 'disconnect_device')
    await until('both workers running', () => running(2))
    assert.ok(job.kill('SIGINT'))
    await until('parallel cancellation', () => job.exitCode !== null || job.signalCode !== null)
    await job.done
    assert.equal(job.exitCode, 130)
    await until('only the independent owner remains', async () => {
        const rows = await devices()
        return [idle, released.row].every(row => rows.find(device => device.sessionId === row.sessionId)?.busy === false)
            && rows.find(device => device.sessionId === held.row.sessionId)?.busy
    })
    await held.owner.call(held.row.sessionId, 'disconnect_device')
})

test('automatic queue adds a new Mac while the original owner stays connected', async context => {
    const { devices, captureAgent, addDemoMac, run, finish } = await fleet(context)
    const left = (await devices()).find(row => row.state === 'booted')
    assert.ok(left.model)
    const owner = await captureAgent({ uploadBuild: false })
    await owner.call(left.sessionId, 'connect_device', { revision: left.revision })
    const job = run('smoke.yml', '--parallel', '1', '--platform', 'ios',
        '--model', left.model, '--queue-seconds', '10')
    await delay(600)
    assert.equal(job.exitCode, null, job.errors)
    const right = await addDemoMac()
    assert.equal(left.model, right.model)
    const flows = await finish(job, 0, right, 'booted')
    assert.equal(flows[0].status, 'passed')
    assert.match(job.errors, /added a queue candidate/)
    assert.doesNotMatch(job.errors, /queue targets changed/)
    assert.ok((await devices()).find(row => row.sessionId === left.sessionId).busy)
    await owner.call(left.sessionId, 'disconnect_device')
})

for (const busy of [false, true]) {
    test(`a full automatic queue can use a fifth Mac ${busy ? 'after release' : 'on arrival'} without displacing four owners`, async context => {
        const { devices, captureAgent, addDemoMac, run, finish } = await fleet(context)
        const original = (await devices()).find(row => row.state === 'booted')
        assert.ok(original.model)
        const owners = []
        for (let i = 0; i < 4; i++) {
            const row = i ? await addDemoMac(i) : original
            assert.equal(row.model, original.model)
            const owner = await captureAgent({ uploadBuild: false })
            await owner.call(row.sessionId, 'connect_device', { revision: row.revision })
            owners.push({ owner, row })
        }
        const job = run('smoke.yml', '--parallel', '1', '--platform', 'ios',
            '--model', original.model, '--queue-seconds', '10')
        await delay(600)
        assert.equal(job.exitCode, null)
        const fifth = await addDemoMac(4)
        if (busy) {
            const owner = await captureAgent({ uploadBuild: false })
            await owner.call(fifth.sessionId, 'connect_device', { revision: fifth.revision })
            await delay(2600)
            assert.equal(job.exitCode, null)
            assert.doesNotMatch(job.errors, /added a queue candidate/)
            await owner.call(fifth.sessionId, 'disconnect_device')
        }
        const flows = await finish(job, 0, fifth, 'booted')
        assert.equal(flows[0].status, 'passed')
        assert.match(job.errors, /added a queue candidate/)
        assert.doesNotMatch(job.errors, /queue targets changed/)
        for (const { owner, row } of owners) {
            assert.ok((await devices()).find(item => item.sessionId === row.sessionId).busy)
            await owner.call(row.sessionId, 'disconnect_device')
        }
    })
}

test('standalone queue retains its original ticket through an empty refresh', async context => {
    const { devices, captureAgent, standalone, origin, finish } = await fleet(context)
    const invoke = await standalone()
    await invoke(['login', origin])
    const left = (await devices()).find(row => row.state === 'booted')
    assert.ok(left.model)
    const owner = await captureAgent({ uploadBuild: false })
    await owner.call(left.sessionId, 'connect_device', { revision: left.revision })
    const job = await invoke(['flow', 'run', 'smoke.yml', '--parallel', '1', '--platform', 'ios',
        '--model', left.model, '--queue-seconds', '10'], { background: true })
    await delay(3000)
    assert.equal(job.exitCode, null, job.errors)
    await owner.call(left.sessionId, 'disconnect_device')
    const flows = await finish(job, 0, left, 'booted')
    assert.equal(flows[0].status, 'passed')
    assert.doesNotMatch(job.errors, /added a queue candidate|queue targets changed/)
})

test('automatic flow queue rediscovers after losing every ticket before dispatch', async context => {
    const { devices, captureAgent, stopDemoMac, run, finish } = await fleet(context)
    const target = (await devices()).find(row => row.state === 'booted')
    assert.ok(target.model)
    const owner = await captureAgent({ uploadBuild: false })
    await owner.call(target.sessionId, 'connect_device', { revision: target.revision })
    const queue = seconds => run('smoke.yml', '--platform', 'ios', '--parallel', '1',
        '--model', target.model, '--queue-seconds', String(seconds))
    const job = queue(10)
    const cancelled = queue(10)
    const expired = queue(3)
    await delay(500)
    const restart = await stopDemoMac()
    for (const child of [job, cancelled, expired]) {
        await until('hub confirmation of lost tickets', () =>
            child.exitCode !== null || child.errors.includes('queue targets changed'))
        assert.equal(child.exitCode, null, child.errors)
    }
    assert.ok(cancelled.kill('SIGINT'))
    await cancelled.done
    assert.equal(cancelled.exitCode, 130)
    await expired.done
    assert.equal(expired.exitCode, 2)
    assert.match(expired.errors, /admission timed out/)
    assert.equal(job.exitCode, null)
    const fresh = await restart()
    assert.equal(fresh.sessionId, target.sessionId)
    assert.notEqual(fresh.revision, target.revision)
    const flows = await finish(job, 0, fresh, 'booted')
    assert.equal(flows[0].status, 'passed')
    assert.equal(job.errors.match(/queue targets changed/g)?.length, 1)
})

test('queued flow waits through an empty inventory before claiming a fresh worker', async context => {
    const { stopDemoMac, run, finish } = await fleet(context)
    const restart = await stopDemoMac()
    const args = ['smoke.yml', '--parallel', '1', '--platform', 'ios']
    const immediate = run(...args)
    await immediate.done
    assert.equal(immediate.exitCode, 2)
    assert.match(immediate.output + immediate.errors, /no matching fleet device/)
    const expired = run(...args, '--queue-seconds', '1')
    await expired.done
    assert.equal(expired.exitCode, 2)
    assert.match(expired.output + expired.errors, /admission timed out/)
    const cancelled = run(...args, '--queue-seconds', '10')
    await delay(350)
    assert.ok(cancelled.kill('SIGINT'))
    await cancelled.done
    assert.equal(cancelled.exitCode, 130)
    const job = run(...args, '--queue-seconds', '8')
    await delay(700)
    assert.equal(job.exitCode, null)
    const fresh = await restart()
    const flows = await finish(job, 0, fresh, 'booted')
    assert.equal(flows[0].status, 'passed')
})

test('queued flow uses the cold device selected by the hub and releases it', async context => {
    const { cold, run, finish } = await fleet(context)
    assert.ok(cold.model)
    const flows = await finish(run('smoke.yml', '--parallel', '1', '--platform', 'ios',
        '--model', cold.model, '--queue-seconds', '5'), 0)
    assert.equal(flows[0].status, 'passed')
})

test('MCP queue expires without stealing and grants a waiting owner after release', async context => {
    const { devices, captureAgent } = await fleet(context)
    const { sessionId, revision } = (await devices()).find(row => row.state === 'booted')
    const first = await captureAgent({ uploadBuild: false })
    const next = await captureAgent({ uploadBuild: false })
    await first.call(sessionId, 'connect_device', { revision })
    assert.match(await next.call(sessionId, 'connect_device', { revision, waitSeconds: 1 }, true), /queue wait expired/)
    const waiting = next.call(sessionId, 'connect_device', { revision, waitSeconds: 8 })
    await delay(100)
    await first.call(sessionId, 'disconnect_device')
    assert.equal((await waiting).sessionId, sessionId)
    assert.match(await first.call(sessionId, 'connect_device', { revision }, true), /already in use/)
    await next.call(sessionId, 'disconnect_device')
    await until('final queue release', async () => (await devices()).some(row => row.sessionId === sessionId && !row.busy))
})

test('revoking one token retires its Watch and cancels its queued claims without disabling a sibling token', async context => {
    const { account, tokenID, assertWatchEnded, devices, captureAgent, watchFrame } = await fleet(context)
    const { sessionId, revision } = (await devices()).find(row => row.state === 'booted')
    const credential = await account({ action: 'token', name: 'Temporary', host: false, write: false, devices: true })
    const id = await tokenID('Temporary')
    const next = await captureAgent({ uploadBuild: false })
    const [owner, ...waiters] = await Promise.all(Array.from({ length: 6 }, () =>
        captureAgent({ uploadBuild: false, credential })))
    const current = await owner.call(sessionId, 'connect_device', { revision })
    assert.ok(await watchFrame(current.watchUrl))
    // The fifth refusal proves four outstanding tickets before revocation.
    const claims = waiters.map(client =>
        client.call(sessionId, 'connect_device', { revision, waitSeconds: 10 }, true))
    const results = Promise.allSettled(claims)
    assert.match(await Promise.race(claims), /queue is full/)
    const start = performance.now()
    await account({ action: 'revoke', id })
    const replies = await results
    assert.ok(performance.now() - start < 8000, 'queued clients waited for timeout')
    assert.ok(replies.every(reply => reply.status === 'fulfilled' && !reply.value.includes('queue wait expired')))
    assert.equal(replies.filter(reply => reply.value.includes('queue is full')).length, 1)
    await until('revoked holder release', async () => (await devices()).some(row =>
        row.sessionId === sessionId && !row.busy))
    await assertWatchEnded(current.watchUrl)
    const successor = await next.call(sessionId, 'connect_device', { revision })
    await owner.call(sessionId, 'query_ui_tree', {}, true)
    assert.ok(await watchFrame(successor.watchUrl))
    await next.call(sessionId, 'disconnect_device')
})

test('demotion ends QA control and restoring the role cannot revive its old token', async context => {
    const { qaAccess, devices, captureAgent, watchFrame, assertWatchEnded } = await fleet(context)
    const { sessionId, revision } = (await devices()).find(row => row.state === 'booted')
    const qa = await qaAccess()
    const owner = await captureAgent({ uploadBuild: false, credential: qa.credential })
    const active = await owner.call(sessionId, 'connect_device', { revision })
    assert.ok(await watchFrame(active.watchUrl))
    await qa.role('viewer')
    await qa.denied()
    await until('demoted QA release', async () => (await devices()).some(row =>
        row.sessionId === sessionId && !row.busy))
    await assertWatchEnded(active.watchUrl)
    await qa.role('qa')
    await qa.denied()
    const next = await captureAgent({ uploadBuild: false, credential: await qa.replace() })
    const restored = await next.call(sessionId, 'connect_device', { revision })
    await owner.call(sessionId, 'query_ui_tree', {}, true)
    assert.ok(await watchFrame(restored.watchUrl))
    await next.call(sessionId, 'disconnect_device')
})

test('QA demotion invalidates queued alternatives even after immediate role restoration', async context => {
    const { qaAccess, devices, addDemoMac, captureAgent, watchFrame } = await fleet(context)
    const left = (await devices()).find(row => row.state === 'booted')
    const right = await addDemoMac()
    const qa = await qaAccess()
    const [first, second, ...waiters] = await Promise.all(Array.from({ length: 11 }, (_, index) =>
        captureAgent({ uploadBuild: false, credential: index < 2 ? undefined : qa.credential })))
    await first.call(left.sessionId, 'connect_device', { revision: left.revision })
    const independent = await second.call(right.sessionId, 'connect_device', { revision: right.revision })
    const claims = waiters.map(client => client.call(left.sessionId, 'connect_device', {
        revision: left.revision, waitSeconds: 9,
        alternatives: [{ sessionId: right.sessionId, revision: right.revision }],
    }, true))
    const drained = Promise.allSettled(claims)
    // Nine requests exceed even eight split tickets across two Macs.
    // One full response establishes four live tickets per Mac. Restore
    // the role before releasing either host or waiting for the next poll.
    assert.match(await Promise.race(claims), /queue is full/)
    await qa.role('viewer')
    await qa.role('qa')
    await first.call(left.sessionId, 'disconnect_device')
    await qa.denied()
    const replies = await drained
    assert.ok(replies.every(reply => reply.status === 'fulfilled' && !reply.value.includes('queue wait expired')))
    const full = replies.filter(reply => reply.value.includes('queue is full')).length
    assert.ok(full >= 1 && full <= 5)
    assert.ok(await watchFrame(independent.watchUrl))
    const fresh = await captureAgent({ uploadBuild: false, credential: await qa.replace() })
    const grant = await fresh.call(left.sessionId, 'connect_device', { revision: left.revision, waitSeconds: 3 })
    assert.equal(grant.sessionId, left.sessionId)
    await fresh.call(left.sessionId, 'disconnect_device')
    await second.call(right.sessionId, 'disconnect_device')
    await until('demoted account tickets drained on both Macs', async () => {
        const rows = await devices()
        return [left, right].every(target => rows.some(row => row.sessionId === target.sessionId && !row.busy))
    })
})

test('Live Grid requires separate consent for each held device and never lists a private Watch link', async context => {
    const { devices, captureAgent, sharedPreviews, addDemoMac, assertWatchEnded } = await fleet(context)
    const left = (await devices()).find(row => row.state === 'booted')
    const right = await addDemoMac()
    const privateAgent = await captureAgent({ uploadBuild: false })
    const listed = await captureAgent({ uploadBuild: false, grid: true })
    const hold = (agent, target) => agent.call(target.sessionId, 'connect_device', { revision: target.revision })
    const original = await hold(privateAgent, left)
    assert.ok(!original.liveGrid)
    assert.equal((await sharedPreviews()).length, 0)
    const shared = await hold(listed, right)
    assert.equal(shared.liveGrid, true)
    await listed.call(right.sessionId, 'query_ui_tree')
    const records = await sharedPreviews()
    assert.equal(records.length, 1)
    assert.equal(records[0].host, right.host)
    assert.equal(records[0].latest.action, 'query')
    for (const result of [original, shared]) {
        assert.ok(!JSON.stringify(records).includes(new URL(result.watchUrl).hash.slice(1)))
    }
    await listed.call(right.sessionId, 'disconnect_device')
    await assertWatchEnded(shared.watchUrl)
    assert.equal((await sharedPreviews()).length, 0)
    await privateAgent.call(left.sessionId, 'query_ui_tree')
    await privateAgent.call(left.sessionId, 'disconnect_device')
})

test('MCP queue limits an account across tokens and recovers after expiry', async context => {
    const { devices, captureAgent } = await fleet(context)
    const { sessionId, revision } = (await devices()).find(row => row.state === 'booted')
    const holder = await captureAgent({ uploadBuild: false })
    const agents = await Promise.all(Array.from({ length: 5 }, (_, index) =>
        captureAgent({ uploadBuild: false, newToken: index === 4 })))
    await holder.call(sessionId, 'connect_device', { revision })
    const results = await Promise.all(agents.map(client =>
        client.call(sessionId, 'connect_device', { revision, waitSeconds: 2 }, true)))
    assert.equal(results.filter(text => text.includes('queue is full')).length, 1)
    assert.equal(results.filter(text => text.includes('queue wait expired')).length, 4)
    await holder.call(sessionId, 'disconnect_device')
    await agents[4].call(sessionId, 'connect_device', { revision, waitSeconds: 4 })
    await agents[4].call(sessionId, 'disconnect_device')
})

test('clean MCP capture needs a disposable hold, installed build and separate Mac approval', async context => {
    const { devices, cold, captureAgent } = await fleet(context, {
        demoInstall: true, disposableDemo: true, leaseLimit: 120,
    })
    const { call, buildId } = await captureAgent({ installs: true })
    const reset = { capture: true, reset: true, buildId }
    const other = (await devices()).find(device => device.state === 'booted')
    await call(other.sessionId, 'connect_device', { revision: other.revision })
    await call(other.sessionId, 'install_app', { buildId })
    assert.match(await call(other.sessionId, 'connect_device', reset, true), /disposable profile/)
    await call(other.sessionId, 'disconnect_device')

    const { sessionId, revision } = cold
    assert.match(await call(sessionId, 'connect_device', reset, true), /boot_device/)
    assert.ok((await devices()).some(d => d.sessionId === sessionId && d.state === 'shutdown' && !d.busy))
    await call(sessionId, 'connect_device', { revision })
    assert.match(await call(sessionId, 'connect_device', reset, true), /boot_device/)
    await call(sessionId, 'boot_device')
    await until('booted demo hold', async () =>
        (await devices()).some(d => d.sessionId === sessionId && d.state === 'booted' && d.busy))
    assert.match(await call(sessionId, 'connect_device', reset, true), /installation/)
    await call(sessionId, 'install_app', { buildId })
    const blocked = await call(sessionId, 'connect_device', reset, true)
    assert.ok(blocked.problem)
    assert.deepEqual(blocked.steps.map(step => step.name), ['clear_state'])
    await call(sessionId, 'list_captured_steps', {}, true)
    await call(sessionId, 'disconnect_device')
})

test('an agent with install permission still needs Mac approval to verify a captured build', async context => {
    const { devices, captureAgent } = await fleet(context)
    const { sessionId } = (await devices()).find(device => device.state === 'booted')
    const { call, buildId } = await captureAgent({ installs: true })
    await call(sessionId, 'connect_device', { capture: true })
    await call(sessionId, 'install_app', { buildId }, true)
    await call(sessionId, 'launch_app', { buildId }, true)
    assert.equal((await call(sessionId, 'list_captured_steps')).count, 0)
    await call(sessionId, 'disconnect_device')
})

test('MCP captures only successful device actions and a headless Mac never silently approves the reset', async context => {
    const { devices, captureAgent } = await fleet(context, { mixed: true, demoInstall: true })
    const list = await devices()
    const phone = list.find(device => device.kind === 'simulator' && device.state === 'booted').sessionId
    const android = list.find(device => device.kind === 'emulator' && device.state === 'booted').sessionId
    const { agent, call, buildId } = await captureAgent({ installs: true })
    const input = 'private-demo-entry'
    const initial = await call(phone, 'connect_device', { capture: true })
    assert.equal(initial.capture, true)
    assert.equal(initial.sharingVerifiedFlows, true)
    assert.equal(new URL(initial.watchUrl).pathname, '/watch')
    await call(phone, 'launch_app', { buildId: buildId + 100 }, true)
    await call(phone, 'launch_app', { buildId }, true)
    await call(phone, 'install_app', { buildId })
    await call(phone, 'launch_app', { buildId })
    await call(phone, 'query_ui_tree')
    await call(phone, 'press_key', { key: 'X' }, true)
    await call(phone, 'run_flow', { yaml: 'steps: [back, {type: blocked}]' }, true)
    await call(phone, 'tap', { identifier: 'email-field' })
    await call(phone, 'type_text', { text: input })
    await call(phone, 'run_flow', { yaml: 'steps: [{visible: Welcome}]', buildId })
    await call(phone, 'disconnect_device')
    const recorded = await call(phone, 'list_captured_steps')
    assert.deepEqual(recorded.steps.map(step => step.action), ['launch', 'tap', 'type', 'visible'])
    assert.equal(recorded.steps[2].secret, true)
    assert.equal(recorded.steps[3].source, 'run_flow')
    assert.equal(recorded.steps[1].target, 'selector')
    await call(android, 'list_captured_steps', {}, true)
    assert.equal((await call(android, 'connect_device')).capture, false)
    const mismatch = await call(android, 'capture_flow')
    assert.equal(mismatch.verified, false)
    assert.match(mismatch.reason, /build/)
    assert.equal(mismatch.yaml, undefined)
    await call(android, 'disconnect_device')
    const resumed = await call(phone, 'connect_device')
    assert.equal(resumed.capture, true)
    assert.equal(resumed.sharingVerifiedFlows, true)
    assert.notEqual(resumed.watchUrl, initial.watchUrl)
    const unverified = await call(phone, 'capture_flow', { secrets: [{ step: 3, name: 'TEST_INPUT' }] })
    assert.equal(unverified.verified, false)
    assert.match(unverified.reason, /Install the chosen build/)
    assert.equal(unverified.yaml, undefined)
    await call(phone, 'install_app', { buildId })
    const denied = await call(phone, 'capture_flow', { secrets: [{ step: 3, name: 'TEST_INPUT' }] })
    assert.equal(denied.verified, false)
    assert.match(denied.reason, /reset failed/)
    assert.match(denied.resetNote, /keyboard/)
    assert.equal(denied.flowStep, 1)
    assert.ok(!JSON.stringify(denied).includes(input))
    assert.equal(denied.yaml, undefined)
    assert.equal((await call(phone, 'list_captured_steps')).count, 4)
    await call(phone, 'connect_device', { capture: true })
    assert.equal((await call(phone, 'list_captured_steps')).count, 0)
    await call(phone, 'connect_device', { capture: false })
    await call(phone, 'list_captured_steps', {}, true)
    await call(phone, 'disconnect_device')
    assert.ok(!agent.output.includes(input) && !agent.errors.includes(input))
})

test('restart with the build refuses before restarting, and a headless Mac never approves it', async context => {
    const { devices, captureAgent } = await fleet(context, { mixed: true, demoInstall: true })
    const phone = (await devices()).find(device => device.kind === 'simulator' && device.state === 'booted').sessionId
    const { call, buildId } = await captureAgent({ installs: true })
    await call(phone, 'connect_device')
    // The hold has not installed the build yet: refused before anything restarts.
    assert.match(await call(phone, 'restart_with_build', { buildId }, true), /has not installed that build.*Nothing was restarted/)
    assert.match(await call(phone, 'restart_with_build', { buildId: buildId + 100 }, true), /build/)
    await call(phone, 'install_app', { buildId })
    // The clear erases data, so it is asked every time; a detached Mac has nobody to ask.
    assert.match(await call(phone, 'restart_with_build', { buildId }, true), /needs approval on the Mac.*Nothing was restarted/)
    // The hold survives the refusal: the device still answers to its holder.
    await call(phone, 'launch_app', { buildId })
    await call(phone, 'disconnect_device')
})

test('automation-only host denies browser pairing and local MCP but accepts a Fleet flow', async context => {
    const { run, finish, cold } = await fleet(context, { dedicated: true })
    assert.ok(cold.capabilities.includes('agents_only'))
    assert.ok(!cold.capabilities.includes('single_use'))
    const flows = await finish(run('smoke.yml', '--session', cold.sessionId, '--capabilities', 'agents_only'), 0)
    assert.equal(flows[0].status, 'passed')
})

test('absolute and relative turn confirmations survive the Mac connector and hub', async context => {
    const { run, finish, cold } = await fleet(context)
    const flows = await finish(run('turn.yml', '--session', cold.sessionId), 0)
    assert.equal(flows[0].status, 'passed')
    assert.equal(flows[0].steps.length, 3)
})

test('Fleet MCP boots a cold device and releases it for the next owner twice', async context => {
    await checkMcpBoot(context, false)
})

test('Fleet MCP boots on an automation-only Mac with browser and local access disabled', async context => {
    await checkMcpBoot(context, true)
})

async function checkMcpBoot(context, dedicated) {
    const { cold, devices, captureAgent } = await fleet(context, { dedicated })
    assert.equal(cold.capabilities.includes('agents_only'), dedicated)
    const current = async () => (await devices()).find(row => row.sessionId === cold.sessionId)
    for (let index = 0; index < 2; index++) {
        const { call } = await captureAgent({ uploadBuild: false })
        const { sessionId, revision } = await current()
        await call(sessionId, 'connect_device', { revision })
        await call(sessionId, 'boot_device')
        await until('held booted device', async () => {
            const row = await current()
            return row?.state === 'booted' && row.busy
        })
        await call(sessionId, 'disconnect_device')
        await until('released cold device', async () => {
            const row = await current()
            return row?.state === 'shutdown' && !row.busy
        })
    }
}

test('a stopped simulator can boot, run and release twice with no wait budget', async context => {
    const { run, finish, cold } = await fleet(context)
    assert.ok(!cold.capabilities.includes('agents_only'))
    assert.ok(!cold.capabilities.includes('single_use'))
    for (const selector of [['--device', cold.name], ['--session', cold.sessionId]]) {
        const flows = await finish(run('smoke.yml', ...selector, '--admission-timeout', '0'), 0)
        assert.equal(flows[0].status, 'passed')
        assert.equal(flows[0].steps.length, 1)
    }
})

test('service tiers apply per boot and a previously running simulator stays running', async context => {
    const { run, finish, cold, devices } = await fleet(context)
    const hot = (await devices()).find(device => device.kind === 'simulator' && device.state === 'booted')
    assert.ok(hot)
    const current = async device => (await devices()).find(entry => entry.sessionId === device.sessionId)
    const coldJob = run('hold.yml', '--session', cold.sessionId, '--service-tier', 'slim', '--keep', 'push,photos')
    await until('a slim boot with a hold', async () => {
        assert.equal(coldJob.exitCode, null, coldJob.errors)
        const device = await current(cold)
        return device.busy && device.state === 'booted' && device.serviceTier === 'slim'
    })
    coldJob.kill('SIGTERM')
    await finish(coldJob, 143)
    assert.equal((await current(cold)).serviceTier, null)
    assert.equal((await current(hot)).serviceTier, null)
    for (const [expected, ...options] of [
        ['lean', '--service-tier', 'lean'],
        ['lean'],
        ['slim', '--service-tier', 'slim', '--keep', 'contacts,push'],
        ['slim', '--service-tier', 'slim', '--keep', 'push,contacts'],
        ['slim', '--service-tier', 'slim', '--keep', 'photos'],
        [null, '--service-tier', 'stock'],
    ]) {
        const job = run('smoke.yml', '--session', hot.sessionId, ...options)
        const flows = await finish(job, 0, hot, 'booted')
        assert.equal(flows[0].status, 'passed')
        await until('active service tier after release', async () => (await current(hot)).serviceTier === expected)
        assert.equal((await current(cold)).state, 'shutdown')
    }
})

test('an emulator over the cap times out, cancels and yields work to a running device', async context => {
    const { run, finish, cold, devices, report } = await fleet(context, { android: true, cap: 1 })
    const stopped = ['smoke.yml', '--session', cold.sessionId]
    const blocked = run(...stopped, '--admission-timeout', '2.5', '--junit', 'report.xml')
    const flows = await finish(blocked, 2)
    assert.match(blocked.errors, /limit for agent devices/)
    assert.equal(flows[0].problem.kind, 'environment')
    assert.equal(flows[0].steps.length, 0)
    assert.match(report(), /admission timed out/)
    const pending = run(...stopped)
    await until('admission wait', () => pending.errors.includes('waiting for admission'))
    pending.kill('SIGTERM')
    await finish(pending, 143)
    const shared = await finish(run('smoke.yml', 'smoke.yml', '--parallel', '2', '--platform', 'android', '--service-tier', 'slim'), 0)
    assert.equal(shared.length, 2)
    assert.ok(shared.every(flow => flow.status === 'passed' && flow.device === shared[0].device))
    await until('all holds released', async () => (await devices()).every(device => !device.busy))
})

test('one job yields its start until another releases enough capacity on the same Mac', async context => {
    const { run, finish, cold, devices } = await fleet(context, { mixed: true })
    const tablet = (await devices()).find(device => device.kind === 'emulator' && device.state === 'shutdown')
    assert.ok(tablet)
    const first = run('hold.yml', '--session', cold.sessionId)
    const running = async () => (await devices()).some(device =>
        device.sessionId === cold.sessionId && device.state === 'booted' && device.busy)
    await until('first job holding a started device', running)
    const second = run('smoke.yml', '--session', tablet.sessionId, '--admission-timeout', '10')
    await until('second job yielding to the first', () => second.errors.includes('limit for agent devices'))
    assert.ok(await running())
    await until('second job released before retry', async () => (await devices()).some(device =>
        device.sessionId === tablet.sessionId && device.state === 'shutdown' && !device.busy))
    first.kill('SIGTERM')
    await finish(first, 143)
    const flows = await finish(second, 0, tablet)
    assert.equal(flows.length, 1)
    assert.equal(flows[0].status, 'passed')
    assert.equal(flows[0].steps.length, 1)
})

test('standalone shares a silent recording and a first Watch frame on a static device', async context => {
    const { directory, recordedFlow, read, watchFrame, origin, finish, cold } = await fleet(context)
    const settings = await (await read('settings')).json()
    if (settings.video_effective_cap_bytes < 1024 * 1024) return context.skip('disk reserve')
    // Wait on an absent label so the recorder starts without changing any pixels.
    writeFileSync(join(directory, 'static.yml'), 'steps: [{visible: {label: MissingExample, within: 5}}]\n')
    const child = await recordedFlow('static.yml', '--session', cold.sessionId, '--share-live', '--share-video')
    const live = await until('recording Watch', async () => {
        assert.equal(child.exitCode, null)
        const [run] = (await (await read('runs')).json()).items
        if (!run) return
        const detail = await (await read('runs/' + run.id)).json()
        if (detail.watchSessionIds?.length && detail.flows[0].status === 'running') return detail
    })
    assert.ok(await watchFrame(origin + '/watch#' + live.watchSessionIds[0]) > 0)
    await finish(child, 1)
    const result = await (await read('runs/' + live.id)).json()
    assert.equal(result.flows[0].video?.ended, true)
    assert.equal(result.watchSessionIds, undefined)
})
