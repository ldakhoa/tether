// Only the shared daemon started by this isolated suite. The test never kills a guest.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { basename, dirname, join, resolve, sep } from 'node:path'
import { chmodSync, existsSync, lstatSync, mkdirSync, readdirSync, rmdirSync, rmSync } from 'node:fs'
import { simulatorBootStages } from './fleet-diagnostics.mjs'
import { emulatorChildPID, guestPID } from './fleet-host-loss.mjs'
import {
    androidAnnouncementDirs,
    findAndroidAnnouncement,
    validateAndroidBootReceipt,
    writeAndroidBootReceipt,
} from './android-boot-receipt.mjs'

const UUID_PATTERN = /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i
const MARKER_KEY_PATTERN = /^[0-9a-f]{64}$/
const MAX_DEVICE_ID = 256

function isValidHostId(value) {
    return typeof value === 'string' && value.length > 0 && value.trim() === value && !value.includes('/')
}

function isValidDeviceId(value) {
    return typeof value === 'string' && value.length > 0 && value.trim() === value && value.length <= MAX_DEVICE_ID
}

// Match Core/crates/tether-hub/src/http/devices.rs and secrets.rs::hash.
export function fleetDeviceSessionId(hostId, deviceId) {
    if (!isValidHostId(hostId)) throw new Error('invalid boot host')
    if (!isValidDeviceId(deviceId)) throw new Error('invalid boot device')
    return createHash('sha256').update(`fleet-device:${hostId}/${deviceId}`).digest('base64url')
}

// Resolve and pin the exact host ID and native device ID from /api/fleet
// against the hub's derived inventory session key. Never match by display name.
export function resolvePinnedBootTarget(hosts, { hostName, deviceId, inventorySessionId } = {}) {
    if (!isValidDeviceId(deviceId)) throw new Error('missing boot device')
    if (typeof inventorySessionId !== 'string' || !inventorySessionId.trim()) {
        throw new Error('missing boot session')
    }
    if (!Array.isArray(hosts)) throw new Error('missing boot session')
    const matches = []
    for (const hostEntry of hosts) {
        if (!isValidHostId(hostEntry?.id)) continue
        if (hostName !== undefined && hostEntry?.name !== hostName) continue
        if (!Array.isArray(hostEntry?.devices)) continue
        for (const device of hostEntry.devices) {
            if (device?.id !== deviceId) continue
            if (fleetDeviceSessionId(hostEntry.id, device.id) !== inventorySessionId) continue
            matches.push({
                hostId: hostEntry.id,
                hostName: hostEntry.name,
                deviceId: device.id,
                inventorySessionId,
            })
        }
    }
    if (!matches.length) throw new Error('missing boot session')
    if (matches.length !== 1) throw new Error('ambiguous boot session')
    return matches[0]
}

// The last observation must still match the target, including its original
// revision. Keep volatile inventory fields out of assertion diagnostics.
export function assertBootInventory(inventory, target, android) {
    const rows = inventory.filter(item => item.sessionId === target.sessionId)
    const [row] = rows
    if (rows.length !== 1 || row.revision !== target.revision || row.name !== target.name) {
        throw new Error('boot inventory changed')
    }
    if (android && row.state === 'booted') throw new Error('missed emulator boot window')
    if (row.busy !== true || !(row.state === 'booting' || (!android && row.state === 'booted'))) {
        throw new Error('boot session not held')
    }
}

// Match the initiating QA browser's member and session against /api/fleet by exact
// host ID, device ID and derived inventory key without echoing identifiers in errors.
export function assertHeldBrowserSession(hosts, {
    hostId,
    host,
    deviceId,
    inventorySessionId,
    sessionId,
    memberId,
    readSessionId,
    allowBooted = false,
} = {}) {
    if (typeof memberId !== 'string' || !memberId.trim()
        || typeof sessionId !== 'string' || !UUID_PATTERN.test(sessionId)) {
        throw new Error('missing browser session')
    }
    if (!isValidHostId(hostId) || !isValidDeviceId(deviceId)
        || typeof inventorySessionId !== 'string' || !inventorySessionId.trim()) {
        throw new Error('missing boot target')
    }
    if (fleetDeviceSessionId(hostId, deviceId) !== inventorySessionId) {
        throw new Error('boot target mismatch')
    }
    if (typeof readSessionId === 'function' && readSessionId() !== sessionId) {
        throw new Error('browser session changed during boot')
    }
    if (!Array.isArray(hosts)) throw new Error('missing boot session')
    const matches = []
    for (const hostEntry of hosts) {
        if (hostEntry?.id !== hostId) continue
        if (host !== undefined && hostEntry?.name !== host) continue
        if (!Array.isArray(hostEntry?.devices)) continue
        for (const device of hostEntry.devices) {
            if (device?.id === deviceId) matches.push(device)
        }
    }
    if (!matches.length) throw new Error('missing boot session')
    if (matches.length !== 1) throw new Error('ambiguous boot session')
    const [device] = matches
    if (!allowBooted && device.state === 'booted') throw new Error('missed emulator boot window')
    const session = device.session
    if (!session || typeof session !== 'object' || Array.isArray(session)) {
        throw new Error('boot session not held')
    }
    if (session.holder !== 'member') throw new Error('boot session holder mismatch')
    if (session.state !== 'held') throw new Error('boot session not held')
    if (session.id !== sessionId) throw new Error('boot session replaced')
    if (session.member?.id !== memberId) throw new Error('boot session holder mismatch')
    return allowBooted ? (device.state === 'booting' || device.state === 'booted') : device.state === 'booting'
}

// Synchronous recheck of the exact Android emulator child and its SDK announcement.
// Called immediately after the last async checks and before daemon SIGKILL.
export function assertFreshAndroidBoot({
    daemon,
    pid,
    avd,
    announcementDir,
    announcementDirs,
    env = process.env,
    resolveGuestPID,
} = {}) {
    if (!Number.isSafeInteger(pid) || pid <= 1 || !Number.isSafeInteger(daemon?.pid) || daemon.pid <= 1) {
        throw new Error('invalid emulator boot observation')
    }
    if (typeof announcementDir !== 'string' || !announcementDir.trim()) {
        throw new Error('mismatched announcement')
    }
    const child = resolveGuestPID ?? emulatorChildPID
    if (child(daemon.pid, { launching: true }) !== pid) {
        throw new Error('emulator child exited or changed before interruption')
    }
    const dirs = announcementDirs ?? androidAnnouncementDirs(env)
    let match
    try {
        match = findAndroidAnnouncement({ pid, avd, announcementDirs: dirs, launching: false })
    } catch {
        throw new Error('emulator announcement missing or changed before interruption')
    }
    if (!match || match.dir !== resolve(announcementDir)) {
        throw new Error('emulator announcement missing or changed before interruption')
    }
    return match
}

function isValidMarkerKey(value) {
    return typeof value === 'string' && MARKER_KEY_PATTERN.test(value)
}

function isOwnedDir(info) {
    return Boolean(info) && info.isDirectory() && info.uid === process.getuid()
}

function isExactPrivateDir(info) {
    return isOwnedDir(info) && (info.mode & 0o7777) === 0o700
}

function lstatOrNull(path, message) {
    try {
        return lstatSync(path)
    } catch (error) {
        if (error?.code === 'ENOENT') return null
        throw new Error(message)
    }
}

export function bootMarkerPresent(path) {
    return lstatOrNull(path, 'cannot inspect boot marker') !== null
}

// Pin both directory identities at admission. An unsafe or unrelated
// marker can make the worker refuse claims too, without proving that
// this operation remained quarantined across the restart.
export function observeBootMarker(marker) {
    const store = dirname(marker)
    if (basename(store) !== 'FleetShutdown' || !isValidMarkerKey(basename(marker))) {
        throw new Error('invalid boot marker')
    }
    function inspect() {
        const directory = lstatOrNull(store, 'unsafe shutdown store')
        if (!isExactPrivateDir(directory)) throw new Error('unsafe shutdown store')
        const entry = lstatOrNull(marker, 'unsafe shutdown marker')
        if (!isExactPrivateDir(entry)) throw new Error('unsafe shutdown marker')
        if (listDirOrThrow(marker, 'unsafe shutdown marker').length) throw new Error('nonempty shutdown marker')
        return [directory, entry]
    }
    const original = inspect()
    return () => {
        const current = inspect()
        if (original.some(({ dev, ino }, index) => current[index].dev !== dev || current[index].ino !== ino)) {
            throw new Error('shutdown marker or store changed')
        }
    }
}

function listDirOrThrow(path, message) {
    try {
        return readdirSync(path)
    } catch {
        throw new Error(message)
    }
}

function inspectPrivateMarker(path, { required, missingMessage, unsafeMessage, nonemptyMessage }) {
    const info = lstatOrNull(path, unsafeMessage)
    if (!info) {
        if (required) throw new Error(missingMessage)
        return false
    }
    if (!isExactPrivateDir(info)) throw new Error(unsafeMessage)
    if (listDirOrThrow(path, unsafeMessage).length !== 0) throw new Error(nonemptyMessage)
    return true
}

function ensurePrivateDestinationDir(path) {
    const existing = lstatOrNull(path, 'unsafe quarantine destination directory')
    if (existing) {
        if (!isExactPrivateDir(existing)) {
            throw new Error('unsafe quarantine destination directory')
        }
        return false
    }
    try {
        mkdirSync(path, { mode: 0o700 })
        chmodSync(path, 0o700)
    } catch {
        throw new Error('unsafe quarantine destination directory')
    }
    const created = lstatOrNull(path, 'unsafe quarantine destination directory')
    if (!isExactPrivateDir(created)) {
        throw new Error('unsafe quarantine destination directory')
    }
    return true
}

function isSameOrWithin(path, parent) {
    const target = resolve(path)
    const base = resolve(parent)
    return target === base || target.startsWith(base + sep)
}

function removePathSafely(path) {
    try {
        rmSync(path, { recursive: true, force: true })
        return true
    } catch {
        return false
    }
}

function removeChildrenExcept(dirPath, keepName) {
    let info
    try {
        info = lstatSync(dirPath, { throwIfNoEntry: false })
    } catch {
        return false
    }
    if (!info || !info.isDirectory()) return true
    let entries
    try {
        entries = readdirSync(dirPath)
    } catch {
        return false
    }
    let ok = true
    for (const entry of entries) {
        if (entry === keepName) continue
        if (!removePathSafely(join(dirPath, entry))) ok = false
    }
    return ok
}

function removeUnrelatedState({ directory, hubState, preserveMarker }) {
    let ok = true
    const hasDir = typeof directory === 'string' && directory.length > 0
    if (typeof hubState === 'string' && hubState.length > 0) {
        const insideDir = hasDir && isSameOrWithin(hubState, directory)
        const overlapsPreserved = preserveMarker && hasDir && (
            isSameOrWithin(directory, hubState)
            || isSameOrWithin(hubState, join(directory, 'daemon', 'FleetShutdown'))
            || resolve(hubState) === resolve(directory, 'daemon')
        )
        if (!preserveMarker || (!insideDir && !overlapsPreserved)) {
            if (!removePathSafely(hubState)) ok = false
        }
    }
    if (!hasDir) return ok
    if (!preserveMarker) {
        if (!removePathSafely(directory)) ok = false
        return ok
    }
    // Preserve directory/daemon/FleetShutdown without following symlinks while
    // removing unrelated videos, internal hub state and daemon credentials.
    let rootInfo
    try {
        rootInfo = lstatSync(directory, { throwIfNoEntry: false })
    } catch {
        return false
    }
    if (!rootInfo || !rootInfo.isDirectory()) return ok
    if (!removeChildrenExcept(directory, 'daemon')) ok = false
    if (!removeChildrenExcept(join(directory, 'daemon'), 'FleetShutdown')) ok = false
    return ok
}

// Retain only empty 0o700 FleetShutdown marker directories owned by this user
// under ANDROID_AVD_HOME/quarantine/FleetShutdown. Never copy hub state, tokens or files.
export function retainAndroidBootQuarantine({ directory, avdHome, markerKey, required = false } = {}) {
    if (markerKey !== undefined && !isValidMarkerKey(markerKey)) {
        throw new Error('invalid quarantine marker key')
    }
    if (required && !isValidMarkerKey(markerKey)) {
        throw new Error('missing quarantine marker key')
    }
    if (!directory || !avdHome) {
        if (required) {
            throw new Error(directory ? 'missing quarantine destination directory' : 'missing quarantine marker directory')
        }
        return { retained: false, count: 0 }
    }
    if (typeof directory !== 'string') {
        throw new Error('unsafe quarantine marker directory')
    }
    if (typeof avdHome !== 'string') {
        throw new Error('unsafe quarantine destination directory')
    }
    const dirInfo = lstatOrNull(directory, 'unsafe quarantine marker directory')
    if (!dirInfo) {
        if (required) throw new Error('missing quarantine marker directory')
        return { retained: false, count: 0 }
    }
    if (!isOwnedDir(dirInfo)) {
        throw new Error('unsafe quarantine marker directory')
    }
    const daemonDir = join(directory, 'daemon')
    const daemonInfo = lstatOrNull(daemonDir, 'unsafe quarantine marker directory')
    if (!daemonInfo) {
        if (required) throw new Error('missing quarantine marker directory')
        return { retained: false, count: 0 }
    }
    if (!isOwnedDir(daemonInfo)) {
        throw new Error('unsafe quarantine marker directory')
    }
    const sourceRoot = join(daemonDir, 'FleetShutdown')
    const rootInfo = lstatOrNull(sourceRoot, 'unsafe quarantine marker directory')
    if (!rootInfo) {
        if (required) throw new Error('missing quarantine marker directory')
        return { retained: false, count: 0 }
    }
    if (!isExactPrivateDir(rootInfo)) {
        throw new Error('unsafe quarantine marker directory')
    }
    const keys = []
    if (markerKey) {
        const present = inspectPrivateMarker(join(sourceRoot, markerKey), {
            required,
            missingMessage: 'missing quarantine marker',
            unsafeMessage: 'unsafe quarantine marker',
            nonemptyMessage: 'nonempty quarantine marker',
        })
        if (!present) return { retained: false, count: 0 }
        keys.push(markerKey)
    } else {
        const entries = listDirOrThrow(sourceRoot, 'unsafe quarantine marker directory')
        for (const entry of entries) {
            if (!isValidMarkerKey(entry)) continue
            const candidate = join(sourceRoot, entry)
            const info = lstatOrNull(candidate, 'unsafe quarantine marker')
            if (!info || !isExactPrivateDir(info)) continue
            if (listDirOrThrow(candidate, 'unsafe quarantine marker').length !== 0) continue
            keys.push(entry)
        }
        if (!keys.length) return { retained: false, count: 0 }
    }
    const avdInfo = lstatOrNull(avdHome, 'unsafe quarantine destination directory')
    if (!isOwnedDir(avdInfo)) {
        throw new Error('unsafe quarantine destination directory')
    }
    const destRoot = join(avdHome, 'quarantine')
    const destStore = join(destRoot, 'FleetShutdown')
    let createdRoot = false
    let createdStore = false
    const createdMarkers = []
    try {
        createdRoot = ensurePrivateDestinationDir(destRoot)
        createdStore = ensurePrivateDestinationDir(destStore)
        let copied = 0
        for (const key of keys) {
            const destMarker = join(destStore, key)
            const existing = lstatOrNull(destMarker, 'unsafe quarantine destination directory')
            if (existing) {
                if (!isExactPrivateDir(existing)) {
                    throw new Error('unsafe quarantine destination directory')
                }
                if (listDirOrThrow(destMarker, 'unsafe quarantine destination directory').length !== 0) {
                    throw new Error('unsafe quarantine destination directory')
                }
            } else {
                try {
                    mkdirSync(destMarker, { mode: 0o700 })
                    chmodSync(destMarker, 0o700)
                } catch {
                    throw new Error('unsafe quarantine destination directory')
                }
                createdMarkers.push(destMarker)
                const created = lstatOrNull(destMarker, 'unsafe quarantine destination directory')
                if (!isExactPrivateDir(created)
                    || listDirOrThrow(destMarker, 'unsafe quarantine destination directory').length !== 0) {
                    throw new Error('unsafe quarantine destination directory')
                }
                copied++
            }
            try {
                inspectPrivateMarker(join(sourceRoot, key), {
                    required: true,
                    missingMessage: 'quarantine marker changed during retention',
                    unsafeMessage: 'quarantine marker changed during retention',
                    nonemptyMessage: 'quarantine marker changed during retention',
                })
            } catch {
                throw new Error('quarantine marker changed during retention')
            }
        }
        return { retained: true, count: copied, path: destStore, keys }
    } catch (error) {
        for (const createdMarker of createdMarkers.reverse()) {
            try { rmdirSync(createdMarker) } catch {}
        }
        if (createdStore) {
            try { rmdirSync(destStore) } catch {}
        }
        if (createdRoot) {
            try { rmdirSync(destRoot) } catch {}
        }
        throw error
    }
}

// Retain narrow Android browser boot-loss quarantine markers before deleting the Fleet temp root.
// When retention fails, preserve the unresolved source marker while independently removing unrelated state.
export function cleanupFleetDirectory({
    directory,
    videoRoot,
    hubState,
    retainQuarantine = false,
    requireQuarantine = retainQuarantine,
    avdHome,
    markerKey,
} = {}) {
    let retention = { retained: false, count: 0 }
    let retentionError
    if (retainQuarantine) {
        try {
            retention = retainAndroidBootQuarantine({
                directory,
                avdHome,
                markerKey,
                required: requireQuarantine,
            })
            if (requireQuarantine && (!retention?.retained
                || !Array.isArray(retention.keys)
                || retention.keys.length !== 1
                || retention.keys[0] !== markerKey)) {
                throw new Error('failed to retain quarantine marker')
            }
        } catch (error) {
            retentionError = error instanceof Error
                ? error
                : new Error('failed to retain quarantine marker')
        }
    }
    const cleaned = removeUnrelatedState({
        directory,
        videoRoot,
        hubState,
        preserveMarker: Boolean(retentionError),
    })
    if (retentionError) throw retentionError
    if (!cleaned) throw new Error('failed to remove fleet state')
    return retention
}

function simulatorState({ deviceSet, liveName }) {
    const inventory = JSON.parse(execFileSync('xcrun', [
        'simctl', '--set', deviceSet, 'list', 'devices', '-j',
    ], { timeout: 15_000 }))
    const matches = Object.values(inventory.devices).flat().filter(row => row.udid === process.env.TETHER_SIM_UDIDS)
    assert.equal(matches.length, 1)
    assert.ok(matches[0].name === liveName, 'simulator name changed')
    return matches[0].state
}

function stopped(native) {
    return native.guest ? native.guest.gone(native.pid) : simulatorState(native) === 'Shutdown'
}

export function confirmNativeShutdown(native) {
    assert.ok(stopped(native), 'native device still running')
}

// Whether the Mac's last boot in `stages` is still under way: it started and has not reported ready.
function bootUnderWay(stages) {
    const started = stages.lastIndexOf('starting')
    return started >= 0 && !stages.slice(started).includes('ready')
}

// Whether an interruption now lands inside the Mac's boot of a shared simulator.
// CoreSimulator reports Booted long before the Mac's boot ends: the Mac still waits for
// bootstatus, the first frame and SpringBoard. A simulator that has booted before can pass
// through Booting faster than one inventory read, so Booted counts while the daemon's last
// boot has not reported ready. Returns undefined while the native boot has not started.
export function simulatorBootWindow(state, stages) {
    if (state === 'Booting') return 'Booting'
    if (state !== 'Booted') return
    assert.ok(bootUnderWay(stages), 'missed simulator boot window')
    return 'Booted, Mac at ' + stages.at(-1)
}

// The boot stages the daemon has reported since `since` of them. A blocking inventory read, or
// an interruption that has only just returned, leaves the daemon's latest records unread until
// this process handles its input again, so wait for that first.
async function bootStagesSince(daemon, since) {
    await new Promise(resolve => setTimeout(resolve, 20))
    return simulatorBootStages(daemon.output).slice(since)
}

// How many boot stages the daemon has reported, to pass as `since` before asking for a boot:
// an earlier boot on the same daemon then cannot stand in for the one being interrupted.
export function bootStageCount(daemon) {
    return simulatorBootStages(daemon.output).length
}

// The window is checked a moment before the interruption, and a boot can finish in that moment.
// Call this once the interruption has happened: the Mac's boot must still have been under way.
export async function confirmBootInterrupted({
    android,
    daemon,
    since = 0,
    receipt,
    requireReceipt = false,
    expectedAvd,
    checkRow,
    env = process.env,
}) {
    if (android) {
        if (requireReceipt || receipt !== undefined) {
            validateAndroidBootReceipt(receipt, { expectedAvd, expectedDaemonPid: daemon?.pid, env })
            if (checkRow) {
                const observed = await checkRow()
                if (observed?.state === 'booted') {
                    throw new Error('emulator boot finished before the interruption')
                }
                if (observed !== undefined && observed.state !== 'booting') {
                    throw new Error('unexpected emulator state before the interruption')
                }
                return {
                    receipt,
                    basis: 'last-observed-hub-state',
                    observedState: observed ? 'booting' : 'withdrawn',
                    nativeCompletionKnown: false,
                }
            }
            return {
                receipt,
                basis: 'last-observed-hub-state',
                observedState: 'unchecked',
                nativeCompletionKnown: false,
            }
        }
        return
    }
    const stages = await bootStagesSince(daemon, since)
    assert.ok(bootUnderWay(stages), 'simulator boot finished before the interruption: ' + stages.join(', '))
}

export async function waitForNativeBoot({
    android,
    daemon,
    target,
    deviceSet,
    liveName,
    until,
    progress,
    since = 0,
    receiptPath,
    inventoryRows,
    fleetHosts,
    expectedSession,
    env = process.env,
    resolveGuestPID,
}) {
    if (android) {
        if (!receiptPath) {
            return until('native emulator launch', () => guestPID(daemon.pid, target.name, { launching: true }))
        }
        if (typeof inventoryRows !== 'function' || typeof fleetHosts !== 'function'
            || !target.sessionId || !target.revision || !target.host || !target.name) {
            throw new Error('missing boot inventory')
        }
        if (!expectedSession || typeof expectedSession.memberId !== 'string' || !expectedSession.memberId.trim()
            || typeof expectedSession.sessionId !== 'string' || !UUID_PATTERN.test(expectedSession.sessionId)) {
            throw new Error('missing browser session')
        }
        if (!isValidHostId(expectedSession.hostId) || !isValidDeviceId(expectedSession.deviceId)
            || expectedSession.deviceId !== target.name
            || fleetDeviceSessionId(expectedSession.hostId, expectedSession.deviceId) !== target.sessionId) {
            throw new Error('boot target mismatch')
        }
        // Check the exact child independently of where the SDK announces it.
        const child = resolveGuestPID ?? emulatorChildPID
        const pid = await until('native emulator launch', () => child(daemon.pid, { launching: true }))
        const announcementDirs = androidAnnouncementDirs(env)
        const announcement = await until('native emulator announcement and booting phase', async () => {
            const rows = (await inventoryRows()).filter(item => item.sessionId === target.sessionId)
            if (!rows.length) return undefined
            const [row] = rows
            if (rows.length !== 1 || row.revision !== target.revision || row.name !== target.name) {
                throw new Error('boot inventory changed')
            }
            if (row.state === 'booted') throw new Error('missed emulator boot window')
            if (row.state !== 'booting') return undefined
            if (row.busy !== true) throw new Error('boot session not held')
            const held = assertHeldBrowserSession(await fleetHosts(), {
                hostId: expectedSession.hostId,
                host: target.host,
                deviceId: expectedSession.deviceId,
                inventorySessionId: target.sessionId,
                allowBooted: false,
                ...expectedSession,
            })
            if (!held) return undefined
            return findAndroidAnnouncement({ pid, avd: target.name, announcementDirs, launching: true })
        })
        if (!announcement) throw new Error('emulator child changed during boot')
        if (typeof expectedSession.readSessionId === 'function'
            && expectedSession.readSessionId() !== expectedSession.sessionId) {
            throw new Error('browser session changed during boot')
        }
        assertFreshAndroidBoot({
            daemon,
            pid,
            avd: target.name,
            announcementDir: announcement.dir,
            announcementDirs,
            env,
            resolveGuestPID: child,
        })
        const receipt = writeAndroidBootReceipt(receiptPath, {
            avd: target.name,
            pid,
            daemonPid: daemon.pid,
            phase: 'booting',
            announcementDir: announcement.dir,
            announcementDirs,
            env,
        })
        progress?.('Native emulator boot phase: booting')
        return receipt
    } else {
        const window = await until('native simulator boot', async () => {
            const state = simulatorState({ deviceSet, liveName })
            return simulatorBootWindow(state, await bootStagesSince(daemon, since))
        })
        progress?.('Native simulator boot window: ' + window)
    }
}

async function checkShutdown(start, marker, fenced) {
    const state = dirname(dirname(marker))
    const child = start('tether-fleet', ['doctor', 'worker', '--state-dir', state, '--json'])
    await child.done
    assert.equal(child.exitCode, fenced ? 1 : 0)
    const output = child.output + child.errors
    assert.ok(!output.includes(state) && !output.includes(basename(marker)))
    const report = JSON.parse(child.output)
    assert.equal(report.ok, !fenced)
    assert.equal(report.common.find(check => check.id === 'shared_cleanup')?.status, fenced ? 'fail' : 'ok')
    assert.equal(existsSync(marker), fenced)
}

async function checkQuarantineRefusal(challenger, blocked) {
    const refusal = await challenger.call(blocked.sessionId, 'connect_device', { revision: blocked.revision }, true)
    assert.ok(typeof refusal === 'string' && refusal.includes('already in use'), 'expected quarantined device refusal')
}

// `boot`, for an interruption meant to land inside a boot: { android, since } as for
// confirmBootInterrupted.
export async function verifyQuarantine({ start, daemon, marker, pending, challenger, inventoryRows, restart, until, progress, boot }) {
    assert.ok(existsSync(marker), 'missed the pending operation window')
    const checkMarker = boot?.checkMarker ?? observeBootMarker(marker)
    checkMarker()
    if (typeof boot?.checkHeld === 'function') await boot.checkHeld()
    if (boot?.android && boot?.requireReceipt && typeof boot?.recheckBeforeKill !== 'function') {
        throw new Error('missing pre-kill android boot check')
    }
    if (typeof boot?.recheckBeforeKill === 'function') {
        const fresh = boot.recheckBeforeKill()
        if (fresh && typeof fresh.then === 'function') {
            throw new Error('pre-kill boot check must be synchronous')
        }
    }
    checkMarker()
    assert.ok(daemon.kill('SIGKILL'))
    await daemon.done
    assert.equal(daemon.signalCode, 'SIGKILL')
    if (boot) {
        const interrupted = await confirmBootInterrupted({ ...boot, daemon })
        if (interrupted?.basis === 'last-observed-hub-state') {
            progress?.('Android boot interruption based on last observed hub state ('
                + interrupted.observedState + '); native boot completion is not directly reported by Android')
        }
    }
    checkMarker()

    const row = async () => (await inventoryRows()).find(item => item.sessionId === pending.sessionId)
    const offline = () => until('interrupted Mac offline', async () => !(await row()))
    await offline()
    checkMarker()
    await checkShutdown(start, marker, true)
    checkMarker()
    progress('Worker doctor detected the pending shared shutdown without changing the marker')
    const replacement = restart()
    const blocked = await until('replacement Mac inventory', row)
    checkMarker()
    assert.ok(blocked.revision !== pending.revision, 'replacement revision unchanged')
    assert.equal(blocked.state, 'unavailable')
    assert.equal(blocked.busy, false)
    await checkQuarantineRefusal(challenger, blocked)
    checkMarker()
    progress('Replacement Mac denied the quarantined device after SIGKILL')

    return { row, blocked, replacement, offline }
}

export async function interruptShutdown(options) {
    const { native, challenger, until, marker, restart, progress } = options
    const { row, blocked, replacement, offline } = await verifyQuarantine(options)

    // Native shutdown may outlive both the daemon and its connector.
    // A power-state update alone cannot prove that the previous owner finished cleanup.
    await until('native device stopped after interruption', () => stopped(native), 120)
    const quarantined = await row()
    assert.equal(quarantined.state, 'unavailable')
    assert.ok(quarantined.revision === blocked.revision, 'quarantined revision changed')
    await checkQuarantineRefusal(challenger, blocked)

    // Simulate the documented manual procedure only in the disposable test state.
    assert.ok(replacement.kill('SIGTERM'))
    await replacement.done
    assert.equal(replacement.exitCode, 0)
    await offline()
    confirmNativeShutdown(native)
    rmdirSync(marker)
    await checkShutdown(options.start, marker, false)
    restart()
    const restored = await until('recovered Mac inventory', row)
    assert.ok(restored.revision !== blocked.revision, 'restored revision unchanged')
    assert.equal(restored.state, 'shutdown')
    assert.equal(restored.busy, false)
    progress('Native stop verified before manual recovery and fresh inventory')
}
