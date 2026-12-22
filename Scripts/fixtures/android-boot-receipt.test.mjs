import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { spawnSync } from 'node:child_process'
import {
    copyFileSync, linkSync, lstatSync, mkdirSync, mkdtempSync, readFileSync,
    rmSync, symlinkSync, writeFileSync, existsSync, readdirSync, chmodSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import test from 'node:test'
import { pathToFileURL } from 'node:url'
import {
    ANDROID_BOOT_LOSS_PHASE,
    ANDROID_BOOT_LOSS_RECEIPT_KIND,
    ANDROID_BOOT_LOSS_RECEIPT_SCHEMA,
    ANDROID_BOOT_LOSS_TERMINAL_RECEIPT,
    androidAnnouncementDirs,
    findAndroidAnnouncement,
    validateAndroidBootReceipt,
    verifyAndroidBootLossCleanup,
    writeAndroidBootReceipt,
    ReceiptError,
} from './android-boot-receipt.mjs'
import {
    assertBootInventory,
    assertHeldBrowserSession,
    cleanupFleetDirectory,
    confirmBootInterrupted,
    fleetDeviceSessionId,
    retainAndroidBootQuarantine,
    verifyQuarantine,
    waitForNativeBoot,
} from './fleet-shutdown.mjs'
import { emulatorChildPID, guestPID } from './fleet-host-loss.mjs'
import { checkBrowserBoot } from './fleet-browser.mjs'

const AVD = 'TetherTest-Flow-01234567-abc'
const OTHER_AVD = 'TetherTest-Flow-89abcdef-def'
const WORKER_AVD = 'Fleet-CI-01234567-89ab-4def-8123-0123456789ab'
const PID = 42001
const DAEMON_PID = 41999
const HOST = 'Demo'
const HOST_ID = 'host-1'
const INVENTORY_SESSION = fleetDeviceSessionId(HOST_ID, AVD)
const MEMBER_ID = 'm_qa_expected'
const OTHER_MEMBER_ID = 'm_other_member'
const BROWSER_SESSION = '11111111-2222-4333-8444-555555555555'
const OTHER_BROWSER_SESSION = '99999999-8888-4777-8666-555555555555'

function makeSandbox(t) {
    const root = mkdtempSync(join(tmpdir(), 'tether-boot-receipt-'))
    const home = join(root, 'home')
    const tmp = join(root, 'tmp')
    const avdHome = join(root, 'avd')
    const homeRunning = join(home, 'Library/Caches/TemporaryItems/avd/running')
    const tmpRunning = join(tmp, 'avd/running')
    mkdirSync(homeRunning, { recursive: true })
    mkdirSync(tmpRunning, { recursive: true })
    mkdirSync(avdHome, { recursive: true })
    t.after(() => rmSync(root, { recursive: true, force: true }))
    return {
        root,
        home,
        tmp,
        avdHome,
        homeRunning,
        tmpRunning,
        env: { HOME: home, TMPDIR: tmp, ANDROID_AVD_HOME: avdHome },
        receiptPath: join(avdHome, 'browser-boot-loss.json'),
    }
}

// Representative Android Emulator pid_<pid>.ini matching TetherAndroid's Fixtures/running/pid_4242.ini.
function sdkAnnouncement({
    avd = AVD,
    id = avd,
    name = avd,
    dir = `/Users/someone/.android/avd/${avd}.avd/`,
    serial = '5600',
    adb = '5601',
    grpc = '8600',
    includeId = true,
    includeDir = true,
    includeName = true,
    includeAdb = true,
    includeCmdline = true,
    extra = [],
} = {}) {
    const lines = []
    if (serial !== null) lines.push(`port.serial=${serial}`)
    if (includeAdb && adb !== null) lines.push(`port.adb=${adb}`)
    if (includeName && name !== null) lines.push(`avd.name=${name}`)
    if (includeDir && dir !== null) lines.push(`avd.dir=${dir}`)
    if (includeId && id !== null) lines.push(`avd.id=${id}`)
    if (includeCmdline) {
        lines.push(`cmdline="/Users/someone/Library/Android/sdk/emulator/qemu/darwin-aarch64/qemu-system-aarch64-headless" "-avd" "${avd}" "-no-window" "-port" "${serial ?? '5600'}"`)
    }
    if (grpc !== null) lines.push(`grpc.port=${grpc}`)
    lines.push(...extra)
    return lines.join('\n') + '\n'
}

function writeAnnouncement(dir, pid, body) {
    const file = join(dir, `pid_${pid}.ini`)
    writeFileSync(file, body, { mode: 0o600 })
    return file
}

function validReceipt(sandbox, overrides = {}) {
    return {
        schema: ANDROID_BOOT_LOSS_RECEIPT_SCHEMA,
        kind: ANDROID_BOOT_LOSS_RECEIPT_KIND,
        avd: AVD,
        pid: PID,
        daemonPid: DAEMON_PID,
        phase: ANDROID_BOOT_LOSS_PHASE,
        announcementFile: `pid_${PID}.ini`,
        announcementDir: sandbox.homeRunning,
        observedAt: '2026-12-21T00:00:00.000Z',
        ...overrides,
    }
}

function saveReceipt(path, value) {
    writeFileSync(path, JSON.stringify(value) + '\n', { mode: 0o600 })
}

function fleetSnapshot({
    hostId = HOST_ID,
    host = HOST,
    deviceId = AVD,
    avd = AVD,
    originalName,
    state = 'booting',
    session = {
        id: BROWSER_SESSION,
        state: 'held',
        holder: 'member',
        member: { id: MEMBER_ID, name: 'QA' },
        since: 1700000000,
    },
} = {}) {
    return [{
        id: hostId,
        name: host,
        devices: [{
            id: deviceId,
            name: originalName ? 'Renamed Phone' : avd,
            ...(originalName ? { originalName } : {}),
            state,
            session,
        }],
    }]
}

function bootSession(overrides = {}) {
    return {
        hostId: HOST_ID,
        deviceId: AVD,
        memberId: MEMBER_ID,
        sessionId: BROWSER_SESSION,
        readSessionId: () => BROWSER_SESSION,
        ...overrides,
    }
}

test('terminal receipt signature is fixed and excludes identifiers', () => {
    assert.equal(
        ANDROID_BOOT_LOSS_TERMINAL_RECEIPT,
        'Verified original emulator process exit and announcement removal after test wrapper cleanup for Android browser boot loss.',
    )
    assert.doesNotMatch(ANDROID_BOOT_LOSS_TERMINAL_RECEIPT, /\d/)
    assert.doesNotMatch(ANDROID_BOOT_LOSS_TERMINAL_RECEIPT, /TetherTest|pid_|\/Users|\/tmp|\/var/i)
})

test('androidAnnouncementDirs matches HOME and TMPDIR discovery order without duplicates', () => {
    const dirs = androidAnnouncementDirs({ HOME: '/Users/someone', TMPDIR: '/tmp/scratch' })
    assert.deepEqual(dirs, [
        '/Users/someone/Library/Caches/TemporaryItems/avd/running',
        '/tmp/scratch/avd/running',
    ])
    const fallback = androidAnnouncementDirs({ HOME: '/Users/someone' })
    assert.deepEqual(fallback, [
        '/Users/someone/Library/Caches/TemporaryItems/avd/running',
        '/tmp/avd/running',
    ])
    const noHome = androidAnnouncementDirs({ TMPDIR: '/tmp/only' })
    assert.deepEqual(noHome, ['/tmp/only/avd/running'])
})

test('findAndroidAnnouncement accepts representative SDK announcement in HOME or TMPDIR discovery dir', t => {
    const sandbox = makeSandbox(t)
    const dirs = androidAnnouncementDirs(sandbox.env)
    const homeFile = writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement())
    const foundHome = findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs })
    assert.deepEqual(foundHome, { dir: sandbox.homeRunning, file: `pid_${PID}.ini`, path: homeFile })

    rmSync(homeFile)
    const tmpFile = writeAnnouncement(
        sandbox.tmpRunning,
        PID,
        sdkAnnouncement({ includeId: false, includeDir: false }).replaceAll('\n', '\r\n'),
    )
    const foundTmp = findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs })
    assert.deepEqual(foundTmp, { dir: sandbox.tmpRunning, file: `pid_${PID}.ini`, path: tmpFile })
})

test('findAndroidAnnouncement rejects missing, mismatched, conflicting, symlinked and hardlinked files', t => {
    const sandbox = makeSandbox(t)
    const dirs = androidAnnouncementDirs(sandbox.env)
    assert.equal(findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs, launching: true }), undefined)
    assert.throws(() => findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }), /missing announcement/)

    const homeFile = writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement({ avd: OTHER_AVD }))
    assert.throws(() => findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }), /mismatched announcement/)

    writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement({ id: AVD, name: OTHER_AVD }))
    assert.throws(() => findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }), /mismatched announcement/)

    writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement({ avd: AVD }))
    writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement({ avd: OTHER_AVD }))
    assert.throws(() => findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }), /mismatched announcement/)
    rmSync(join(sandbox.tmpRunning, `pid_${PID}.ini`))

    const target = join(sandbox.root, 'outside.ini')
    writeFileSync(target, sdkAnnouncement({ avd: AVD }))
    rmSync(homeFile)
    symlinkSync(target, homeFile)
    assert.throws(() => findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }), /mismatched announcement/)

    rmSync(homeFile)
    linkSync(target, homeFile)
    assert.throws(() => findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }), /mismatched announcement/)
})

test('findAndroidAnnouncement matches native SDK port, directory fallback, whitespace and contradiction rules', t => {
    const sandbox = makeSandbox(t)
    const dirs = androidAnnouncementDirs(sandbox.env)
    const file = join(sandbox.tmpRunning, `pid_${PID}.ini`)

    // Positive: distinct display label with matching avd.id and avd.dir.
    writeFileSync(file, sdkAnnouncement({ id: AVD, name: 'Test Phone', dir: `/Users/someone/.android/avd/${AVD}.avd` }))
    assert.equal(findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }).path, file)

    // Positive: no avd.id, matching avd.dir basename takes precedence over display label.
    writeFileSync(file, sdkAnnouncement({ includeId: false, name: 'Test Phone', includeAdb: false }))
    assert.equal(findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }).path, file)

    // Positive: whitespace around keys/values and ignored comment lines.
    writeFileSync(file, [
        `# avd.id=${OTHER_AVD}`,
        `  port.serial = 5600  `,
        `  port.adb = 5601 `,
        `  avd.id = ${AVD} `,
        `  avd.dir = /Users/someone/.android/avd/${AVD}.avd/ `,
        `  avd.name = Test Phone `,
        `  pid = ${PID} `,
    ].join('\n') + '\n')
    assert.equal(findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }).path, file)

    // Negatives: missing/invalid port, conflicting dir fallback, whitespace contradiction, duplicate keys, bad pid.
    const invalidBodies = [
        `avd.id=${AVD}\n`,
        // AndroidParsing.properties uses the final occurrence, including an empty value.
        sdkAnnouncement({ extra: ['port.serial='] }),
        sdkAnnouncement({ includeDir: false, name: 'Other AVD', extra: ['avd.id='] }),
        sdkAnnouncement({ serial: null }),
        sdkAnnouncement({ serial: '0' }),
        sdkAnnouncement({ serial: '65535' }),
        sdkAnnouncement({ serial: '70000' }),
        sdkAnnouncement({ serial: '-1' }),
        sdkAnnouncement({ serial: 'abc' }),
        sdkAnnouncement({ serial: '5600abc' }),
        sdkAnnouncement({ adb: '0' }),
        sdkAnnouncement({ adb: 'notaport' }),
        sdkAnnouncement({ includeId: false, name: AVD, dir: `/Users/someone/.android/avd/${OTHER_AVD}.avd/` }),
        sdkAnnouncement({ id: AVD, dir: `/Users/someone/.android/avd/${OTHER_AVD}.avd/` }),
        sdkAnnouncement({ id: AVD, dir: `/Users/someone/.android/avd/${AVD}` }),
        sdkAnnouncement({ id: AVD, name: WORKER_AVD }),
        sdkAnnouncement({ extra: [`  avd.id = ${OTHER_AVD} `] }),
        sdkAnnouncement({ extra: [`  avd.dir = /Users/someone/.android/avd/${OTHER_AVD}.avd `] }),
        sdkAnnouncement({ extra: ['port.serial=5602'] }),
        sdkAnnouncement({ extra: [`pid=${PID + 1}`] }),
        sdkAnnouncement({ extra: ['pid=not-a-pid'] }),
    ]
    for (const body of invalidBodies) {
        writeFileSync(file, body)
        const before = readFileSync(file, 'utf8')
        assert.throws(() => findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }), /mismatched announcement/, body)
        assert.equal(readFileSync(file, 'utf8'), before, 'announcement inspection must be read-only')
    }
})

test('child discovery requires exactly one headless guest of the test daemon', () => {
    const own = PID + ' ' + DAEMON_PID + ' /Example SDK/emulator/qemu-system-aarch64-headless'
    const other = '111 222 /sdk/qemu-system-aarch64-headless\n112 ' + DAEMON_PID + ' /example/other'
    assert.equal(emulatorChildPID(DAEMON_PID, { rows: other, launching: true }), undefined)
    assert.equal(emulatorChildPID(DAEMON_PID, { rows: other + '\n' + own }), PID)
    assert.throws(() => emulatorChildPID(DAEMON_PID, { rows: own + '\n' + own.replace(String(PID), '113') }))
})

test('the SDK announcement may have a display name different from its AVD id', t => {
    const sandbox = makeSandbox(t)
    const dirs = androidAnnouncementDirs(sandbox.env)
    const file = writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement({ id: AVD, name: 'Test Phone' }))
    assert.equal(findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }).path, file)
    writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement({ id: OTHER_AVD, name: AVD, dir: `/Users/someone/.android/avd/${OTHER_AVD}.avd/` }))
    assert.throws(() => findAndroidAnnouncement({ pid: PID, avd: AVD, announcementDirs: dirs }), /mismatched announcement/)
})

test('guestPID and waitForNativeBoot both resolve TMPDIR-only announcements and preserve worker naming', async t => {
    const sandbox = makeSandbox(t)
    // Remove HOME discovery directory entirely so only TMPDIR/avd/running exists.
    rmSync(sandbox.homeRunning, { recursive: true, force: true })
    const rows = `${PID} ${DAEMON_PID} /Example SDK/emulator/qemu-system-aarch64-headless\n`
    const file = writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement({ avd: AVD, name: 'Test Phone' }))

    // Stage 1: first cold suite helper (guestPID, non-launching).
    assert.equal(guestPID(DAEMON_PID, AVD, { env: sandbox.env, rows }), PID)

    // Stage 2: browser interruption helper (waitForNativeBoot).
    const target = { name: AVD, host: HOST, sessionId: INVENTORY_SESSION, revision: 'first' }
    const receipt = await waitForNativeBoot({
        android: true,
        daemon: { pid: DAEMON_PID },
        target,
        env: sandbox.env,
        until: async (_label, fn) => fn(),
        resolveGuestPID: () => PID,
        receiptPath: sandbox.receiptPath,
        inventoryRows: async () => [{ ...target, state: 'booting', busy: true }],
        fleetHosts: async () => fleetSnapshot(),
        expectedSession: bootSession(),
    })
    assert.equal(receipt.announcementDir, sandbox.tmpRunning)
    assert.equal(existsSync(file), true)

    // Worker naming stays allowed for guestPID in TMPDIR-only dir, while personal AVDs are refused.
    writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement({ avd: WORKER_AVD, name: 'Worker Phone' }))
    assert.equal(guestPID(DAEMON_PID, WORKER_AVD, { env: sandbox.env, rows }), PID)
    assert.throws(() => guestPID(DAEMON_PID, 'PersonalPixel', { env: sandbox.env, rows }), /mismatched avd/)

    // Incomplete announcements are rejected by guestPID too.
    writeAnnouncement(sandbox.tmpRunning, PID, `avd.id=${WORKER_AVD}\n`)
    assert.throws(() => guestPID(DAEMON_PID, WORKER_AVD, { env: sandbox.env, rows }), /mismatched announcement/)

    // Conflicting announcement in the second directory is rejected.
    mkdirSync(sandbox.homeRunning, { recursive: true })
    writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement({ avd: OTHER_AVD }))
    writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement({ avd: WORKER_AVD }))
    assert.throws(() => guestPID(DAEMON_PID, WORKER_AVD, { env: sandbox.env, rows }), /mismatched announcement/)
})

test('a receipt must use the directory where the child actually announced itself', t => {
    const sandbox = makeSandbox(t)
    writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement())
    assert.throws(() => writeAndroidBootReceipt(sandbox.receiptPath, {
        ...validReceipt(sandbox),
        env: sandbox.env,
    }), /mismatched announcement/)
    assert.equal(existsSync(sandbox.receiptPath), false)
})

test('boot proof requires the original child, busy row and held browser session', async t => {
    const sandbox = makeSandbox(t)
    writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement())
    const target = { name: AVD, host: HOST, sessionId: INVENTORY_SESSION, revision: 'first' }
    const observation = {
        android: true,
        daemon: { pid: DAEMON_PID },
        target,
        env: sandbox.env,
        until: async (_label, fn) => fn(),
        resolveGuestPID: () => PID,
        receiptPath: sandbox.receiptPath,
        fleetHosts: async () => fleetSnapshot(),
        expectedSession: bootSession(),
    }
    await assert.rejects(waitForNativeBoot(observation), /inventory/)
    const booting = { ...target, state: 'booting', busy: true }
    await assert.rejects(waitForNativeBoot({
        ...observation, inventoryRows: async () => [{ ...booting, revision: 'second' }],
    }), /changed/)
    let calls = 0
    await assert.rejects(waitForNativeBoot({
        ...observation, inventoryRows: async () => [booting],
        resolveGuestPID: () => calls++ === 0 ? PID : PID + 1,
    }), /changed/)

    // Negative held-session controls with the exact same device revision.
    const negativeCases = [
        ['missing host/device', booting, []],
        ['busy false', { ...booting, busy: false }, fleetSnapshot()],
        ['busy omitted', { ...target, state: 'booting' }, fleetSnapshot()],
        ['free session', booting, fleetSnapshot({ session: null })],
        ['waiting session', booting, fleetSnapshot({ session: { id: BROWSER_SESSION, state: 'waiting', holder: 'member', member: { id: MEMBER_ID, name: 'QA' }, since: 1 } })],
        ['replaced session', booting, fleetSnapshot({ session: { id: OTHER_BROWSER_SESSION, state: 'held', holder: 'member', member: { id: MEMBER_ID, name: 'QA' }, since: 1 } })],
        ['wrong member', booting, fleetSnapshot({ session: { id: BROWSER_SESSION, state: 'held', holder: 'member', member: { id: OTHER_MEMBER_ID, name: 'Other' }, since: 1 } })],
        ['agent holder', booting, fleetSnapshot({ session: { id: BROWSER_SESSION, state: 'held', holder: 'agent', since: 1 } })],
        ['local holder', booting, fleetSnapshot({ session: { id: BROWSER_SESSION, state: 'held', holder: 'local', since: 1 } })],
    ]
    for (const [label, row, hosts] of negativeCases) {
        await assert.rejects(
            waitForNativeBoot({
                ...observation,
                inventoryRows: async () => [row],
                fleetHosts: async () => hosts,
            }),
            error => {
                assert.doesNotMatch(error.message, new RegExp(MEMBER_ID))
                assert.doesNotMatch(error.message, new RegExp(BROWSER_SESSION))
                assert.doesNotMatch(error.message, new RegExp(AVD))
                assert.doesNotMatch(error.message, /first/)
                return true
            },
            label,
        )
        assert.equal(existsSync(sandbox.receiptPath), false, label)
    }

    // Browser session changed between polling and receipt write.
    let reads = 0
    await assert.rejects(
        waitForNativeBoot({
            ...observation,
            inventoryRows: async () => [booting],
            expectedSession: bootSession({ readSessionId: () => reads++ === 0 ? BROWSER_SESSION : OTHER_BROWSER_SESSION }),
        }),
        /browser session changed during boot/,
    )
    assert.equal(existsSync(sandbox.receiptPath), false)

    // Renamed display name in /api/fleet still matches via originalName.
    const receipt = await waitForNativeBoot({
        ...observation,
        inventoryRows: async () => [booting],
        fleetHosts: async () => fleetSnapshot({ originalName: AVD }),
    })
    assert.equal(receipt.announcementDir, sandbox.tmpRunning)
})

test('verifyQuarantine refuses to kill daemon if boot.checkHeld fails', async t => {
    const sandbox = makeSandbox(t)
    const key = createHash('sha256').update(AVD).digest('hex')
    const marker = join(sandbox.root, 'daemon', 'FleetShutdown', key)
    mkdirSync(marker, { recursive: true, mode: 0o700 })
    let killed = false
    await assert.rejects(
        verifyQuarantine({
            start: () => { throw new Error('unexpected start') },
            daemon: { kill: () => { killed = true; return true }, done: Promise.resolve(), signalCode: null },
            marker,
            pending: { sessionId: 'original', revision: 'first' },
            challenger: { call: async () => '' },
            inventoryRows: async () => [],
            restart: () => { throw new Error('unexpected restart') },
            until: async (_l, fn) => fn(),
            progress: () => {},
            boot: {
                android: true,
                checkHeld: async () => {
                    assertHeldBrowserSession(fleetSnapshot({ session: null }), {
                        hostId: HOST_ID,
                        host: HOST,
                        deviceId: AVD,
                        inventorySessionId: INVENTORY_SESSION,
                        sessionId: BROWSER_SESSION,
                        memberId: MEMBER_ID,
                    })
                },
            },
        }),
        /boot session not held/,
    )
    assert.equal(killed, false)
})

test('checkBrowserBoot reads member identity and session before invoking interrupt', async t => {
    const sandbox = makeSandbox(t)
    const bin = join(sandbox.root, 'bin')
    const stateFile = join(sandbox.root, 'browser-state.json')
    mkdirSync(bin)
    const setState = value => writeFileSync(stateFile, JSON.stringify(value))
    const stub = join(bin, 'agent-browser')
    writeFileSync(stub, `#!/usr/bin/env node
const { readFileSync } = require('node:fs');
const args = process.argv.slice(2);
const state = JSON.parse(readFileSync(${JSON.stringify(stateFile)}, 'utf8'));
if (args.includes('eval')) {
    let input = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', c => input += c);
    process.stdin.on('end', () => {
        if (input === 'location.origin') process.stdout.write('"http://127.0.0.1:49999"');
        else if (input === 'location.href') process.stdout.write(JSON.stringify(state.href));
        else if (input.includes("querySelectorAll('button[data-list-item][data-list-key]')")) {
            const count = state.openCount ?? 1;
            process.stdout.write(JSON.stringify({ total: count, enabled: count, reactTotal: count,
                fallbackTotal: 0, renderer: count === 1 ? 'react' : null, selectorMatched: count === 1 }));
        }
        else if (input.includes('POST')) process.stdout.write('200');
        else if (input.includes('/api/')) {
            // The account record and the Fleet session use different identifiers.
            const fetch = async path => ({
                ok: !state.offline,
                json: async () => path === '/api/fleet' ? { member_id: state.memberId }
                    : path === '/api/account' ? { profile: { id: 'test-account' } } : {},
            });
            Promise.resolve(require('node:vm').runInNewContext(input, { fetch }))
                .then(value => process.stdout.write(JSON.stringify(value ?? null)));
        }
        else process.stdout.write('true');
    });
} else {
    process.stdout.write('ok');
}
`, { mode: 0o700 })
    const savedPath = process.env.PATH
    process.env.PATH = bin + ':' + savedPath
    t.after(() => { process.env.PATH = savedPath })

    // Positive: passes hostId, deviceId, memberId, sessionId and live reader to interrupt.
    const routeHref = `http://127.0.0.1:49999/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`
    setState({ memberId: MEMBER_ID, href: routeHref, openCount: 1 })
    let received
    await checkBrowserBoot({
        origin: 'http://127.0.0.1:49999',
        invite: 'synthetic-invite',
        liveName: AVD,
        hostId: HOST_ID,
        deviceId: AVD,
        until: async (_label, fn) => fn(),
        interrupt: async session => { received = session },
    })
    assert.equal(received?.hostId, HOST_ID)
    assert.equal(received?.deviceId, AVD)
    assert.equal(received?.memberId, MEMBER_ID)
    assert.equal(received?.sessionId, BROWSER_SESSION)
    assert.equal(received?.readSessionId(), BROWSER_SESSION)

    // Missing member identity fails before calling interrupt.
    setState({ memberId: null, href: routeHref, openCount: 1 })
    let called = false
    await assert.rejects(
        checkBrowserBoot({
            origin: 'http://127.0.0.1:49999',
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: async (_label, fn) => fn(),
            interrupt: async () => { called = true },
        }),
        /missing QA member identity/,
    )
    assert.equal(called, false)

    setState({ memberId: MEMBER_ID, href: routeHref, openCount: 1, offline: true })
    await assert.rejects(
        checkBrowserBoot({
            origin: 'http://127.0.0.1:49999',
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: async (_label, fn) => fn(),
            interrupt: async () => { called = true },
        }),
        /missing QA member identity/,
    )
    assert.equal(called, false)

    // Missing session parameter fails without calling interrupt.
    setState({ memberId: MEMBER_ID, href: `http://127.0.0.1:49999/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`, openCount: 1 })
    await assert.rejects(
        checkBrowserBoot({
            origin: 'http://127.0.0.1:49999',
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: async (label, fn) => {
                const value = await fn()
                if (!value) throw new Error('Timed out waiting for ' + label)
                return value
            },
            interrupt: async () => { called = true },
        }),
        /Timed out waiting for browser boot session/,
    )
    assert.equal(called, false)
})

test('writeAndroidBootReceipt records exact valid receipt atomically without overwriting', t => {
    const sandbox = makeSandbox(t)
    writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement())
    const receipt = writeAndroidBootReceipt(sandbox.receiptPath, {
        avd: AVD,
        pid: PID,
        daemonPid: DAEMON_PID,
        phase: 'booting',
        announcementDir: sandbox.homeRunning,
        env: sandbox.env,
    })
    assert.equal(receipt.schema, 1)
    assert.equal(receipt.kind, 'android-browser-boot-loss')
    assert.equal(receipt.avd, AVD)
    assert.equal(receipt.pid, PID)
    assert.equal(receipt.daemonPid, DAEMON_PID)
    assert.equal(receipt.phase, 'booting')
    assert.equal(receipt.announcementFile, `pid_${PID}.ini`)
    assert.equal(receipt.announcementDir, sandbox.homeRunning)
    assert.ok(Number.isFinite(Date.parse(receipt.observedAt)))

    const persisted = JSON.parse(readFileSync(sandbox.receiptPath, 'utf8'))
    assert.deepEqual(persisted, receipt)

    assert.throws(() => writeAndroidBootReceipt(sandbox.receiptPath, {
        avd: AVD,
        pid: PID,
        daemonPid: DAEMON_PID,
        phase: 'booting',
        announcementDir: sandbox.homeRunning,
        env: sandbox.env,
    }), error => error instanceof ReceiptError && error.message === 'cannot save boot receipt')
    assert.deepEqual(JSON.parse(readFileSync(sandbox.receiptPath, 'utf8')), receipt)
})

test('boot failures omit identifiers and marker paths from spec and JUnit', t => {
    const sandbox = makeSandbox(t)
    writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement())
    const runner = join(sandbox.root, 'report.mjs')
    const report = join(sandbox.root, 'results.xml')
    const receipt = { ...validReceipt(sandbox), env: sandbox.env }
    // Exercise the reporters used on a live run, including their rendering of
    // assertion operands and system errors. Keep the sentinel out of the filename.
    writeFileSync(runner, `
        import test from 'node:test'
        import { writeAndroidBootReceipt } from '${new URL('./android-boot-receipt.mjs', import.meta.url)}'
        import { bootMarkerPresent, assertBootInventory } from '${new URL('./fleet-shutdown.mjs', import.meta.url)}'
        import { mkdirSync, writeFileSync } from 'node:fs'
        import { assertShutdownComplete, checkedMcpText, readMcpReply } from '${new URL('./fleet-diagnostics.mjs', import.meta.url)}'
        const privateId = 'unpublished-boot-identifier'
        const watch = JSON.stringify({ watchUrl: privateId })
        const errorReply = JSON.stringify({ id: 1, error: { message: privateId } }) + '\\n'
        const store = ${JSON.stringify(join(sandbox.root, 'store'))}
        mkdirSync(store)
        writeFileSync(store + '/' + privateId, '')
        test('unexpected grant', () => checkedMcpText({ content: [{ text: watch }] }, true))
        test('failed request', () => readMcpReply({ exitCode: null, output: errorReply }, 1))
        test('early exit', () => readMcpReply({ exitCode: 1, errors: privateId }, 1))
        test('residual shutdown', () => assertShutdownComplete(store))
        const target = { sessionId: 'one', revision: 'current', name: 'selected' }
        const marker = ${JSON.stringify(join(sandbox.root, 'marker'))}
        const row = { ...target, state: 'booting', busy: true }
        test('receipt creation', () => writeAndroidBootReceipt(marker + '/' + privateId, ${JSON.stringify(receipt)}))
        test('marker lookup', () => bootMarkerPresent(marker + '/' + privateId))
        for (const key of ['name', 'revision']) {
            test(key, () => assertBootInventory([{ ...row, [key]: privateId }], target, true))
        }
    `)
    writeFileSync(join(sandbox.root, 'marker'), '')
    const child = spawnSync(process.execPath, [
        '--test', '--test-reporter=spec', '--test-reporter-destination=stdout',
        '--test-reporter=junit', '--test-reporter-destination=' + report, runner,
    ], { env: sandbox.env, timeout: 15_000, encoding: 'utf8' })
    assert.equal(child.status, 1)
    for (const output of [child.stdout + child.stderr, readFileSync(report, 'utf8')]) {
        assert.match(output, /cannot save boot receipt/)
        assert.match(output, /cannot inspect boot marker/)
        assert.match(output, /boot inventory changed/)
        assert.match(output, /unexpected MCP tool outcome/)
        assert.match(output, /invalid MCP reply/)
        assert.match(output, /MCP process exited before reply/)
        assert.match(output, /pending shutdown marker/)
        assert.doesNotMatch(output, /unpublished-boot-identifier/)
    }
})

test('final boot inventory requires one unchanged busy device in the platform boot window', () => {
    const target = { sessionId: 'one', revision: 'current', name: 'selected' }
    const row = { ...target, state: 'booting', busy: true }
    const booted = { ...row, state: 'booted' }
    assertBootInventory([row, { ...row, sessionId: 'other' }], target, true)
    assertBootInventory([row], target, false)
    assertBootInventory([booted], target, false)
    assert.throws(() => assertBootInventory([booted], target, true), /missed emulator boot window/)
    for (const android of [true, false]) {
        for (const rows of [[], [row, row], [{ ...row, sessionId: 'other' }]]) {
            assert.throws(() => assertBootInventory(rows, target, android), /boot inventory changed/)
        }
        for (const changed of [{ busy: false }, { busy: 1 }, { state: 'shutdown' }]) {
            assert.throws(() => assertBootInventory([{ ...row, ...changed }], target, android), /boot session not held/)
        }
    }
})

test('verifyAndroidBootLossCleanup accepts exact success with exited PID and removed announcements', t => {
    const sandbox = makeSandbox(t)
    saveReceipt(sandbox.receiptPath, validReceipt(sandbox))
    const checkedPids = []
    const verified = verifyAndroidBootLossCleanup(sandbox.receiptPath, {
        expectedAvd: AVD,
        env: sandbox.env,
        isGone: pid => {
            checkedPids.push(pid)
            return pid === PID
        },
    })
    assert.deepEqual(checkedPids, [PID])
    assert.equal(verified.avd, AVD)
    assert.equal(verified.pid, PID)
    assert.equal(verified.phase, 'booting')
})

test('verifyAndroidBootLossCleanup rejects missing, symlinked, hardlinked, empty and malformed receipts', t => {
    const sandbox = makeSandbox(t)
    const opts = { expectedAvd: AVD, env: sandbox.env, isGone: () => true }
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /missing receipt/)

    writeFileSync(sandbox.receiptPath, '')
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /invalid receipt/)

    writeFileSync(sandbox.receiptPath, '{not json\n')
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /invalid receipt/)

    writeFileSync(sandbox.receiptPath, '[]\n')
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /invalid receipt/)

    const real = join(sandbox.root, 'real.json')
    saveReceipt(real, validReceipt(sandbox))
    rmSync(sandbox.receiptPath)
    symlinkSync(real, sandbox.receiptPath)
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /invalid receipt/)

    rmSync(sandbox.receiptPath)
    linkSync(real, sandbox.receiptPath)
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /invalid receipt/)
})

test('verifyAndroidBootLossCleanup rejects mismatched, missing and invalid accounting fields', t => {
    const sandbox = makeSandbox(t)
    const opts = { expectedAvd: AVD, env: sandbox.env, isGone: () => true }
    const badCases = [
        [{ schema: 2 }, /invalid receipt/],
        [{ kind: 'android-command-loss' }, /invalid receipt/],
        [{ avd: OTHER_AVD }, /mismatched avd/],
        [{ avd: 'PersonalPixel' }, /mismatched avd/],
        [{ avd: '' }, /mismatched avd/],
        [{ pid: 0 }, /invalid pid/],
        [{ pid: 1 }, /invalid pid/],
        [{ pid: -5 }, /invalid pid/],
        [{ pid: 12.5 }, /invalid pid/],
        [{ pid: '42001' }, /invalid pid/],
        [{ daemonPid: 1 }, /invalid pid/],
        [{ daemonPid: PID }, /invalid pid/],
        [{ phase: 'booted' }, /invalid boot phase/],
        [{ phase: 'shutdown' }, /invalid boot phase/],
        [{ phase: 'ready' }, /invalid boot phase/],
        [{ phase: '' }, /invalid boot phase/],
        [{ announcementFile: `pid_${PID + 1}.ini` }, /mismatched announcement/],
        [{ announcementDir: 'relative/avd/running' }, /mismatched announcement/],
        [{ announcementDir: join(sandbox.root, 'other/avd/running') }, /mismatched announcement/],
        [{ observedAt: 'not-a-date' }, /invalid receipt/],
    ]
    for (const [override, pattern] of badCases) {
        saveReceipt(sandbox.receiptPath, validReceipt(sandbox, override))
        assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), pattern, JSON.stringify(override))
    }
    saveReceipt(sandbox.receiptPath, validReceipt(sandbox))
    assert.throws(
        () => verifyAndroidBootLossCleanup(sandbox.receiptPath, { ...opts, expectedAvd: 'PersonalPixel' }),
        /mismatched avd/,
    )
})

test('only a flow AVD name from the wrapper can identify a browser boot', t => {
    const sandbox = makeSandbox(t)
    for (const avd of ['TetherTest-', 'TetherTest-Other', 'TetherTest-Flow-invalid', AVD + '-old', AVD + '/extra']) {
        saveReceipt(sandbox.receiptPath, validReceipt(sandbox, { avd }))
        assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, {
            expectedAvd: avd,
            env: sandbox.env,
            isGone: () => true,
        }), /mismatched avd/)
    }
})

test('verifyAndroidBootLossCleanup rejects still-running PID and uncertain process inspection', t => {
    const sandbox = makeSandbox(t)
    saveReceipt(sandbox.receiptPath, validReceipt(sandbox))
    assert.throws(
        () => verifyAndroidBootLossCleanup(sandbox.receiptPath, {
            expectedAvd: AVD,
            env: sandbox.env,
            isGone: () => false,
        }),
        /emulator process still running/,
    )
    assert.throws(
        () => verifyAndroidBootLossCleanup(sandbox.receiptPath, {
            expectedAvd: AVD,
            env: sandbox.env,
            isGone: () => {
                const error = new Error('permission denied')
                error.code = 'EPERM'
                throw error
            },
        }),
        /unconfirmed process exit/,
    )
})

test('verifyAndroidBootLossCleanup rejects stale announcements including secondary dir and dangling symlink', t => {
    const sandbox = makeSandbox(t)
    saveReceipt(sandbox.receiptPath, validReceipt(sandbox))
    const opts = { expectedAvd: AVD, env: sandbox.env, isGone: () => true }

    const homeFile = writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement())
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /stale emulator announcement/)
    rmSync(homeFile)

    const tmpFile = writeAnnouncement(sandbox.tmpRunning, PID, sdkAnnouncement())
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /stale emulator announcement/)
    rmSync(tmpFile)

    // Dangling symlink must still be rejected as a stale announcement.
    symlinkSync(join(sandbox.root, 'nonexistent.ini'), homeFile)
    assert.throws(() => verifyAndroidBootLossCleanup(sandbox.receiptPath, opts), /stale emulator announcement/)
    rmSync(homeFile)

    assert.throws(
        () => verifyAndroidBootLossCleanup(sandbox.receiptPath, {
            ...opts,
            statPath: () => {
                const error = new Error('permission denied')
                error.code = 'EACCES'
                throw error
            },
        }),
        /unconfirmed announcement removal/,
    )
})

test('confirmBootInterrupted enforces receipt on Android browser boot loss and preserves legacy callers', async t => {
    const sandbox = makeSandbox(t)
    const receipt = validReceipt(sandbox)

    await confirmBootInterrupted({ android: true, daemon: { pid: DAEMON_PID, output: '' } })

    await assert.rejects(
        confirmBootInterrupted({
            android: true,
            requireReceipt: true,
            expectedAvd: AVD,
            daemon: { pid: DAEMON_PID, output: '' },
        }),
        /missing receipt/,
    )

    await assert.rejects(
        confirmBootInterrupted({
            android: true,
            requireReceipt: true,
            expectedAvd: AVD,
            receipt,
            daemon: { pid: DAEMON_PID + 1, output: '' },
        }),
        /invalid pid/,
    )
    await assert.rejects(
        confirmBootInterrupted({
            android: true,
            requireReceipt: true,
            expectedAvd: OTHER_AVD,
            receipt,
            daemon: { pid: DAEMON_PID, output: '' },
        }),
        /mismatched avd/,
    )

    await assert.rejects(
        confirmBootInterrupted({
            android: true,
            requireReceipt: true,
            expectedAvd: AVD,
            receipt,
            daemon: { pid: DAEMON_PID, output: '' },
            env: sandbox.env,
            checkRow: async () => ({ state: 'booted' }),
        }),
        /emulator boot finished before the interruption/,
    )

    const env = sandbox.env
    validateAndroidBootReceipt(receipt, { expectedAvd: AVD, expectedDaemonPid: DAEMON_PID, env })
    const bootingResult = await confirmBootInterrupted({
        android: true,
        requireReceipt: true,
        expectedAvd: AVD,
        receipt,
        daemon: { pid: DAEMON_PID, output: '' },
        env,
        checkRow: async () => ({ state: 'booting' }),
    })
    assert.equal(bootingResult.basis, 'last-observed-hub-state')
    assert.equal(bootingResult.observedState, 'booting')
    assert.equal(bootingResult.nativeCompletionKnown, false)

    const withdrawnResult = await confirmBootInterrupted({
        android: true,
        requireReceipt: true,
        expectedAvd: AVD,
        receipt,
        daemon: { pid: DAEMON_PID, output: '' },
        env,
        checkRow: async () => undefined,
    })
    assert.equal(withdrawnResult.basis, 'last-observed-hub-state')
    assert.equal(withdrawnResult.observedState, 'withdrawn')
    assert.equal(withdrawnResult.nativeCompletionKnown, false)

    for (const badState of ['shutdown', 'shuttingDown', 'unavailable']) {
        await assert.rejects(
            confirmBootInterrupted({
                android: true,
                requireReceipt: true,
                expectedAvd: AVD,
                receipt,
                daemon: { pid: DAEMON_PID, output: '' },
                env,
                checkRow: async () => ({ state: badState }),
            }),
            /unexpected emulator state before the interruption/,
        )
    }
})

test('waitForNativeBoot records Android receipt only when booting phase and held browser session are observed', async t => {
    const sandbox = makeSandbox(t)
    const target = { name: AVD, host: HOST, sessionId: INVENTORY_SESSION, revision: 'original' }
    writeAnnouncement(sandbox.homeRunning, PID, sdkAnnouncement())
    const stages = []
    const receipt = await waitForNativeBoot({
        android: true,
        daemon: { pid: DAEMON_PID, output: '' },
        target,
        until: async (_label, fn) => {
            const result = await fn()
            assert.ok(result, 'expected immediate synthetic match')
            return result
        },
        progress: stage => stages.push(stage),
        receiptPath: sandbox.receiptPath,
        inventoryRows: async () => [{ ...target, state: 'booting', busy: true }],
        fleetHosts: async () => fleetSnapshot(),
        expectedSession: bootSession(),
        env: sandbox.env,
        resolveGuestPID: () => PID,
    })
    assert.equal(receipt.pid, PID)
    assert.equal(receipt.phase, 'booting')
    assert.deepEqual(stages, ['Native emulator boot phase: booting'])
    assert.ok(existsSync(sandbox.receiptPath))

    await assert.rejects(
        waitForNativeBoot({
            android: true,
            daemon: { pid: DAEMON_PID, output: '' },
            target,
            until: async (_label, fn) => fn(),
            receiptPath: join(sandbox.avdHome, 'missed.json'),
            inventoryRows: async () => [{ ...target, state: 'booted', busy: true }],
            fleetHosts: async () => fleetSnapshot({ state: 'booted' }),
            expectedSession: bootSession(),
            env: sandbox.env,
            resolveGuestPID: () => PID,
        }),
        /missed emulator boot window/,
    )
    assert.ok(!existsSync(join(sandbox.avdHome, 'missed.json')))
})

test('retainAndroidBootQuarantine and cleanupFleetDirectory keep only empty target marker dirs', t => {
    const sandbox = makeSandbox(t)
    const fleetDir = mkdtempSync(join(sandbox.root, 'tf-'))
    const store = join(fleetDir, 'daemon', 'FleetShutdown')
    const hub = join(fleetDir, 'hub')
    const targetKey = createHash('sha256').update(AVD).digest('hex')
    const otherKey = createHash('sha256').update(OTHER_AVD).digest('hex')
    const nonEmptyKey = createHash('sha256').update('non-empty').digest('hex')
    mkdirSync(store, { recursive: true, mode: 0o700 })
    chmodSync(store, 0o700)
    mkdirSync(hub, { recursive: true, mode: 0o700 })
    mkdirSync(join(store, targetKey), { mode: 0o700 })
    chmodSync(join(store, targetKey), 0o700)
    mkdirSync(join(store, otherKey), { mode: 0o700 })
    chmodSync(join(store, otherKey), 0o700)
    mkdirSync(join(store, nonEmptyKey), { mode: 0o700 })
    chmodSync(join(store, nonEmptyKey), 0o700)
    writeFileSync(join(store, nonEmptyKey, 'leak.txt'), 'secret')
    writeFileSync(join(store, 'not-a-hash'), 'secret')
    writeFileSync(join(hub, 'hub.json'), '{"secret":"hub-token"}')
    writeFileSync(join(fleetDir, 'daemon', 'token'), 'daemon-token')
    writeFileSync(join(fleetDir, 'demo.sock'), '')

    const retained = cleanupFleetDirectory({
        directory: fleetDir,
        retainQuarantine: true,
        avdHome: sandbox.avdHome,
        markerKey: targetKey,
    })
    assert.equal(retained.retained, true)
    assert.equal(retained.count, 1)
    assert.equal(existsSync(fleetDir), false)

    const destStore = join(sandbox.avdHome, 'quarantine', 'FleetShutdown')
    assert.deepEqual(readdirSync(destStore), [targetKey])
    assert.equal(lstatSync(join(sandbox.avdHome, 'quarantine')).mode & 0o777, 0o700)
    assert.equal(lstatSync(destStore).mode & 0o777, 0o700)
    assert.equal(lstatSync(join(destStore, targetKey)).mode & 0o777, 0o700)
    assert.deepEqual(readdirSync(join(destStore, targetKey)), [])

    // Symlinked quarantine destination is rejected.
    const symlinkAvd = mkdtempSync(join(sandbox.root, 'avd-sym-'))
    symlinkSync(sandbox.root, join(symlinkAvd, 'quarantine'))
    const fleetDir2 = mkdtempSync(join(sandbox.root, 'tf2-'))
    const store2 = join(fleetDir2, 'daemon', 'FleetShutdown')
    mkdirSync(join(store2, targetKey), { recursive: true, mode: 0o700 })
    chmodSync(store2, 0o700)
    chmodSync(join(store2, targetKey), 0o700)
    assert.throws(
        () => retainAndroidBootQuarantine({ directory: fleetDir2, avdHome: symlinkAvd, markerKey: targetKey }),
        /unsafe quarantine destination directory/,
    )

    // Missing FleetShutdown is a clean no-op.
    const emptyFleet = mkdtempSync(join(sandbox.root, 'tf-empty-'))
    assert.deepEqual(retainAndroidBootQuarantine({ directory: emptyFleet, avdHome: sandbox.avdHome, markerKey: targetKey }), {
        retained: false, count: 0,
    })

    // Confirm test-flow-fleet.mjs wires cleanupFleetDirectory and held session checks.
    const fleetScript = readFileSync(resolve('Scripts/test-flow-fleet.mjs'), 'utf8')
    assert.match(fleetScript, /cleanupFleetDirectory\(\{/)
    assert.match(fleetScript, /assertHeldBrowserSession\(/)
    assert.match(fleetScript, /fleetHosts/)
})

test('test-flow-live.sh post-wrapper wiring retains quarantine marker and accounting on failure without credentials', t => {
    const liveScript = readFileSync(resolve('Scripts/test-flow-live.sh'), 'utf8')
    assert.match(liveScript, /preserve_accounting=0/)
    assert.match(liveScript, /if \[\[ \$preserve_accounting == 1 \]\]; then/)
    assert.match(liveScript, /TETHER_TEST_BROWSER_BOOT_LOSS/)
    assert.match(liveScript, /node Scripts\/fixtures\/android-boot-receipt\.mjs verify "\$ANDROID_AVD_HOME\/browser-boot-loss\.json" "\$name"/)
    assert.match(liveScript, /Verified original emulator process exit after test wrapper cleanup\./)

    const sandbox = makeSandbox(t)
    const root = sandbox.root
    for (const folder of ['bin', 'Scripts/fixtures', 'build/standalone/bin', 'build/fleet/bin']) {
        mkdirSync(join(root, folder), { recursive: true })
    }
    const stub = (name, body) => writeFileSync(join(root, name), '#!/bin/bash\nset -euo pipefail\n' + body + '\n', { mode: 0o700 })
    writeFileSync(join(root, 'Scripts/test-flow-live.sh'), liveScript)
    for (const name of ['android-announcement.mjs', 'android-boot-receipt.mjs', 'fleet-host-loss.mjs', 'fleet-shutdown.mjs', 'fleet-diagnostics.mjs']) {
        copyFileSync(resolve('Scripts/fixtures', name), join(root, 'Scripts/fixtures', name))
    }
    writeFileSync(join(root, 'Scripts/fixtures/live-report.mjs'), `
        export function verifyLiveReport(env, file) {
            if (env.STUB_BAD_REPORT === '1') throw new Error('bad junit report')
            if (env.TETHER_FRAME_MODE !== 'suite' || file !== env.TEST_DIR + '/results.xml') throw new Error('Wrong report')
        }
    `)
    for (const binary of ['build/standalone/bin/tether', 'build/standalone/bin/tether-daemon', 'build/fleet/bin/tether-fleet']) {
        stub(binary, 'exit 99')
    }
    symlinkSync(process.execPath, join(root, 'bin/node'))
    stub('bin/uuidgen', 'echo 01234567-abc0-4000-9000-000000000000')
    stub('bin/mktemp', '[[ "$*" == "-d -t tether-live-flow" ]]; echo "$TEST_DIR"')
    stub('Scripts/heavy.sh', 'exit 0')
    const markerKey = createHash('sha256').update(AVD).digest('hex')
    stub('Scripts/with-emulator.sh', `
        [[ "$1" == --no-boot && "$2" == "${AVD}" && "$ANDROID_AVD_HOME" == "$TEST_DIR/avd" ]]
        if [[ -f "$TEST_DIR/receipt" ]]; then
            cp "$TEST_DIR/receipt" "$ANDROID_AVD_HOME/browser-boot-loss.json"
        fi
        # Execute the real Node teardown helper against a synthetic Fleet root with a pending marker and fake credentials.
        node --input-type=module <<'NODE'
import { createHash } from 'node:crypto'
import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { cleanupFleetDirectory } from './Scripts/fixtures/fleet-shutdown.mjs'
const fleetRoot = process.env.FLEET_ROOT
const key = createHash('sha256').update(${JSON.stringify(AVD)}).digest('hex')
mkdirSync(join(fleetRoot, 'daemon', 'FleetShutdown', key), { recursive: true, mode: 0o700 })
mkdirSync(join(fleetRoot, 'hub'), { recursive: true, mode: 0o700 })
writeFileSync(join(fleetRoot, 'hub', 'hub.json'), 'FAKE_HUB_SECRET_SENTINEL')
writeFileSync(join(fleetRoot, 'daemon', 'token'), 'FAKE_DAEMON_TOKEN_SENTINEL')
cleanupFleetDirectory({
    directory: fleetRoot,
    retainQuarantine: true,
    avdHome: process.env.ANDROID_AVD_HOME,
    markerKey: key,
})
NODE
        echo 'ℹ duration_ms 12.34'
        exit "$STUB_EXIT"
    `)
    const killShim = join(root, 'no-signal-shim.mjs')
    const unusedPid = 42099
    writeFileSync(killShim, `
        process.kill = (pid, sig) => {
            if (sig !== 0 || pid !== ${unusedPid}) throw new Error('unexpected process check')
            throw Object.assign(new Error('ESRCH'), { code: 'ESRCH' })
        }
    `)
    const runShell = ({ exitCode = '0', writeValid = false, stale = false, badReport = false }) => {
        const scratch = mkdtempSync(join(root, 'scratch-'))
        const fleetRoot = mkdtempSync(join(root, 'fleet-root-'))
        const receiptPath = join(scratch, 'avd/browser-boot-loss.json')
        const retainedMarker = join(scratch, 'avd/quarantine/FleetShutdown', markerKey)
        if (writeValid) {
            saveReceipt(join(scratch, 'receipt'), validReceipt(sandbox, { pid: unusedPid, announcementFile: `pid_${unusedPid}.ini` }))
        }
        const staleFile = stale && writeAnnouncement(sandbox.homeRunning, unusedPid, sdkAnnouncement())
        try {
            const result = spawnSync('/bin/bash', ['Scripts/test-flow-live.sh', 'android-suite'], {
                cwd: root,
                encoding: 'utf8',
                timeout: 15000,
                env: {
                    PATH: join(root, 'bin') + ':/usr/bin:/bin',
                    HOME: sandbox.home,
                    TMPDIR: sandbox.tmp,
                    NODE_OPTIONS: '--import=' + pathToFileURL(killShim).href,
                    TEST_DIR: scratch,
                    FLEET_ROOT: fleetRoot,
                    STUB_EXIT: exitCode,
                    STUB_BAD_REPORT: badReport ? '1' : '0',
                    TETHER_TEST_BROWSER_BOOT_LOSS: '1',
                },
            })
            assert.ifError(result.error)
            return { scratch, fleetRoot, receiptPath, retainedMarker, result }
        } finally {
            if (staleFile) rmSync(staleFile)
        }
    }

    const assertNoSentinels = dir => {
        for (const entry of readdirSync(dir, { withFileTypes: true })) {
            const full = join(dir, entry.name)
            if (entry.isDirectory()) assertNoSentinels(full)
            else {
                const text = readFileSync(full, 'utf8')
                assert.ok(!text.includes('FAKE_HUB_SECRET_SENTINEL'))
                assert.ok(!text.includes('FAKE_DAEMON_TOKEN_SENTINEL'))
            }
        }
    }

    // Success case: terminal line printed after duration_ms, scratch and Fleet root removed.
    const ok = runShell({ writeValid: true })
    assert.equal(ok.result.status, 0, ok.result.stderr)
    const lines = ok.result.stdout.trim().split('\n')
    assert.deepEqual(lines, ['ℹ duration_ms 12.34', ANDROID_BOOT_LOSS_TERMINAL_RECEIPT])
    assert.equal(existsSync(ok.scratch), false)
    assert.equal(existsSync(ok.fleetRoot), false)

    // Missing receipt (failure before receipt write): marker retained, Fleet root and credentials removed.
    const missing = runShell({ writeValid: false })
    assert.notEqual(missing.result.status, 0)
    assert.doesNotMatch(missing.result.stdout, /Verified original emulator process exit/)
    assert.match(missing.result.stderr, /missing receipt/)
    assert.match(missing.result.stderr, /retaining scratch accounting/)
    assert.equal(existsSync(missing.fleetRoot), false)
    assert.equal(existsSync(missing.retainedMarker), true)
    assertNoSentinels(missing.scratch)

    // Stale announcement: marker and receipt retained, Fleet root and credentials removed.
    const stale = runShell({ writeValid: true, stale: true })
    assert.notEqual(stale.result.status, 0)
    assert.doesNotMatch(stale.result.stdout, /Verified original emulator process exit/)
    assert.match(stale.result.stderr, /stale emulator announcement/)
    assert.match(stale.result.stderr, /retaining scratch accounting/)
    assert.equal(existsSync(stale.fleetRoot), false)
    assert.equal(existsSync(stale.retainedMarker), true)
    assert.equal(existsSync(stale.receiptPath), true)
    assertNoSentinels(stale.scratch)

    // Wrapper failure after recording receipt: marker and receipt retained, Fleet root and credentials removed.
    const failed = runShell({ exitCode: '70', writeValid: true })
    assert.equal(failed.result.status, 70)
    assert.doesNotMatch(failed.result.stdout, /Verified original emulator process exit/)
    assert.match(failed.result.stderr, /retaining scratch accounting/)
    assert.equal(existsSync(failed.fleetRoot), false)
    assert.equal(existsSync(failed.retainedMarker), true)
    assert.equal(existsSync(failed.receiptPath), true)
    assertNoSentinels(failed.scratch)

    // JUnit report verifier failure after receipt verifier passed: marker and receipt retained.
    const badReport = runShell({ writeValid: true, badReport: true })
    assert.notEqual(badReport.result.status, 0)
    assert.match(badReport.result.stderr, /retaining scratch accounting/)
    assert.equal(existsSync(badReport.fleetRoot), false)
    assert.equal(existsSync(badReport.retainedMarker), true)
    assert.equal(existsSync(badReport.receiptPath), true)
    assertNoSentinels(badReport.scratch)
})
