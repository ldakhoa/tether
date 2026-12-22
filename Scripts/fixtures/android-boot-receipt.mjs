// Offline-verifiable cleanup accounting for isolated Android browser boot-loss runs.
// Records the exact owned emulator PID, selected AVD, booting phase and announcement
// directory before daemon SIGKILL, then verifies process exit and announcement removal
// after the test wrapper returns.
import { closeSync, constants, lstatSync, openSync, writeFileSync } from 'node:fs'
import { isAbsolute, join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import {
    AnnouncementError,
    androidAnnouncementDirs,
    findAndroidAnnouncement as findAnnouncement,
    isFlowAvd as isTestAvd,
    isValidPid,
    readRegularFile as readAnnouncementFile,
} from './android-announcement.mjs'
import { gone } from './fleet-host-loss.mjs'

export { androidAnnouncementDirs }

export const ANDROID_BOOT_LOSS_RECEIPT_SCHEMA = 1
export const ANDROID_BOOT_LOSS_RECEIPT_KIND = 'android-browser-boot-loss'
export const ANDROID_BOOT_LOSS_PHASE = 'booting'
export const ANDROID_BOOT_LOSS_TERMINAL_RECEIPT =
    'Verified original emulator process exit and announcement removal after test wrapper cleanup for Android browser boot loss.'

const MAX_RECEIPT_BYTES = 16 * 1024

export class ReceiptError extends Error {}

function wrapAnnouncementError(fn) {
    try {
        return fn()
    } catch (error) {
        if (error instanceof AnnouncementError) throw new ReceiptError(error.message)
        throw error
    }
}

function readRegularFile(filePath, maxBytes, errorLabel) {
    return wrapAnnouncementError(() => readAnnouncementFile(filePath, maxBytes, errorLabel))
}

export function findAndroidAnnouncement(options) {
    return wrapAnnouncementError(() => findAnnouncement({ ...options, readFile: options.readFile ?? readRegularFile, allowAvd: isTestAvd }))
}

export function validateAndroidBootReceipt(receipt, {
    expectedAvd,
    expectedDaemonPid,
    announcementDirs,
    env = process.env,
} = {}) {
    if (receipt === undefined || receipt === null) throw new ReceiptError('missing receipt')
    if (typeof receipt !== 'object' || Array.isArray(receipt)) throw new ReceiptError('invalid receipt')
    if (receipt.schema !== ANDROID_BOOT_LOSS_RECEIPT_SCHEMA) throw new ReceiptError('invalid receipt')
    if (receipt.kind !== ANDROID_BOOT_LOSS_RECEIPT_KIND) throw new ReceiptError('invalid receipt')
    if (!isTestAvd(receipt.avd)) throw new ReceiptError('mismatched avd')
    if (expectedAvd !== undefined && (!isTestAvd(expectedAvd) || receipt.avd !== expectedAvd)) {
        throw new ReceiptError('mismatched avd')
    }
    if (!isValidPid(receipt.pid)) throw new ReceiptError('invalid pid')
    if (!isValidPid(receipt.daemonPid) || receipt.daemonPid === receipt.pid) throw new ReceiptError('invalid pid')
    if (expectedDaemonPid !== undefined && receipt.daemonPid !== expectedDaemonPid) throw new ReceiptError('invalid pid')
    if (receipt.phase !== ANDROID_BOOT_LOSS_PHASE) throw new ReceiptError('invalid boot phase')
    if (receipt.announcementFile !== `pid_${receipt.pid}.ini`) throw new ReceiptError('mismatched announcement')
    if (typeof receipt.announcementDir !== 'string' || !isAbsolute(receipt.announcementDir)) {
        throw new ReceiptError('mismatched announcement')
    }
    const allowedDirs = (announcementDirs ?? androidAnnouncementDirs(env)).map(dir => resolve(dir))
    if (!allowedDirs.includes(resolve(receipt.announcementDir))) {
        throw new ReceiptError('mismatched announcement')
    }
    if (typeof receipt.observedAt !== 'string' || !Number.isFinite(Date.parse(receipt.observedAt))) {
        throw new ReceiptError('invalid receipt')
    }
    return receipt
}

export function writeAndroidBootReceipt(receiptPath, {
    avd,
    pid,
    daemonPid,
    phase,
    announcementDir,
    announcementDirs,
    env = process.env,
    observedAt = new Date().toISOString(),
}) {
    const allowedDirs = (announcementDirs ?? androidAnnouncementDirs(env)).map(dir => resolve(dir))
    const receipt = {
        schema: ANDROID_BOOT_LOSS_RECEIPT_SCHEMA,
        kind: ANDROID_BOOT_LOSS_RECEIPT_KIND,
        avd,
        pid,
        daemonPid,
        phase,
        announcementFile: `pid_${pid}.ini`,
        announcementDir: typeof announcementDir === 'string' && isAbsolute(announcementDir)
            ? resolve(announcementDir)
            : announcementDir,
        observedAt,
    }
    validateAndroidBootReceipt(receipt, {
        expectedAvd: avd,
        expectedDaemonPid: daemonPid,
        announcementDirs: allowedDirs,
        env,
    })
    const actual = findAndroidAnnouncement({ pid, avd, announcementDirs: allowedDirs })
    if (actual.dir !== receipt.announcementDir) throw new ReceiptError('mismatched announcement')
    try {
        const fd = openSync(receiptPath, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600)
        try {
            writeFileSync(fd, JSON.stringify(receipt) + '\n', 'utf8')
        } finally {
            closeSync(fd)
        }
    } catch {
        // Node reporters include the path from filesystem errors.
        throw new ReceiptError('cannot save boot receipt')
    }
    return receipt
}

export function verifyAndroidBootLossCleanup(receiptPath, {
    expectedAvd,
    announcementDirs,
    env = process.env,
    isGone = gone,
    statPath = lstatSync,
} = {}) {
    if (!isTestAvd(expectedAvd)) throw new ReceiptError('mismatched avd')
    const raw = readRegularFile(receiptPath, MAX_RECEIPT_BYTES, 'invalid receipt')
    if (raw === null) throw new ReceiptError('missing receipt')
    let parsed
    try {
        parsed = JSON.parse(raw)
    } catch {
        throw new ReceiptError('invalid receipt')
    }
    const allowedDirs = (announcementDirs ?? androidAnnouncementDirs(env)).map(dir => resolve(dir))
    const validated = validateAndroidBootReceipt(parsed, { expectedAvd, announcementDirs: allowedDirs, env })
    let exited
    try {
        exited = isGone(validated.pid)
    } catch {
        throw new ReceiptError('unconfirmed process exit')
    }
    if (!exited) throw new ReceiptError('emulator process still running')
    for (const dir of [...new Set([...allowedDirs, resolve(validated.announcementDir)])]) {
        const candidate = join(dir, validated.announcementFile)
        try {
            statPath(candidate)
        } catch (error) {
            if (error?.code === 'ENOENT') continue
            throw new ReceiptError('unconfirmed announcement removal')
        }
        throw new ReceiptError('stale emulator announcement')
    }
    return validated
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
    const [command, receiptPath, expectedAvd] = process.argv.slice(2)
    try {
        if (process.argv.length !== 5 || command !== 'verify') {
            throw new ReceiptError('usage is node android-boot-receipt.mjs verify <receipt-path> <expected-avd>')
        }
        verifyAndroidBootLossCleanup(receiptPath, { expectedAvd })
        console.log(ANDROID_BOOT_LOSS_TERMINAL_RECEIPT)
    } catch (error) {
        // Emit only verifier-owned labels; never echo paths, PIDs, AVD names or raw errors.
        const label = error instanceof ReceiptError ? error.message : 'could not verify boot-loss cleanup receipt'
        console.error('FAIL android-browser-boot-loss — ' + label)
        process.exitCode = 1
    }
}
