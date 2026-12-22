// Shared read-only discovery and native SDK announcement parsing for Android emulators.
// Matches Scripts/with-emulator.sh, AndroidSDK.swift (discoveryDirectories and RunningEmulator.init?)
// and AndroidParsing.swift (properties). Zero dependency on receipt or host-loss modules.
import { isatty } from 'node:tty'
import { execFileSync } from 'node:child_process'
import { closeSync, constants, fstatSync, lstatSync, openSync, readdirSync, readSync, realpathSync } from 'node:fs'
import { isAbsolute, join, posix, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

export const MAX_ANNOUNCEMENT_BYTES = 64 * 1024
const MAX_PROCESS_LIST_BYTES = 4 * 1024 * 1024
const MAX_RECEIPT_BYTES = 16 * 1024
const EMULATOR_EXECUTABLE = /^(?:emulator|emulator64-.+|qemu-system-.+)$/
const RECEIPT_SCHEMA = 1
const RECEIPT_KIND = 'android-browser-boot-loss'
const RECEIPT_PHASE = 'booting'
const RECEIPT_FILENAME = 'browser-boot-loss.json'

export class AnnouncementError extends Error {}

export function isValidPid(value) {
    return Number.isSafeInteger(value) && value > 1 && value <= 0x7fffffff
}

export function isFlowAvd(value) {
    return typeof value === 'string' && /^TetherTest-Flow-[0-9a-fA-F]{8}-[0-9a-fA-F]{3}$/.test(value)
}

export function isWorkerAvd(value) {
    return typeof value === 'string' && /^Fleet-CI-[a-f0-9-]{36}$/i.test(value)
}

// Match Scripts/with-emulator.sh and AndroidSDK.discoveryDirectories().
export function androidAnnouncementDirs(env = process.env) {
    const dirs = []
    if (env.HOME) dirs.push(join(env.HOME, 'Library/Caches/TemporaryItems/avd/running'))
    dirs.push(join(env.TMPDIR || '/tmp', 'avd/running'))
    return [...new Set(dirs)]
}

export function parseRunningEmulatorProcesses(listing) {
    if (typeof listing !== 'string' || !listing.trim()
        || Buffer.byteLength(listing, 'utf8') > MAX_PROCESS_LIST_BYTES) {
        throw new AnnouncementError('cannot check running emulators')
    }
    const pids = new Set()
    for (const rawLine of listing.split(/\r?\n/)) {
        if (!rawLine.trim()) continue
        const match = /^\s*(\d+)\s+(.+?)\s*$/.exec(rawLine)
        if (!match) throw new AnnouncementError('cannot check running emulators')
        const pid = Number(match[1])
        if (!Number.isSafeInteger(pid) || pid < 1 || pid > 0x7fffffff) {
            throw new AnnouncementError('cannot check running emulators')
        }
        const executable = posix.basename(match[2])
        if (!EMULATOR_EXECUTABLE.test(executable)) continue
        if (!isValidPid(pid)) throw new AnnouncementError('cannot check running emulators')
        pids.add(pid)
    }
    return [...pids].sort((a, b) => a - b)
}

export function readRunningEmulatorProcesses({ run = execFileSync } = {}) {
    let listing
    try {
        listing = run('/bin/ps', ['-axww', '-o', 'pid=,comm='], {
            encoding: 'utf8',
            timeout: 3000,
            stdio: 'pipe',
        })
    } catch {
        throw new AnnouncementError('cannot check running emulators')
    }
    return parseRunningEmulatorProcesses(listing)
}

// Check read-only /bin/ps executable inventory before each Android browser boot
// daemon launch. Initial launches pass no expectedPid and require zero running
// emulator processes; replacement launches allow only the exact owned PID.
export function assertAndroidHostLaunchAllowed({
    expectedPid,
    requireExpectedPid = false,
    run = execFileSync,
    listing,
} = {}) {
    if (expectedPid !== undefined && !isValidPid(expectedPid)) {
        throw new AnnouncementError('invalid pid')
    }
    const runningPids = listing !== undefined
        ? parseRunningEmulatorProcesses(listing)
        : readRunningEmulatorProcesses({ run })
    if (expectedPid === undefined) {
        if (runningPids.length) throw new AnnouncementError('unexpected running emulator')
        return { allowedPid: undefined, runningPids }
    }
    if (runningPids.some(pid => pid !== expectedPid)) {
        throw new AnnouncementError('unexpected running emulator')
    }
    if (requireExpectedPid && !runningPids.includes(expectedPid)) {
        throw new AnnouncementError('missing expected emulator')
    }
    return { allowedPid: expectedPid, runningPids }
}

export function launchAndroidHost(launch, options = {}) {
    if (typeof launch !== 'function') throw new AnnouncementError('invalid launch callback')
    assertAndroidHostLaunchAllowed(options)
    return launch()
}

function readStdinBounded(maxBytes = MAX_PROCESS_LIST_BYTES) {
    // Opening process.stdin can put the shell pipe into nonblocking mode.
    // Keep the descriptor blocking until EOF, including pauses between writes.
    if (isatty(0)) throw new AnnouncementError('cannot check running emulators')
    const chunks = []
    const scratch = Buffer.allocUnsafe(64 * 1024)
    let total = 0
    while (true) {
        let bytes
        try {
            bytes = readSync(0, scratch, 0, scratch.length, null)
        } catch (error) {
            if (error?.code === 'EOF') break
            throw new AnnouncementError('cannot check running emulators')
        }
        if (bytes === 0) break
        total += bytes
        if (total > maxBytes) throw new AnnouncementError('cannot check running emulators')
        chunks.push(Buffer.from(scratch.subarray(0, bytes)))
    }
    return Buffer.concat(chunks, total).toString('utf8')
}

export function readRegularFile(filePath, maxBytes, errorLabel, { expectedUid } = {}) {
    let fd
    try {
        fd = openSync(filePath, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
    } catch (error) {
        if (error?.code === 'ENOENT') return null
        throw new AnnouncementError(errorLabel)
    }
    try {
        const info = fstatSync(fd)
        if (!info.isFile() || info.nlink !== 1 || info.size <= 0 || info.size > maxBytes
            || (expectedUid !== undefined && info.uid !== expectedUid)) {
            throw new AnnouncementError(errorLabel)
        }
        const buffer = Buffer.alloc(info.size + 1)
        let total = 0
        while (total < buffer.length) {
            const bytes = readSync(fd, buffer, total, buffer.length - total)
            if (bytes === 0) break
            total += bytes
        }
        const after = fstatSync(fd)
        if (total !== info.size || after.size !== info.size || after.mtimeMs !== info.mtimeMs
            || after.uid !== info.uid || after.dev !== info.dev || after.ino !== info.ino) {
            throw new AnnouncementError(errorLabel)
        }
        return buffer.toString('utf8', 0, total)
    } finally {
        closeSync(fd)
    }
}

function stripPrivateSystemPrefix(targetPath) {
    if (targetPath.startsWith('/private/var/')) return targetPath.slice('/private'.length)
    if (targetPath.startsWith('/private/tmp/')) return targetPath.slice('/private'.length)
    return targetPath
}

function normalizeAbsoluteAvdDir(raw) {
    if (typeof raw !== 'string') return null
    const trimmed = raw.trim()
    if (!trimmed || trimmed.includes('\0') || !isAbsolute(trimmed)) return null
    const withoutTrailingSlash = trimmed.replace(/\/+$/, '')
    if (!withoutTrailingSlash) return null
    const segments = withoutTrailingSlash.split('/')
    if (segments.some(segment => segment === '.' || segment === '..')) return null
    return posix.resolve(withoutTrailingSlash)
}

function isOwnedRealDirectory(targetPath) {
    const info = lstatSync(targetPath)
    return info.isDirectory() && info.uid === process.getuid()
}

function matchesExpectedAvdDir(rawDir, expectedAvdHome, expectedAvd) {
    if (typeof expectedAvdHome !== 'string' || !isAbsolute(expectedAvdHome) || expectedAvdHome.includes('\0')) {
        return false
    }
    if (typeof expectedAvd !== 'string' || !expectedAvd || expectedAvd.includes('/')
        || expectedAvd.includes('\0') || expectedAvd === '.' || expectedAvd === '..') {
        return false
    }
    const normalizedRaw = normalizeAbsoluteAvdDir(rawDir)
    if (!normalizedRaw) return false
    if (posix.basename(normalizedRaw) !== `${expectedAvd}.avd`) return false
    const expectedPath = resolve(expectedAvdHome, `${expectedAvd}.avd`)
    try {
        if (!isOwnedRealDirectory(expectedPath)) return false
    } catch (error) {
        if (error?.code !== 'ENOENT') return false
    }
    if (normalizedRaw === expectedPath) return true
    if (stripPrivateSystemPrefix(normalizedRaw) !== stripPrivateSystemPrefix(expectedPath)) {
        return false
    }
    try {
        if (!isOwnedRealDirectory(normalizedRaw) || !isOwnedRealDirectory(expectedPath)) return false
        return realpathSync(normalizedRaw) === realpathSync(expectedPath)
    } catch {
        return false
    }
}

function parseAvdDirId(raw) {
    const trimmed = raw.trim()
    if (!trimmed) return null
    const withoutTrailingSlash = trimmed.replace(/\/+$/, '')
    if (!withoutTrailingSlash) return null
    const base = posix.basename(withoutTrailingSlash)
    if (!base.endsWith('.avd') || base.length <= 4) return null
    const id = base.slice(0, -4)
    return id || null
}

function parseStrictPort(raw, maxExclusive) {
    if (!/^\d+$/.test(raw)) return null
    const value = Number(raw)
    if (!Number.isSafeInteger(value) || value < 1 || value >= maxExclusive) return null
    return value
}

function allEqual(values) {
    return values.length <= 1 || values.every(value => value === values[0])
}

// Parse an emulator pid_<pid>.ini file with AndroidParsing.properties and
// RunningEmulator.init? rules, while rejecting contradictory identity metadata.
export function parseAndroidAnnouncement(contents, expectedAvd, expectedPid, { expectedAvdHome } = {}) {
    if (typeof contents !== 'string' || !contents) {
        throw new AnnouncementError('mismatched announcement')
    }
    const pids = []
    const serialPorts = []
    const adbPorts = []
    const ids = []
    const dirIDs = []
    const rawDirs = []
    const names = []

    for (const rawLine of contents.split(/[\n\r\v\f\u0085\u2028\u2029]/)) {
        const line = rawLine.trim()
        if (!line || line.startsWith('#')) continue
        const eq = line.indexOf('=')
        if (eq <= 0) continue
        const key = line.slice(0, eq).trim()
        const value = line.slice(eq + 1).trim()
        // An empty final field overrides a previous value in AndroidParsing.properties.
        // Never certify a serial port or guest identity from an overridden entry.
        if (!value) {
            if (key === 'port.serial' || (key === 'avd.id' && ids.length)
                || (key === 'avd.dir' && dirIDs.length) || (key === 'avd.name' && names.length)) {
                throw new AnnouncementError('mismatched announcement')
            }
            continue
        }

        if (key === 'pid') {
            if (!/^\d+$/.test(value)) throw new AnnouncementError('mismatched announcement')
            const parsedPid = Number(value)
            if (!isValidPid(parsedPid)) throw new AnnouncementError('mismatched announcement')
            pids.push(parsedPid)
        } else if (key === 'port.serial') {
            const port = parseStrictPort(value, 65535)
            if (port === null) throw new AnnouncementError('mismatched announcement')
            serialPorts.push(port)
        } else if (key === 'port.adb') {
            const port = parseStrictPort(value, 65536)
            if (port === null) throw new AnnouncementError('mismatched announcement')
            adbPorts.push(port)
        } else if (key === 'avd.id') {
            ids.push(value)
        } else if (key === 'avd.dir') {
            const dirID = parseAvdDirId(value)
            if (!dirID) throw new AnnouncementError('mismatched announcement')
            dirIDs.push(dirID)
            rawDirs.push(value)
        } else if (key === 'avd.name') {
            names.push(value)
        }
    }

    // Native RunningEmulator.init? requires a valid console port in 1..<65535.
    if (!serialPorts.length || !allEqual(serialPorts) || !allEqual(adbPorts)) {
        throw new AnnouncementError('mismatched announcement')
    }
    if (!allEqual(pids) || (expectedPid !== undefined && pids.length && pids[0] !== expectedPid)) {
        throw new AnnouncementError('mismatched announcement')
    }
    if (!allEqual(ids) || !allEqual(dirIDs)) {
        throw new AnnouncementError('mismatched announcement')
    }

    // Reject contradictory identity fields even when avd.id matches.
    if (ids.some(value => value !== expectedAvd)
        || dirIDs.some(value => value !== expectedAvd)
        || names.some(value => (value.startsWith('TetherTest-') || value.startsWith('Fleet-CI-')) && value !== expectedAvd)) {
        throw new AnnouncementError('mismatched announcement')
    }

    if (expectedAvdHome !== undefined) {
        if (typeof expectedAvdHome !== 'string' || !isAbsolute(expectedAvdHome) || expectedAvdHome.includes('\0')) {
            throw new AnnouncementError('mismatched avd home')
        }
        if (!rawDirs.length) throw new AnnouncementError('mismatched announcement')
        const normalizedDirs = rawDirs.map(normalizeAbsoluteAvdDir)
        if (normalizedDirs.some(dir => !dir) || !allEqual(normalizedDirs)) {
            throw new AnnouncementError('mismatched announcement')
        }
        if (rawDirs.some(rawDir => !matchesExpectedAvdDir(rawDir, expectedAvdHome, expectedAvd))) {
            throw new AnnouncementError('mismatched announcement')
        }
    }

    // Match native identity precedence: avd.id -> .avd folder basename -> avd.name.
    const resolved = ids.length ? ids.at(-1) : dirIDs.length ? dirIDs.at(-1) : names.at(-1)
    if (!resolved || resolved !== expectedAvd) {
        throw new AnnouncementError('mismatched announcement')
    }
    if (!ids.length && !dirIDs.length && !allEqual(names)) {
        throw new AnnouncementError('mismatched announcement')
    }
    return { consolePort: serialPorts[0], adbPort: adbPorts[0] ?? serialPorts[0] + 1, avd: resolved }
}

export function findAndroidAnnouncement({
    pid,
    avd,
    announcementDirs,
    launching = false,
    statPath = lstatSync,
    readFile = readRegularFile,
    allowAvd = isFlowAvd,
    expectedAvdHome,
}) {
    if (!isValidPid(pid)) throw new AnnouncementError('invalid pid')
    if (!allowAvd(avd)) throw new AnnouncementError('mismatched avd')
    if (!Array.isArray(announcementDirs) || !announcementDirs.length || !announcementDirs.every(d => typeof d === 'string' && isAbsolute(d))) {
        throw new AnnouncementError('mismatched announcement')
    }
    const file = `pid_${pid}.ini`
    let found, ports
    for (const dir of [...new Set(announcementDirs.map(d => resolve(d)))]) {
        const candidate = join(dir, file)
        let info
        try {
            info = statPath(candidate)
        } catch (error) {
            if (error?.code === 'ENOENT') continue
            throw new AnnouncementError('mismatched announcement')
        }
        if (!info.isFile() || info.uid !== process.getuid() || info.nlink !== 1
            || info.size <= 0 || info.size > MAX_ANNOUNCEMENT_BYTES) {
            throw new AnnouncementError('mismatched announcement')
        }
        const contents = readFile === readRegularFile
            ? readFile(candidate, MAX_ANNOUNCEMENT_BYTES, 'mismatched announcement', { expectedUid: process.getuid() })
            : readFile(candidate, MAX_ANNOUNCEMENT_BYTES, 'mismatched announcement')
        if (contents === null) {
            if (launching) continue
            throw new AnnouncementError('missing announcement')
        }
        const current = parseAndroidAnnouncement(contents, avd, pid, { expectedAvdHome })
        if (ports && (ports.consolePort !== current.consolePort || ports.adbPort !== current.adbPort)) {
            throw new AnnouncementError('mismatched announcement')
        }
        ports = current
        found ??= { dir, file, path: candidate }
    }
    if (!found) {
        if (launching) return undefined
        throw new AnnouncementError('missing announcement')
    }
    return found
}

function assertOwnedAvdHome(avdHome) {
    if (typeof avdHome !== 'string' || !isAbsolute(avdHome) || avdHome.includes('\0')) {
        throw new AnnouncementError('mismatched avd home')
    }
    try {
        if (!isOwnedRealDirectory(avdHome)) throw new AnnouncementError('mismatched avd home')
    } catch (error) {
        if (error instanceof AnnouncementError) throw error
        throw new AnnouncementError('mismatched avd home')
    }
}

function collectAnnouncedPids(announcementDirs) {
    const pids = new Set()
    for (const dir of announcementDirs) {
        const info = lstatSync(dir, { throwIfNoEntry: false })
        if (!info) continue
        if (!info.isDirectory() || info.uid !== process.getuid()) throw new AnnouncementError('invalid discovery directory')
        for (const file of readdirSync(dir)) {
            const match = /^pid_([1-9]\d*)\.ini$/.exec(file)
            if (!match) continue
            const pid = Number(match[1])
            if (isValidPid(pid)) pids.add(pid)
        }
    }
    return pids
}

function validateReceiptForCleanup(receiptPath, { avd, avdHome, allowedDirs, expectedPid }) {
    if (!isFlowAvd(avd)) throw new AnnouncementError('mismatched avd')
    assertOwnedAvdHome(avdHome)
    if (typeof receiptPath !== 'string' || !isAbsolute(receiptPath)
        || resolve(receiptPath) !== resolve(avdHome, RECEIPT_FILENAME)) {
        throw new AnnouncementError('invalid receipt')
    }
    let info
    try {
        info = lstatSync(receiptPath)
    } catch (error) {
        if (error?.code === 'ENOENT') throw new AnnouncementError('missing receipt')
        throw new AnnouncementError('invalid receipt')
    }
    if (!info.isFile() || info.uid !== process.getuid() || info.nlink !== 1
        || info.size <= 0 || info.size > MAX_RECEIPT_BYTES) {
        throw new AnnouncementError('invalid receipt')
    }
    const raw = readRegularFile(receiptPath, MAX_RECEIPT_BYTES, 'invalid receipt', { expectedUid: process.getuid() })
    if (raw === null) throw new AnnouncementError('missing receipt')
    let receipt
    try {
        receipt = JSON.parse(raw)
    } catch {
        throw new AnnouncementError('invalid receipt')
    }
    if (!receipt || typeof receipt !== 'object' || Array.isArray(receipt)) {
        throw new AnnouncementError('invalid receipt')
    }
    if (receipt.schema !== RECEIPT_SCHEMA || receipt.kind !== RECEIPT_KIND || receipt.phase !== RECEIPT_PHASE) {
        throw new AnnouncementError('invalid receipt')
    }
    if (!isFlowAvd(receipt.avd) || receipt.avd !== avd) {
        throw new AnnouncementError('mismatched avd')
    }
    if (!isValidPid(receipt.pid) || !isValidPid(receipt.daemonPid) || receipt.daemonPid === receipt.pid) {
        throw new AnnouncementError('invalid pid')
    }
    if (receipt.announcementFile !== `pid_${receipt.pid}.ini`
        || typeof receipt.announcementDir !== 'string' || !isAbsolute(receipt.announcementDir)
        || !allowedDirs.includes(resolve(receipt.announcementDir))) {
        throw new AnnouncementError('mismatched announcement')
    }
    if (typeof receipt.observedAt !== 'string' || !Number.isFinite(Date.parse(receipt.observedAt))) {
        throw new AnnouncementError('invalid receipt')
    }
    if (expectedPid !== undefined && receipt.pid !== expectedPid) {
        throw new AnnouncementError('receipt changed')
    }
    return receipt
}

// The wrapper holds the device slot. Refuse every running emulator process and
// announced live guest before an isolated launch. Isolated cleanup verifies
// private avd.dir under ANDROID_AVD_HOME; browser boot loss binds strictly to
// the recorded receipt PID, announcement directory and executable inventory.
function selectedGuest(mode, ...args) {
    if (mode === '--require-empty') {
        const [avd, ...dirs] = args
        if (!/^TetherTest-[a-zA-Z0-9_.-]+$/.test(avd) || dirs.length !== 2
            || !dirs.every(dir => typeof dir === 'string' && isAbsolute(dir))) {
            throw new AnnouncementError('invalid test selection')
        }
        const runningPids = parseRunningEmulatorProcesses(readStdinBounded())
        if (runningPids.length) throw new AnnouncementError('occupied slot')
        const announcementDirs = [...new Set(dirs.map(dir => resolve(dir)))]
        for (const pid of collectAnnouncedPids(announcementDirs)) {
            try {
                process.kill(pid, 0)
            } catch (error) {
                if (error?.code === 'ESRCH') continue
                throw error
            }
            throw new AnnouncementError('occupied slot')
        }
        return undefined
    }
    if (mode === '--browser-boot-pid') {
        if (args.length !== 5 && args.length !== 6) throw new AnnouncementError('invalid test selection')
        const [avd, avdHome, receiptPath, dir1, dir2, expectedPidRaw] = args
        const dirs = [dir1, dir2]
        if (!dirs.every(dir => typeof dir === 'string' && isAbsolute(dir))) {
            throw new AnnouncementError('invalid test selection')
        }
        let expectedPid
        if (expectedPidRaw !== undefined) {
            if (!/^[1-9]\d*$/.test(expectedPidRaw)) throw new AnnouncementError('invalid pid')
            expectedPid = Number(expectedPidRaw)
            if (!isValidPid(expectedPid)) throw new AnnouncementError('invalid pid')
        }
        const allowedDirs = [...new Set(dirs.map(dir => resolve(dir)))]
        const receipt = validateReceiptForCleanup(receiptPath, { avd, avdHome, allowedDirs, expectedPid })
        try {
            process.kill(receipt.pid, 0)
        } catch (error) {
            if (error?.code === 'ESRCH') return undefined
            throw new AnnouncementError('unconfirmed process ownership')
        }
        const runningPids = parseRunningEmulatorProcesses(readStdinBounded())
        if (!runningPids.includes(receipt.pid)) {
            throw new AnnouncementError('unconfirmed process ownership')
        }
        const receiptDir = resolve(receipt.announcementDir)
        const orderedDirs = [receiptDir, ...allowedDirs.filter(dir => dir !== receiptDir)]
        const found = findAndroidAnnouncement({
            pid: receipt.pid,
            avd,
            announcementDirs: orderedDirs,
            expectedAvdHome: avdHome,
            allowAvd: name => name === avd,
        })
        if (resolve(found.dir) !== receiptDir) {
            throw new AnnouncementError('mismatched announcement')
        }
        return receipt.pid
    }
    if (mode === '--selected-isolated') {
        if (args.length !== 4) throw new AnnouncementError('invalid test selection')
        const [avd, avdHome, dir1, dir2] = args
        const dirs = [dir1, dir2]
        if (!/^TetherTest-[a-zA-Z0-9_.-]+$/.test(avd)
            || !dirs.every(dir => typeof dir === 'string' && isAbsolute(dir))) {
            throw new AnnouncementError('invalid test selection')
        }
        assertOwnedAvdHome(avdHome)
        const runningPids = new Set(parseRunningEmulatorProcesses(readStdinBounded()))
        const announcementDirs = [...new Set(dirs.map(dir => resolve(dir)))]
        let selected
        for (const pid of collectAnnouncedPids(announcementDirs)) {
            try {
                process.kill(pid, 0)
            } catch (error) {
                if (error?.code === 'ESRCH') continue
                throw error
            }
            if (!runningPids.has(pid)) continue
            try {
                findAndroidAnnouncement({
                    pid,
                    avd,
                    announcementDirs,
                    expectedAvdHome: avdHome,
                    allowAvd: name => name === avd,
                })
            } catch (error) {
                if (error instanceof AnnouncementError) continue
                throw error
            }
            if (selected !== undefined) throw new AnnouncementError('ambiguous test selection')
            selected = pid
        }
        return selected
    }
    if (mode === '--selected') {
        const [avd, ...dirs] = args
        if (!/^TetherTest-[a-zA-Z0-9_.-]+$/.test(avd) || dirs.length !== 2) {
            throw new AnnouncementError('invalid test selection')
        }
        const announcementDirs = [...new Set(dirs.map(dir => resolve(dir)))]
        let selected
        for (const pid of collectAnnouncedPids(announcementDirs)) {
            try {
                process.kill(pid, 0)
            } catch (error) {
                if (error?.code === 'ESRCH') continue
                throw error
            }
            try {
                findAndroidAnnouncement({ pid, avd, announcementDirs, allowAvd: name => name === avd })
            } catch (error) {
                if (error instanceof AnnouncementError) continue
                throw error
            }
            if (selected !== undefined) throw new AnnouncementError('ambiguous test selection')
            selected = pid
        }
        return selected
    }
    throw new AnnouncementError('invalid test selection')
}

// The SDK scratch directory can be reached through a symlink on macOS.
if (import.meta.main ?? (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href)) {
    try {
        const pid = selectedGuest(...process.argv.slice(2))
        if (process.argv[2] === '--require-empty') console.log('empty')
        else if (pid !== undefined) console.log(pid)
    } catch {
        console.error('Could not confirm an isolated Android test device.')
        process.exitCode = 1
    }
}
