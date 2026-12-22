import assert from 'node:assert/strict'
import {
    chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readlinkSync,
    readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { inspect, isDeepStrictEqual } from 'node:util'
import { bootMarkerPresent, cleanupFleetDirectory, retainAndroidBootQuarantine } from './fleet-shutdown.mjs'

const markerKey = 'a'.repeat(64)
const otherKey = 'b'.repeat(64)
const fakeToken = 'synthetic-fleet-token'

function privateDirectory(path, mode = 0o700) {
    mkdirSync(path, { recursive: true, mode })
    chmodSync(path, mode)
    return path
}

function fixture(t, externalHub = false) {
    const root = mkdtempSync(join(realpathSync(tmpdir()), 'fleet-quarantine-'))
    t.after(() => rmSync(root, { recursive: true, force: true }))
    const directory = privateDirectory(join(root, 'private-fleet'))
    const avdHome = privateDirectory(join(root, 'private-avd'))
    const videoRoot = externalHub ? privateDirectory(join(root, 'private-video')) : undefined
    const hubState = privateDirectory(join(videoRoot ?? directory, 'hub'))
    const daemon = privateDirectory(join(directory, 'daemon'))
    const store = join(daemon, 'FleetShutdown')
    const video = join(directory, 'capture.webm')
    const token = join(daemon, 'token')
    writeFileSync(join(hubState, 'sessions.json'), '{"session":"synthetic"}')
    writeFileSync(video, 'synthetic capture')
    writeFileSync(token, fakeToken)
    return {
        root, store, marker: join(store, markerKey), video, token,
        options: { directory, avdHome, videoRoot, hubState, markerKey, retainQuarantine: true },
    }
}

function unrelatedCleanup({ options, video, token }) {
    return {
        videoRemoved: !existsSync(video),
        hubStateRemoved: !existsSync(options.hubState),
        tokenRemoved: !existsSync(token),
    }
}

const cleaned = { videoRemoved: true, hubStateRemoved: true, tokenRemoved: true }

function markerEvidence(marker) {
    const info = lstatSync(marker, { throwIfNoEntry: false })
    if (!info) return
    if (info.isSymbolicLink()) return readlinkSync(marker)
    if (!info.isDirectory()) return 'file'
    return readdirSync(marker).map(name => [name, readFileSync(join(marker, name), 'utf8')])
}

const refusals = [
    ['missing store', () => {}],
    ['missing target marker', ({ store }) => privateDirectory(join(store, otherKey))],
    ['nonempty marker', ({ marker }) => writeFileSync(
        join(privateDirectory(marker), 'unexpected'), 'synthetic marker payload',
    )],
    ['owner-only mode other than 0700', ({ store, marker }) => {
        privateDirectory(store)
        privateDirectory(marker, 0o500)
    }],
    ['symlink marker', ({ root, store, marker }) => {
        const target = privateDirectory(join(root, 'link-target'))
        privateDirectory(store)
        symlinkSync(target, marker)
    }],
    ['symlink destination', ({ root, marker, options }) => {
        privateDirectory(marker)
        const target = privateDirectory(join(root, 'link-target'))
        symlinkSync(target, join(options.avdHome, 'quarantine'))
    }],
    ['AVD home is a file', ({ root, marker, options }) => {
        privateDirectory(marker)
        options.avdHome = join(root, 'private-avd-file')
        writeFileSync(options.avdHome, 'synthetic non-directory')
    }, true],
]

for (const [description, setup, externalHub] of refusals) {
    test(`required quarantine refuses ${description}`, t => {
        const sandbox = fixture(t, externalHub)
        const { marker, options, root } = sandbox
        setup(sandbox)
        const before = markerEvidence(marker)
        let error
        try {
            cleanupFleetDirectory(options)
        } catch (caught) {
            error = caught
        }
        const diagnostic = inspect(error, { depth: null })
        const destination = join(options.avdHome, 'quarantine', 'FleetShutdown')
        assert.deepEqual({
            refusedWithQuarantineError: error instanceof Error && /quarantine|marker/i.test(error.message),
            diagnosticOmitsPrivateData: [root, markerKey, fakeToken].every(value => !diagnostic.includes(value)),
            sourceEvidencePreserved: isDeepStrictEqual(markerEvidence(marker), before),
            noDestinationEvidence: !existsSync(destination) || readdirSync(destination).length === 0,
            ...unrelatedCleanup(sandbox),
        }, {
            refusedWithQuarantineError: true,
            diagnosticOmitsPrivateData: true,
            sourceEvidencePreserved: true,
            noDestinationEvidence: true,
            ...cleaned,
        })
    })
}

test('copy helper can probe for quarantine before admission', t => {
    const { options } = fixture(t)
    const { directory, avdHome } = options
    assert.deepEqual(retainAndroidBootQuarantine({ directory, avdHome, markerKey }), {
        retained: false, count: 0,
    })
    assert.deepEqual(readdirSync(avdHome), [])
})

test('required quarantine retains only the owned empty 0700 target marker', t => {
    const sandbox = fixture(t, true)
    const { marker, store, options } = sandbox
    privateDirectory(marker)
    privateDirectory(join(store, otherKey))
    assert.equal(cleanupFleetDirectory(options).retained, true)
    assert.equal(existsSync(options.directory), false)
    assert.deepEqual(unrelatedCleanup(sandbox), cleaned)
    const quarantine = join(options.avdHome, 'quarantine')
    const destination = join(quarantine, 'FleetShutdown')
    const copy = join(destination, markerKey)
    for (const path of [quarantine, destination, copy]) {
        const info = lstatSync(path)
        assert.equal(info.isDirectory(), true)
        assert.equal(info.uid, process.getuid())
        assert.equal(info.mode & 0o7777, 0o700)
    }
    assert.deepEqual(readdirSync(quarantine), ['FleetShutdown'])
    assert.deepEqual(readdirSync(destination), [markerKey])
    assert.deepEqual(readdirSync(copy), [])
})

test('nonretention cleans Fleet and the separate video hub even with a marker present', t => {
    const sandbox = fixture(t, true)
    const { marker, options } = sandbox
    privateDirectory(marker)
    assert.equal(cleanupFleetDirectory({ ...options, retainQuarantine: false }).retained, false)
    assert.equal(existsSync(options.directory), false)
    assert.deepEqual(unrelatedCleanup(sandbox), cleaned)
    assert.deepEqual(readdirSync(options.avdHome), [])
})

function assertSanitizedQuarantineError(error, privateValues) {
    assert.equal(error instanceof Error && /quarantine|marker/i.test(error.message), true)
    const diagnostic = inspect(error, { depth: null })
    for (const value of privateValues) {
        assert.equal(diagnostic.includes(value), false)
    }
}

const extraRefusals = [
    ['missing markerKey', ({ marker, options }) => {
        privateDirectory(marker)
        options.markerKey = undefined
    }],
    ['invalid markerKey', ({ marker, options }) => {
        privateDirectory(marker)
        options.markerKey = 'synthetic-invalid-marker-key'
    }],
    ['missing avdHome', ({ marker, options }) => {
        privateDirectory(marker)
        options.avdHome = undefined
    }],
    ['regular file target marker', ({ store, marker }) => {
        privateDirectory(store)
        writeFileSync(marker, 'synthetic file marker')
    }],
    ['non-0700 sticky target marker', ({ store, marker }) => {
        privateDirectory(store)
        privateDirectory(marker, 0o1700)
    }],
    ['non-0700 FleetShutdown store', ({ store, marker }) => {
        privateDirectory(store, 0o755)
        privateDirectory(marker)
    }],
    ['non-0700 destination quarantine directory', ({ marker, options }) => {
        privateDirectory(marker)
        privateDirectory(join(options.avdHome, 'quarantine'), 0o755)
    }],
    ['symlink destination FleetShutdown directory', ({ root, marker, options }) => {
        privateDirectory(marker)
        const target = privateDirectory(join(root, 'dest-link-target'))
        const quarantine = privateDirectory(join(options.avdHome, 'quarantine'))
        symlinkSync(target, join(quarantine, 'FleetShutdown'))
    }],
    ['symlink destination marker directory', ({ root, marker, options }) => {
        privateDirectory(marker)
        const target = privateDirectory(join(root, 'marker-link-target'))
        const destStore = privateDirectory(join(options.avdHome, 'quarantine', 'FleetShutdown'))
        symlinkSync(target, join(destStore, markerKey))
    }],
    ['symlink avdHome', ({ root, marker, options }) => {
        privateDirectory(marker)
        const target = privateDirectory(join(root, 'avd-link-target'))
        const link = join(root, 'avd-link')
        symlinkSync(target, link)
        options.avdHome = link
    }, true],
]

for (const [description, setup, externalHub] of extraRefusals) {
    test(`required quarantine also refuses ${description}`, t => {
        const sandbox = fixture(t, externalHub)
        const { marker, options, root } = sandbox
        setup(sandbox)
        const before = markerEvidence(marker)
        const privateValues = [root, markerKey, fakeToken]
        if (typeof options.markerKey === 'string') privateValues.push(options.markerKey)
        let error
        try {
            cleanupFleetDirectory(options)
        } catch (caught) {
            error = caught
        }
        assertSanitizedQuarantineError(error, privateValues)
        assert.deepEqual(markerEvidence(marker), before)
        assert.deepEqual(unrelatedCleanup(sandbox), cleaned)
        if (options.videoRoot) assert.equal(existsSync(options.videoRoot), true)
    })
}

test('required quarantine refuses nonempty destination marker without deleting it or unrelated state leak', t => {
    const sandbox = fixture(t, true)
    const { marker, options, root } = sandbox
    privateDirectory(marker)
    const destMarker = privateDirectory(join(options.avdHome, 'quarantine', 'FleetShutdown', markerKey))
    const destPayload = join(destMarker, 'existing')
    writeFileSync(destPayload, 'synthetic existing')
    let error
    try {
        cleanupFleetDirectory(options)
    } catch (caught) {
        error = caught
    }
    assertSanitizedQuarantineError(error, [root, markerKey, fakeToken])
    assert.deepEqual(markerEvidence(marker), [])
    assert.equal(readFileSync(destPayload, 'utf8'), 'synthetic existing')
    assert.deepEqual(unrelatedCleanup(sandbox), cleaned)
})

test('symlinked FleetShutdown store is never followed while unrelated credentials, video and hub state are removed', t => {
    const sandbox = fixture(t, true)
    const { root, options, store } = sandbox
    const target = privateDirectory(join(root, 'store-target'))
    const sentinel = join(target, 'keep')
    writeFileSync(sentinel, 'synthetic sentinel')
    symlinkSync(target, store)
    let error
    try {
        cleanupFleetDirectory(options)
    } catch (caught) {
        error = caught
    }
    assertSanitizedQuarantineError(error, [root, markerKey, fakeToken])
    assert.equal(lstatSync(store).isSymbolicLink(), true)
    assert.equal(readFileSync(sentinel, 'utf8'), 'synthetic sentinel')
    assert.deepEqual(unrelatedCleanup(sandbox), cleaned)
})

test('symlinked daemon directory is never followed while unrelated video and hub state are removed', t => {
    const sandbox = fixture(t, true)
    const { root, options } = sandbox
    const daemon = join(options.directory, 'daemon')
    const target = privateDirectory(join(root, 'daemon-target'))
    const sentinel = join(target, 'keep')
    writeFileSync(sentinel, 'synthetic sentinel')
    rmSync(daemon, { recursive: true, force: true })
    symlinkSync(target, daemon)
    let error
    try {
        cleanupFleetDirectory(options)
    } catch (caught) {
        error = caught
    }
    assertSanitizedQuarantineError(error, [root, markerKey, fakeToken])
    assert.equal(lstatSync(daemon).isSymbolicLink(), true)
    assert.equal(readFileSync(sentinel, 'utf8'), 'synthetic sentinel')
    assert.equal(existsSync(sandbox.video), false)
    assert.equal(existsSync(options.hubState), false)
})

test('overlapping hubState never deletes an unresolved source marker', t => {
    const sandbox = fixture(t, false)
    const { marker, store, options, root } = sandbox
    writeFileSync(join(privateDirectory(marker), 'unexpected'), 'synthetic marker payload')
    options.hubState = store
    let error
    try {
        cleanupFleetDirectory(options)
    } catch (caught) {
        error = caught
    }
    assertSanitizedQuarantineError(error, [root, markerKey, fakeToken])
    assert.deepEqual(markerEvidence(marker), [['unexpected', 'synthetic marker payload']])
    assert.equal(existsSync(sandbox.video), false)
    assert.equal(existsSync(sandbox.token), false)
})

test('pre-admission cleanup permits missing store and target marker and removes unrelated state', t => {
    for (const createStore of [false, true]) {
        const sandbox = fixture(t, true)
        const { store, options } = sandbox
        if (createStore) privateDirectory(join(store, otherKey))
        const result = cleanupFleetDirectory({ ...options, requireQuarantine: false })
        assert.deepEqual(result, { retained: false, count: 0 })
        assert.equal(existsSync(options.directory), false)
        assert.deepEqual(unrelatedCleanup(sandbox), cleaned)
        assert.equal(existsSync(options.videoRoot), true)
        assert.deepEqual(readdirSync(options.avdHome), [])
    }
})

test('pre-admission cleanup retains a valid empty 0700 target marker when already present', t => {
    const sandbox = fixture(t, true)
    const { marker, options } = sandbox
    privateDirectory(marker)
    const result = cleanupFleetDirectory({ ...options, requireQuarantine: false })
    assert.equal(result.retained, true)
    assert.equal(result.count, 1)
    assert.equal(existsSync(options.directory), false)
    assert.deepEqual(unrelatedCleanup(sandbox), cleaned)
    const copy = join(options.avdHome, 'quarantine', 'FleetShutdown', markerKey)
    assert.equal(lstatSync(copy).isDirectory(), true)
    assert.equal(lstatSync(copy).mode & 0o7777, 0o700)
    assert.deepEqual(readdirSync(copy), [])
})

test('pre-admission cleanup fails closed on an unsafe marker while removing unrelated state', t => {
    const sandbox = fixture(t, true)
    const { store, marker, options, root } = sandbox
    privateDirectory(store)
    privateDirectory(marker, 0o500)
    let error
    try {
        cleanupFleetDirectory({ ...options, requireQuarantine: false })
    } catch (caught) {
        error = caught
    }
    assertSanitizedQuarantineError(error, [root, markerKey, fakeToken])
    assert.deepEqual(markerEvidence(marker), [])
    assert.equal(lstatSync(marker).mode & 0o7777, 0o500)
    assert.deepEqual(unrelatedCleanup(sandbox), cleaned)
    assert.deepEqual(readdirSync(options.avdHome), [])
})

test('a dangling boot marker still counts as admission without following the link', t => {
    const dir = mkdtempSync(join(tmpdir(), 'tether-marker-'))
    t.after(() => rmSync(dir, { force: true, recursive: true }))
    const marker = join(dir, markerKey)
    assert.equal(bootMarkerPresent(marker), false)
    symlinkSync(join(dir, 'missing'), marker)
    assert.equal(bootMarkerPresent(marker), true)
    assert.equal(existsSync(marker), false)
})

test('test-flow-fleet.mjs tracks marker admission without following symlinks and runs stream checks before rethrowing', () => {
    const fleetScript = readFileSync(new URL('../test-flow-fleet.mjs', import.meta.url), 'utf8')
    assert.match(fleetScript, /let markerAdmitted = false/)
    assert.match(fleetScript, /const present = bootMarkerPresent\(marker\)/)
    assert.match(fleetScript, /if \(present && trackAndroidBrowserBoot\) markerAdmitted = true/)
    assert.match(fleetScript, /retainQuarantine:\s*android && browserBootLoss && \(markerAdmitted \|\| Boolean\(process\.env\.ANDROID_AVD_HOME\)\)/)
    assert.match(fleetScript, /requireQuarantine:\s*markerAdmitted/)
    const afterStart = fleetScript.indexOf('cleanupError = error')
    const streamCheck = fleetScript.indexOf("checkedText(tokens, 'process stdout', child.output)", afterStart)
    const rethrow = fleetScript.indexOf('if (cleanupError) throw cleanupError', afterStart)
    assert.equal(afterStart > 0 && streamCheck > afterStart && rethrow > streamCheck, true)
})
