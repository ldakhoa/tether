// Run only the wrapper's admission and cleanup functions against synthetic state and inert effects.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import {
    copyFileSync, linkSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import test from 'node:test'
import {
    AnnouncementError,
    assertAndroidHostLaunchAllowed,
    launchAndroidHost,
    parseAndroidAnnouncement,
    parseRunningEmulatorProcesses,
    readRunningEmulatorProcesses,
} from './android-announcement.mjs'

const AVD = 'TetherTest-Flow-01234567-abc'
const OTHER_AVD = 'TetherTest-Flow-89abcdef-def'
const WORKER_AVD = 'Fleet-CI-01234567-89ab-4def-8123-0123456789ab'
const FOREIGN_AVD = 'Personal_Phone'
const PID = 42001
const OTHER_PID = 42002
const FOREIGN_PID = 42003
const DAEMON_PID = 42010
const STALE_PID = 42099
const SENTINEL = 'PRIVATE_DIAGNOSTIC_SENTINEL_12345'
const WRAPPER = readFileSync(new URL('../with-emulator.sh', import.meta.url), 'utf8')
const ANNOUNCEMENT = new URL('./android-announcement.mjs', import.meta.url)

const REQUIRED = ['process_inventory', 'running_emulators', 'stop_browser_boot_pid', 'stop_test_emulators', 'cleanup']
const DOUBLED = new Set(['usage', 'port_in_use', 'console_kill', 'stop_pid', 'process_inventory'])
const HARNESS_NAMES = ['kill', 'sleep', 'event']
const UNSAFE_SHELL = [
    /\b(?:adb|emulator|avdmanager|sdkmanager|xcrun|simctl|lockf|pkill|pgrep|killall|osascript|launchctl|sysctl|curl|wget|ssh|scp|lsof|nc|netcat|python3?|perl|ruby|rm|mv|chmod|chown|touch|ln|open)\b/,
    /\b(?:command|builtin)\s+(?:kill|sleep)\b|\bcommand\s+-p\b/,
    /\b(?:exec|eval|enable|source|trap|bash|zsh|sh)\b|(?:^|[;|& \t])\.\s/,
    /\b(?:system|popen)\s*\(|\/dev\/(?:tcp|udp)\//,
    /(?:^|[\s"'=;&|()])\/(?:bin|usr\/bin|usr\/local\/bin|opt|sbin|System|Library)\//,
]

function extractFunctionMap(source) {
    const starts = [...source.matchAll(/^([a-z_][a-z0-9_]*)\(\)\s*\{$/gm)]
    const definitions = [...source.matchAll(/^([a-z_][a-z0-9_]*)\(\)[ \t]*\{\n[\s\S]*?^}$/gm)]
    assert.deepEqual(definitions.map(m => m.index), starts.map(m => m.index), 'unclosed wrapper function')
    const map = new Map()
    for (const [body, name] of definitions) {
        assert.ok(!map.has(name), `duplicate wrapper function ${name}`)
        map.set(name, body)
    }
    return map
}

function extractCleanup(source) {
    const declarations = name => [...source.matchAll(new RegExp(`^${name}=.*$`, 'gm'))].map(m => m[0])
    const [prefix, ...otherPrefixes] = declarations('prefix')
    const [dirs, ...otherDirs] = declarations('discovery_dirs')
    assert.ok(!otherPrefixes.length && /^prefix="[a-zA-Z0-9_-]+"$/.test(prefix), 'unsafe prefix declaration')
    const relativePath = String.raw`(?:/[a-zA-Z0-9_-]+)+`
    const rootedPath = String.raw`"\$(?:HOME|TMPDIR|\{HOME\}|\{TMPDIR(?::-\/tmp)?\})${relativePath}"`
    const safeDirs = new RegExp(String.raw`^discovery_dirs=\(${rootedPath}(?: +${rootedPath})*\)$`)
    assert.ok(!otherDirs.length && safeDirs.test(dirs), 'unsafe discovery_dirs declaration')

    const map = extractFunctionMap(source)
    assert.ok(REQUIRED.every(name => map.has(name)), 'missing cleanup function')
    assert.ok(HARNESS_NAMES.every(name => !map.has(name)), 'wrapper redefines a harness function')

    const bodies = [...map.entries()].filter(([name]) => !DOUBLED.has(name)).map(([name, body]) => {
        const code = body.replace(/^\s*#.*$/gm, '')
        assert.ok(!UNSAFE_SHELL.some(pattern => pattern.test(code)), `unsafe reference in ${name}()`)
        return body
    })
    return [prefix, dirs, ...bodies].join('\n')
}

const FUNCTIONS = extractFunctionMap(WRAPPER)
const CLEANUP = extractCleanup(WRAPPER)

const BASH_DOUBLES = `
enable -n kill
event() { printf '%s\\t%s\\n' "$1" "$2" >>"$TEST_EVENTS"; }
kill() {
    if [[ $# == 2 && $1 == -0 ]]; then
        event probe "$2"
        [[ $live_pids == *",$2,"* ]]
    elif [[ \${allow_recorded_signals:-0} == 1 && $# == 2 && ( $1 == -TERM || $1 == -KILL ) ]]; then
        event signal "\${1#-} $2"
        if [[ $1 == -TERM && \${term_exits:-0} == 1 ]]; then
            live_pids="\${live_pids/,$2,/,}"
        fi
        return 0
    else
        event blocked-signal "$*"
        return 97
    fi
}
process_inventory() {
    event ps-read "1"
    if [[ \${TEST_PS_FAIL:-0} == 1 ]]; then
        printf '%s\\n' "\${TEST_PS_ERROR:-}" >&2
        return 1
    fi
    printf '%s' "\${TEST_PS_OUTPUT:-}"
}
stop_pid() { event stop "$1"; }
port_in_use() { event port "$1"; [[ $busy_ports == *",$1,"* ]]; }
console_kill() {
    event console "$1"
    if [[ $console_exits == 1 ]]; then
        live_pids="\${live_pids/,$started_pid,/,}"
    fi
}
sleep() {
    event sleep "$1"
    if [[ -n \${TEST_ON_WAIT:-} && \${test_mutated:-0} == 0 ]]; then
        test_mutated=1
        case "$TEST_ON_WAIT" in
            ps-fail) TEST_PS_FAIL=1 ;;
            ps-recycled) TEST_PS_OUTPUT="$TEST_PS_AFTER" ;;
            exit-during-wait) live_pids="\${live_pids/,$TEST_WAIT_PID,/,}" ;;
            remove-file)
                case "$TEST_MUTATE_PATH" in
                    "$TEST_SANDBOX_ROOT/"*) /bin/rm -f "$TEST_MUTATE_PATH" ;;
                    *) event unsafe-mutate "$TEST_MUTATE_PATH"; exit 95 ;;
                esac
                ;;
            rewrite-file)
                case "$TEST_MUTATE_PATH" in
                    "$TEST_SANDBOX_ROOT/"*) printf '%s' "$TEST_MUTATE_BODY" >"$TEST_MUTATE_PATH" ;;
                    *) event unsafe-mutate "$TEST_MUTATE_PATH"; exit 95 ;;
                esac
                ;;
        esac
    fi
}
`

const CHECK_DIRS = `
for dir in "\${discovery_dirs[@]}"; do
    case "$dir" in
        "$HOME/"*|"$TMPDIR/"*) ;;
        *) event unsafe-dir "$dir"; exit 96 ;;
    esac
done
`

// This preload is used only with the copied announcement module and the guard's self-test.
const NODE_GUARD = String.raw`
const { appendFileSync } = require('node:fs')
const childProcess = require('node:child_process')
const { syncBuiltinESMExports } = require('node:module')
const event = (kind, value) => appendFileSync(process.env.TEST_EVENTS, kind + '\t' + value + '\n')
process.kill = (pid, signal = 0) => {
    if (signal !== 0) {
        event('blocked-signal', 'node ' + signal + ' ' + pid)
        throw new Error('signal blocked')
    }
    event('probe', pid)
    if (process.env.live_pids.includes(',' + Number(pid) + ',')) return true
    throw Object.assign(new Error('ESRCH'), { code: 'ESRCH' })
}
for (const name of ['exec', 'execSync', 'execFile', 'execFileSync', 'spawn', 'spawnSync', 'fork']) {
    childProcess[name] = () => {
        event('blocked-exec', 'node:' + name)
        throw new Error('subprocess blocked')
    }
}
childProcess.ChildProcess.prototype.spawn = childProcess.spawn
syncBuiltinESMExports()
globalThis.tetherTestGuardReady = true
`

function withSandbox(run) {
    const root = mkdtempSync(join(tmpdir(), 'tether-wrapper-test-'))
    try {
        const avdHome = join(root, 'avds')
        const env = {
            HOME: join(root, 'home'),
            TMPDIR: join(root, 'tmp'),
            ANDROID_HOME: join(root, 'no-sdk'),
            ANDROID_SDK_ROOT: join(root, 'no-sdk'),
            ANDROID_AVD_HOME: avdHome,
            ANDROID_EMULATOR_HOME: join(root, 'no-emulator-home'),
            LC_ALL: 'C',
            PATH: join(root, 'bin'),
            TEST_EVENTS: join(root, 'events'),
            TEST_NODE: process.execPath,
            TEST_GUARD: join(root, 'guard.cjs'),
            TEST_SANDBOX_ROOT: root,
            here: join(root, 'Scripts'),
            avd: AVD,
            avd_home: avdHome,
            TETHER_ISOLATED_TEST_DEVICES: '1',
            TETHER_TEST_BROWSER_BOOT_LOSS: '0',
            TETHER_NETWORK_LIVE_ANDROID: '1',
            TETHER_SIM_HELD: '1',
        }
        const dirs = {
            homeRunning: join(env.HOME, 'Library/Caches/TemporaryItems/avd/running'),
            tmpRunning: join(env.TMPDIR, 'avd/running'),
        }
        const helper = join(env.here, 'fixtures', 'android-announcement.mjs')
        for (const dir of [...Object.values(dirs), env.PATH, env.ANDROID_AVD_HOME, join(env.here, 'fixtures')]) {
            mkdirSync(dir, { recursive: true })
        }
        writeFileSync(env.TEST_EVENTS, '')
        writeFileSync(env.TEST_GUARD, NODE_GUARD)
        copyFileSync(ANNOUNCEMENT, helper)
        for (const [name, path] of [['awk', '/usr/bin/awk'], ['tr', '/usr/bin/tr']]) {
            symlinkSync(path, join(env.PATH, name))
        }
        writeFileSync(join(env.PATH, 'node'), `#!/bin/bash
if [[ \${1:-} != "$here/fixtures/android-announcement.mjs" ]]; then
    printf 'blocked-exec\\tnode entry point\\n' >>"$TEST_EVENTS"
    exit 97
fi
exec "$TEST_NODE" --require "$TEST_GUARD" "$@"
`, { mode: 0o700 })

        run({ root, env, dirs, helper })
    } finally {
        rmSync(root, { recursive: true, force: true })
    }
}

function isolatedSpawn(file, args, sandbox, env, options = {}) {
    const proc = spawnSync(file, args, { cwd: sandbox.root, env, encoding: 'utf8', timeout: 10000, ...options })
    assert.ifError(proc.error)
    assert.equal(proc.signal, null, proc.stderr)
    return proc
}

function events(sandbox, kind) {
    return readFileSync(sandbox.env.TEST_EVENTS, 'utf8').split('\n')
        .filter(line => line.startsWith(kind + '\t')).map(line => line.slice(kind.length + 1))
}

function psListing(emulatorPids = [PID], extra = []) {
    const rows = [
        '    1 /sbin/launchd',
        ...emulatorPids.map(pid => `${String(pid).padStart(5)} /Users/someone/Library/Android/sdk/emulator/qemu/darwin-aarch64/qemu-system-aarch64-headless`),
        ...extra,
    ]
    return rows.join('\n') + '\n'
}

function runCleanup(sandbox, {
    live = [PID],
    busy = [],
    started = '',
    boot = 0,
    isolated = 1,
    browserBootLoss = 0,
    cleanupArmed = 1,
    consoleExits = false,
    probeSignal = false,
    allowRecordedSignals = false,
    termExits = false,
    psOutput,
    psFail = false,
    psError = '',
    onWait = '',
    psAfter = '',
    mutatePath = '',
    mutateBody = '',
    waitPid = PID,
    action = probeSignal ? 'kill -TERM 42001 || true' : 'cleanup',
} = {}) {
    const env = {
        ...sandbox.env,
        live_pids: `,${live.join(',')},`,
        busy_ports: `,${busy.join(',')},`,
        started_pid: String(started),
        port: '5600',
        boot: String(boot),
        TETHER_ISOLATED_TEST_DEVICES: String(isolated),
        TETHER_TEST_BROWSER_BOOT_LOSS: String(browserBootLoss),
        cleanup_armed: String(cleanupArmed),
        console_exits: consoleExits ? '1' : '0',
        allow_recorded_signals: allowRecordedSignals ? '1' : '0',
        term_exits: termExits ? '1' : '0',
        TEST_PS_OUTPUT: psOutput ?? psListing(live),
        TEST_PS_FAIL: psFail ? '1' : '0',
        TEST_PS_ERROR: psError,
        TEST_ON_WAIT: onWait,
        TEST_PS_AFTER: psAfter,
        TEST_MUTATE_PATH: mutatePath,
        TEST_MUTATE_BODY: mutateBody,
        TEST_WAIT_PID: String(waitPid),
    }
    const script = ['set -euo pipefail', BASH_DOUBLES, CLEANUP, CHECK_DIRS, action].join('\n')
    const proc = isolatedSpawn('/bin/bash', ['--noprofile', '--norc', '-c', script], sandbox, env)
    assert.doesNotMatch(proc.stderr, /command not found|No such file or directory/)
    assert.deepEqual(events(sandbox, 'unsafe-dir'), [])
    assert.deepEqual(events(sandbox, 'unsafe-mutate'), [])
    assert.deepEqual(events(sandbox, 'blocked-exec'), [])
    if (!probeSignal) assert.deepEqual(events(sandbox, 'blocked-signal'), [])
    return proc
}

const foreignAvdDir = avd => `/Users/someone/.android/avd/${avd}.avd/`
const ownedAvdDir = (sandbox, avd = AVD) => join(sandbox.env.ANDROID_AVD_HOME, `${avd}.avd`) + '/'

function announcement({
    avd = AVD, id = avd, dir = foreignAvdDir(avd), name = avd,
    serial = 5600, adb = 5601, pid = PID, extra = [], eol = '\n',
} = {}) {
    return Object.entries({
        'port.serial': serial, 'port.adb': adb, 'grpc.port': 8600,
        'avd.id': id, 'avd.dir': dir, 'avd.name': name, pid,
    }).filter(([, value]) => value !== null)
        .map(([key, value]) => `${key}=${value}`).concat(extra).join(eol) + eol
}

function receiptJson(sandbox, overrides = {}) {
    return JSON.stringify({
        schema: 1,
        kind: 'android-browser-boot-loss',
        avd: AVD,
        pid: PID,
        daemonPid: DAEMON_PID,
        phase: 'booting',
        announcementFile: `pid_${PID}.ini`,
        announcementDir: sandbox.dirs.tmpRunning,
        observedAt: '2026-12-21T09:00:00.000Z',
        ...overrides,
    }) + '\n'
}

function writeOwnedAnnouncement(sandbox, { pid = PID, avd = AVD, where = 'tmpRunning', ...rest } = {}) {
    const file = join(sandbox.dirs[where], `pid_${pid}.ini`)
    const contents = announcement({ avd, pid, dir: ownedAvdDir(sandbox, avd), ...rest })
    writeFileSync(file, contents)
    return { file, contents }
}

function writeReceipt(sandbox, contents, { linked } = {}) {
    const receiptPath = join(sandbox.env.ANDROID_AVD_HOME, 'browser-boot-loss.json')
    if (linked) {
        const target = join(sandbox.root, 'outside-receipt.json')
        writeFileSync(target, contents)
        if (linked === 'hard') linkSync(target, receiptPath)
        else symlinkSync(target, receiptPath)
    } else {
        writeFileSync(receiptPath, contents)
    }
    return receiptPath
}

function scenario({
    body, pid = PID, where = 'tmpRunning', files, linked,
    stopped = [], console = [], status, ...options
}) {
    withSandbox(sandbox => {
        const resolvedFiles = files
            ? files.map(entry => typeof entry === 'function' ? entry(sandbox) : entry)
            : [[pid, typeof body === 'function' ? body(sandbox) : body, where]]
        for (const [filePid, contents, dir = 'tmpRunning'] of resolvedFiles) {
            const file = join(sandbox.dirs[dir], `pid_${filePid}.ini`)
            if (linked) {
                const target = join(sandbox.root, 'outside.ini')
                if (linked !== 'broken') writeFileSync(target, contents)
                if (linked === 'hard') linkSync(target, file)
                else symlinkSync(target, file)
            } else {
                writeFileSync(file, contents)
            }
        }
        const proc = runCleanup(sandbox, options)
        if (status !== undefined) assert.equal(proc.status, status, proc.stderr)
        assert.deepEqual(events(sandbox, 'stop'), stopped.map(String))
        assert.deepEqual(events(sandbox, 'console'), console.map(String))
    })
}

function cases(name, rows) {
    test(name, async t => {
        for (const [label, options] of rows) {
            await t.test(label, () => scenario(options))
        }
    })
}

function rejects(name, rows) {
    cases(name, rows.map(([label, body, options]) => [label, { body, ...options }]))
}

const ownsPid = { stopped: [PID], status: 0 }
const dirs = ['tmpRunning', 'homeRunning']

cases('genuine positive selects only the owned live test emulator in isolated cleanup',
    dirs.map(where => [where, {
        body: sandbox => announcement({ dir: ownedAvdDir(sandbox) }),
        where,
        ...ownsPid,
    }]))

test('distinct display label with matching avd.id and owned avd.dir selects the emulator', () => {
    scenario({ body: sandbox => announcement({ dir: ownedAvdDir(sandbox), name: 'Test Phone' }), ...ownsPid })
})

cases('trimmed keys/values and owned directory-derived AVD with different display label are selected', [
    ['whitespace-padded keys/values with comment', {
        body: sandbox => [
            `# avd.id=${OTHER_AVD}`, '  port.serial = 5600  ', '  port.adb = 5601 ',
            `  avd.id = ${AVD} `, `  avd.dir = ${ownedAvdDir(sandbox)} `, '  avd.name = Test Phone ', `  pid = ${PID} `,
        ].join('\n') + '\n',
        ...ownsPid,
    }],
    ['owned avd.dir basename with no avd.id and different display label', {
        body: sandbox => announcement({ dir: ownedAvdDir(sandbox), id: null, name: 'Test Phone', adb: null }),
        ...ownsPid,
    }],
    ['trimmed CRLF owned avd.dir with trailing slash and no avd.id', {
        body: sandbox => announcement({
            id: null, dir: `  ${ownedAvdDir(sandbox)}  `, name: '  Test Phone  ', eol: '\r\n',
        }),
        ...ownsPid,
    }],
])

rejects('wrong or invalid PID records never stop a process', [
    ['filename pid differs from body pid', sandbox => announcement({ dir: ownedAvdDir(sandbox), pid: OTHER_PID }), { live: [PID, OTHER_PID] }],
    ['stale dead filename does not target live pid', sandbox => announcement({ dir: ownedAvdDir(sandbox) }), { pid: STALE_PID }],
    ...['0', '1', '-1', 'abc', `${PID}x`].map(pid => [
        `invalid body pid=${pid}`, sandbox => announcement({ dir: ownedAvdDir(sandbox), pid }),
    ]),
    ['non-numeric filename', sandbox => announcement({ dir: ownedAvdDir(sandbox) }), { pid: 'notapid' }],
])

rejects('SDK identity mismatches and foreign avd.dir never stop a process in isolated cleanup', [
    ['avd.id matches but avd.dir is under another AVD home', announcement()],
    ['avd.dir is missing (avd.id and avd.name only)', announcement({ dir: null })],
    ['avd.dir is missing (avd.name only)', announcement({ id: null, dir: null })],
    ['avd.dir uses parent traversal', sandbox => announcement({ dir: `${sandbox.root}/other/../avds/${AVD}.avd/` })],
    ['avd.dir uses dot segment', sandbox => announcement({ dir: `${sandbox.env.ANDROID_AVD_HOME}/./${AVD}.avd/` })],
    ['avd.dir is relative', announcement({ dir: `${AVD}.avd/` })],
    ['avd.id matches but avd.name is another TetherTest AVD', sandbox => announcement({ dir: ownedAvdDir(sandbox), name: OTHER_AVD })],
    ['avd.id matches but avd.name is a Fleet-CI worker AVD', sandbox => announcement({ dir: ownedAvdDir(sandbox), name: WORKER_AVD })],
    ['avd.id matches but avd.dir points to another AVD', sandbox => announcement({ dir: ownedAvdDir(sandbox, OTHER_AVD) })],
    ['no avd.id and avd.dir conflicts with avd.name', sandbox => announcement({ id: null, dir: ownedAvdDir(sandbox, OTHER_AVD) })],
    ['final empty avd.id overrides earlier matching avd.id', sandbox => announcement({ dir: ownedAvdDir(sandbox), extra: ['avd.id='] })],
    ['avd.dir missing .avd extension', sandbox => announcement({ dir: join(sandbox.env.ANDROID_AVD_HOME, AVD) })],
    ['empty .avd folder stem', sandbox => announcement({ id: null, dir: ownedAvdDir(sandbox, '') })],
])

test('isolated cleanup rejects symlinked leaf avd.dir pointing to owned directory', () => {
    withSandbox(sandbox => {
        const realLeaf = join(sandbox.env.ANDROID_AVD_HOME, `${AVD}.avd`)
        const otherHome = join(sandbox.root, 'other-avds')
        const linkLeaf = join(otherHome, `${AVD}.avd`)
        mkdirSync(realLeaf, { recursive: true })
        mkdirSync(otherHome, { recursive: true })
        symlinkSync(realLeaf, linkLeaf)
        writeFileSync(join(sandbox.dirs.tmpRunning, `pid_${PID}.ini`), announcement({ dir: linkLeaf }))
        const proc = runCleanup(sandbox)
        assert.equal(proc.status, 0, proc.stderr)
        assert.deepEqual(events(sandbox, 'stop'), [])
    })
})

test('macOS /var vs /private/var alias matches only the exact owned real directory', () => {
    withSandbox(sandbox => {
        const realLeaf = join(sandbox.env.ANDROID_AVD_HOME, `${AVD}.avd`)
        mkdirSync(realLeaf, { recursive: true })
        const canonical = realpathSync(realLeaf)
        const parsed = parseAndroidAnnouncement(
            announcement({ dir: canonical }),
            AVD,
            PID,
            { expectedAvdHome: sandbox.env.ANDROID_AVD_HOME },
        )
        assert.equal(parsed.avd, AVD)
        assert.throws(() => parseAndroidAnnouncement(
            announcement({ dir: `/private/var/nonexistent/${AVD}.avd/` }),
            AVD,
            PID,
            { expectedAvdHome: sandbox.env.ANDROID_AVD_HOME },
        ), AnnouncementError)
    })
})

test('isolated cleanup ignores stale announcement when ps shows non-emulator executable', () => {
    withSandbox(sandbox => {
        writeOwnedAnnouncement(sandbox)
        const proc = runCleanup(sandbox, {
            psOutput: '    1 /sbin/launchd\n42001 /usr/bin/sleep\n',
        })
        assert.equal(proc.status, 0, proc.stderr)
        assert.deepEqual(events(sandbox, 'stop'), [])
    })
})

cases('wrong child is never targeted in isolated --no-boot or boot cleanup', [
    ['isolated --no-boot with occupied port and sibling', {
        files: [sandbox => [OTHER_PID, announcement({ avd: OTHER_AVD, dir: ownedAvdDir(sandbox, OTHER_AVD), pid: OTHER_PID })]],
        live: [OTHER_PID],
        busy: [5600],
    }],
    ['mixed live guests', {
        files: [
            sandbox => [PID, announcement({ dir: ownedAvdDir(sandbox) })],
            sandbox => [OTHER_PID, announcement({ avd: OTHER_AVD, dir: ownedAvdDir(sandbox, OTHER_AVD), pid: OTHER_PID, serial: 5602, adb: 5603 })],
            sandbox => [FOREIGN_PID, announcement({ avd: FOREIGN_AVD, dir: foreignAvdDir(FOREIGN_AVD), name: 'Personal Phone', pid: FOREIGN_PID, serial: 5604, adb: 5605 })],
        ],
        live: [PID, OTHER_PID, FOREIGN_PID],
        ...ownsPid,
    }],
    ['wrapper-started child', {
        files: [
            sandbox => [OTHER_PID, announcement({ avd: OTHER_AVD, dir: ownedAvdDir(sandbox, OTHER_AVD), pid: OTHER_PID, serial: 5602, adb: 5603 })],
            sandbox => [FOREIGN_PID, announcement({ avd: FOREIGN_AVD, dir: foreignAvdDir(FOREIGN_AVD), name: 'Personal Phone', pid: FOREIGN_PID, serial: 5604, adb: 5605 })],
        ],
        live: [PID, OTHER_PID, FOREIGN_PID],
        busy: [5600],
        boot: 1,
        started: PID,
        consoleExits: true,
        console: [5600],
        ...ownsPid,
    }],
])

test('isolated cleanup with cleanup_armed=0 performs zero signals before launch', () => {
    withSandbox(sandbox => {
        writeOwnedAnnouncement(sandbox)
        const proc = runCleanup(sandbox, { cleanupArmed: 0, status: 0 })
        assert.equal(proc.status, 0, proc.stderr)
        assert.deepEqual(events(sandbox, 'stop'), [])
        assert.deepEqual(events(sandbox, 'console'), [])
    })
})

test('non-isolated legacy mode preserves --selected behavior without ANDROID_AVD_HOME match', () => {
    withSandbox(sandbox => {
        writeFileSync(join(sandbox.dirs.tmpRunning, `pid_${PID}.ini`), announcement({ dir: foreignAvdDir(AVD) }))
        const proc = runCleanup(sandbox, { isolated: 0, psOutput: '' })
        assert.equal(proc.status, 0, proc.stderr)
        assert.deepEqual(events(sandbox, 'stop'), [String(PID)])
        assert.deepEqual(events(sandbox, 'ps-read'), [])
    })
})

rejects('foreign and non-test guests are never stopped even with spoofed display labels', [
    ['personal emulator', announcement({ avd: FOREIGN_AVD, name: 'Personal Phone', pid: FOREIGN_PID })],
    ['Fleet-CI worker emulator', sandbox => announcement({ avd: WORKER_AVD, dir: ownedAvdDir(sandbox, WORKER_AVD), pid: FOREIGN_PID })],
    ['foreign avd.id with spoofed display label', announcement({ avd: FOREIGN_AVD, name: AVD, pid: FOREIGN_PID })],
    ['no avd.id, foreign avd.dir, spoofed display label', announcement({
        avd: FOREIGN_AVD, id: null, name: AVD, pid: FOREIGN_PID,
    })],
].map(([label, body]) => [label, body, { pid: FOREIGN_PID, live: [FOREIGN_PID] }]))

rejects('malformed announcements never stop a process', [
    ['empty file', ''],
    ['comment only', `# avd.id=${AVD}\n`],
    ['missing port.serial', sandbox => `avd.id=${AVD}\navd.dir=${ownedAvdDir(sandbox)}\npid=${PID}\n`],
    ...['0', '65535', 'abc', '5600abc'].map(serial => [
        `port.serial=${serial}`, sandbox => announcement({ dir: ownedAvdDir(sandbox), serial }),
    ]),
    ['final empty port.serial override', sandbox => announcement({ dir: ownedAvdDir(sandbox), extra: ['port.serial='] })],
    ...['0', 'notaport'].map(adb => [`port.adb=${adb}`, sandbox => announcement({ dir: ownedAvdDir(sandbox), adb })]),
    ['oversized announcement (>64 KiB)', sandbox => announcement({ dir: ownedAvdDir(sandbox) }) + '#' + 'x'.repeat(64 * 1024) + '\n'],
])

cases('duplicate conflicting records are rejected and identical valid records stop once', [
    ...[
        ['avd.id', [`avd.id=${OTHER_AVD}`, `avd.id=${AVD}`]],
        ['avd.dir', [`avd.dir=${foreignAvdDir(OTHER_AVD)}`]],
        ['port.serial', ['port.serial=5602']],
        ['port.adb', ['port.adb=5603']],
        ['pid', [`pid=${OTHER_PID}`, `pid=${PID}`]],
    ].map(([key, extra]) => [`conflicting duplicate ${key}`, {
        body: sandbox => announcement({ dir: ownedAvdDir(sandbox), extra }),
    }]),
    ['same AVD but different ports across directories', {
        files: [
            sandbox => [PID, announcement({ dir: ownedAvdDir(sandbox) }), 'homeRunning'],
            sandbox => [PID, announcement({ dir: ownedAvdDir(sandbox), serial: 5602, adb: 5603 })],
        ],
    }],
    ['two live processes announcing the same AVD', {
        files: [
            sandbox => [PID, announcement({ dir: ownedAvdDir(sandbox) })],
            sandbox => [OTHER_PID, announcement({ dir: ownedAvdDir(sandbox), pid: OTHER_PID, serial: 5602, adb: 5603 })],
        ],
        live: [PID, OTHER_PID],
    }],
    ['conflicting duplicate avd.name without id or dir', {
        body: announcement({ id: null, dir: null, name: 'Test Phone', extra: [`avd.name=${AVD}`] }),
    }],
    ...[[AVD, OTHER_AVD], [OTHER_AVD, AVD], [AVD, AVD]].map(([home, tmp]) => [
        `cross-dir ${home} vs ${tmp}`, {
            files: [
                sandbox => [PID, announcement({ avd: home, dir: ownedAvdDir(sandbox, home) }), 'homeRunning'],
                sandbox => [PID, announcement({ avd: tmp, dir: ownedAvdDir(sandbox, tmp) })],
            ],
            ...(home === tmp ? ownsPid : {}),
        },
    ]),
])

cases('symlinks and hardlinks in discovery directories are never stopped', [
    ...dirs.map(where => [`symlink in ${where}`, {
        body: sandbox => announcement({ dir: ownedAvdDir(sandbox) }), where, linked: 'soft',
    }]),
    ['hardlink in tmpRunning', {
        body: sandbox => announcement({ dir: ownedAvdDir(sandbox) }), linked: 'hard',
    }],
    ['broken symlink', { linked: 'broken', status: 0 }],
])

test('isolated wrapper process_inventory uses read-only /bin/ps executable names only', () => {
    const body = FUNCTIONS.get('process_inventory')
    assert.ok(body, 'missing process_inventory()')
    const code = body.split('\n').slice(1, -1).map(line => line.trim()).filter(Boolean)
    assert.deepEqual(code, ['/bin/ps -axww -o pid=,comm= 2>/dev/null'])
    assert.match(WRAPPER, /if \[\[ \$\{TETHER_ISOLATED_TEST_DEVICES:-0\} == 1 \]\]; then[\s\S]*?ANDROID_AVD_HOME[\s\S]*?exit 64/)
    assert.match(WRAPPER, /running_emulators --require-empty[\s\S]*?cleanup_armed=1[\s\S]*?"\$emulator"/)
})

test('isolated admission requires empty /bin/ps executable inventory and empty announcements', () => {
    withSandbox(sandbox => {
        const { homeRunning, tmpRunning } = sandbox.dirs
        const env = { ...sandbox.env, live_pids: ',' + FOREIGN_PID + ',' }
        const run = input => isolatedSpawn(
            join(env.PATH, 'node'),
            [sandbox.helper, '--require-empty', AVD, homeRunning, tmpRunning],
            sandbox,
            env,
            input !== undefined ? { input } : {},
        )
        const cleanPs = '    1 /sbin/launchd\n  512 /usr/bin/python3\n  999 /tmp/emulator-helper\n'

        assert.equal(run(cleanPs).stdout.trim(), 'empty')
        writeFileSync(join(homeRunning, 'pid_' + STALE_PID + '.ini'), announcement({ pid: STALE_PID }))
        assert.equal(run(cleanPs).stdout.trim(), 'empty')

        // Unannounced live emulator with EMPTY discovery directories must fail closed.
        for (const exe of ['emulator', 'emulator64-arm', 'qemu-system-aarch64', 'qemu-system-aarch64-headless', 'qemu-system-x86_64-headless']) {
            const occupied = run(`    1 /sbin/launchd\n42003 /private/${SENTINEL}/${exe}\n`)
            assert.notEqual(occupied.status, 0, exe)
            assert.equal(occupied.stdout, '')
            assert.doesNotMatch(occupied.stderr, new RegExp(`${SENTINEL}|42003|${exe}|${AVD}`))
        }

        // Missing, empty, whitespace and malformed process lists must fail closed.
        for (const bad of ['', '   \n', `not-a-pid /private/${SENTINEL}\n`, `1 /sdk/qemu-system-aarch64\n`]) {
            const failed = run(bad)
            assert.notEqual(failed.status, 0)
            assert.equal(failed.stdout, '')
            assert.doesNotMatch(failed.stderr, new RegExp(SENTINEL))
        }

        // Announced live guest still fails even with clean process list.
        writeFileSync(join(tmpRunning, 'pid_' + FOREIGN_PID + '.ini'), announcement({ avd: FOREIGN_AVD, pid: FOREIGN_PID }))
        const occupied = run(cleanPs)
        assert.notEqual(occupied.status, 0)
        assert.equal(occupied.stdout, '')
        assert.doesNotMatch(occupied.stderr, /Personal_Phone|42003/)
        assert.deepEqual(events(sandbox, 'blocked-signal'), [])
        assert.deepEqual(events(sandbox, 'blocked-exec'), [])
    })
})

test('isolated wrapper admission fails closed on unreadable ps or unannounced guest', () => {
    withSandbox(sandbox => {
        const failedPs = runCleanup(sandbox, {
            psFail: true,
            psError: SENTINEL,
            action: 'running_emulators --require-empty',
        })
        assert.notEqual(failedPs.status, 0)
        assert.equal(failedPs.stdout, '')
        assert.doesNotMatch(failedPs.stderr, new RegExp(SENTINEL))

        const occupied = runCleanup(sandbox, {
            live: [],
            psOutput: psListing([FOREIGN_PID]),
            action: 'running_emulators --require-empty',
        })
        assert.notEqual(occupied.status, 0)
        assert.equal(occupied.stdout, '')
        assert.doesNotMatch(occupied.stderr, /42003|qemu-system/)
    })
})

test('exported Android host launch gate enforces owned PID or empty initial launch', () => {
    assert.deepEqual(parseRunningEmulatorProcesses('    1 /sbin/launchd\n  77 /tmp/emulator-helper\n'), [])
    assert.deepEqual(parseRunningEmulatorProcesses(
        `    1 /sbin/launchd\n${PID} /Users/someone/My SDK/qemu-system-aarch64-headless\n${PID} /sdk/emulator\n`,
    ), [PID])
    assert.deepEqual(parseRunningEmulatorProcesses(
        `42002 /sdk/emulator64-arm\n42001 /sdk/qemu-system-x86_64-headless\n`,
    ), [42001, 42002])

    for (const bad of ['', '   ', 'bad line', `1 /sdk/${SENTINEL}/emulator\n`, `1 /sdk/emulator\n`]) {
        assert.throws(() => parseRunningEmulatorProcesses(bad), error => {
            assert.ok(error instanceof AnnouncementError)
            assert.doesNotMatch(error.message, new RegExp(SENTINEL))
            return true
        })
    }

    assert.deepEqual(readRunningEmulatorProcesses({
        run: (file, args, options) => {
            assert.equal(file, '/bin/ps')
            assert.deepEqual(args, ['-axww', '-o', 'pid=,comm='])
            assert.deepEqual(options, { encoding: 'utf8', timeout: 3000, stdio: 'pipe' })
            return psListing([PID])
        },
    }), [PID])
    assert.throws(() => readRunningEmulatorProcesses({
        run: () => { throw new Error(SENTINEL) },
    }), error => error instanceof AnnouncementError && error.message === 'cannot check running emulators')

    let launched = 0
    const launch = () => ++launched

    // Initial launch requires zero running emulators.
    assert.equal(launchAndroidHost(launch, { listing: psListing([]) }), 1)
    assert.throws(() => launchAndroidHost(launch, { listing: psListing([FOREIGN_PID]) }),
        { message: 'unexpected running emulator' })
    assert.throws(() => launchAndroidHost(launch, {
        run: () => { throw new Error(SENTINEL) },
    }), { message: 'cannot check running emulators' })
    assert.equal(launched, 1)

    // Replacement launch allows only the exact expected owned PID.
    assert.equal(launchAndroidHost(launch, { expectedPid: PID, listing: psListing([PID]) }), 2)
    assert.equal(launchAndroidHost(launch, { expectedPid: PID, listing: psListing([]) }), 3)
    assert.throws(() => launchAndroidHost(launch, {
        expectedPid: PID,
        requireExpectedPid: true,
        listing: psListing([]),
    }), { message: 'missing expected emulator' })
    assert.throws(() => launchAndroidHost(launch, { expectedPid: PID, listing: psListing([FOREIGN_PID]) }),
        { message: 'unexpected running emulator' })
    assert.throws(() => launchAndroidHost(launch, { expectedPid: PID, listing: psListing([PID, FOREIGN_PID]) }),
        { message: 'unexpected running emulator' })
    for (const badPid of [null, 0, 1, -1, '42001', Number.NaN]) {
        assert.throws(() => assertAndroidHostLaunchAllowed({ expectedPid: badPid, listing: psListing([]) }),
            { message: 'invalid pid' })
    }
    assert.equal(launched, 3)
})

test('browser boot loss cleanup signals only the exact verified receipt PID and escalates only when still verified', () => {
    withSandbox(sandbox => {
        writeOwnedAnnouncement(sandbox)
        writeReceipt(sandbox, receiptJson(sandbox))
        const proc = runCleanup(sandbox, {
            browserBootLoss: 1,
            allowRecordedSignals: true,
            termExits: true,
        })
        assert.equal(proc.status, 0, proc.stderr)
        assert.deepEqual(events(sandbox, 'signal'), [`TERM ${PID}`])
        assert.deepEqual(events(sandbox, 'stop'), [])
    })

    withSandbox(sandbox => {
        writeOwnedAnnouncement(sandbox)
        writeReceipt(sandbox, receiptJson(sandbox))
        const proc = runCleanup(sandbox, {
            browserBootLoss: 1,
            allowRecordedSignals: true,
            termExits: false,
        })
        assert.equal(proc.status, 0, proc.stderr)
        assert.deepEqual(events(sandbox, 'signal'), [`TERM ${PID}`, `KILL ${PID}`])
    })
})

test('browser boot loss cleanup never signals without receipt, on replacement, or on uncertain ownership', async t => {
    await t.test('missing receipt even with matching live guest and owned avd.dir', () => {
        withSandbox(sandbox => {
            writeOwnedAnnouncement(sandbox)
            const proc = runCleanup(sandbox, { browserBootLoss: 1, allowRecordedSignals: true })
            assert.notEqual(proc.status, 0)
            assert.deepEqual(events(sandbox, 'signal'), [])
            assert.deepEqual(events(sandbox, 'stop'), [])
        })
    })

    await t.test('original gone before same-ID replacement under another AVD home', () => {
        withSandbox(sandbox => {
            writeFileSync(join(sandbox.dirs.tmpRunning, `pid_${OTHER_PID}.ini`),
                announcement({ avd: AVD, pid: OTHER_PID, dir: foreignAvdDir(AVD) }))
            writeReceipt(sandbox, receiptJson(sandbox, { pid: PID }))
            const proc = runCleanup(sandbox, {
                live: [OTHER_PID],
                browserBootLoss: 1,
                allowRecordedSignals: true,
            })
            assert.equal(proc.status, 0, proc.stderr)
            assert.deepEqual(events(sandbox, 'signal'), [])
            assert.deepEqual(events(sandbox, 'stop'), [])
        })
    })

    await t.test('original gone before same-ID replacement under same AVD home', () => {
        withSandbox(sandbox => {
            writeOwnedAnnouncement(sandbox, { pid: OTHER_PID })
            writeReceipt(sandbox, receiptJson(sandbox, { pid: PID }))
            const proc = runCleanup(sandbox, {
                live: [OTHER_PID],
                browserBootLoss: 1,
                allowRecordedSignals: true,
            })
            assert.equal(proc.status, 0, proc.stderr)
            assert.deepEqual(events(sandbox, 'signal'), [])
            assert.deepEqual(events(sandbox, 'stop'), [])
        })
    })

    await t.test('receipt PID live with avd.dir under another AVD home', () => {
        withSandbox(sandbox => {
            writeFileSync(join(sandbox.dirs.tmpRunning, `pid_${PID}.ini`),
                announcement({ avd: AVD, pid: PID, dir: foreignAvdDir(AVD) }))
            writeReceipt(sandbox, receiptJson(sandbox))
            const proc = runCleanup(sandbox, { browserBootLoss: 1, allowRecordedSignals: true })
            assert.notEqual(proc.status, 0)
            assert.deepEqual(events(sandbox, 'signal'), [])
        })
    })

    await t.test('receipt PID live with missing avd.dir (name/id only)', () => {
        withSandbox(sandbox => {
            writeFileSync(join(sandbox.dirs.tmpRunning, `pid_${PID}.ini`),
                announcement({ avd: AVD, pid: PID, dir: null }))
            writeReceipt(sandbox, receiptJson(sandbox))
            const proc = runCleanup(sandbox, { browserBootLoss: 1, allowRecordedSignals: true })
            assert.notEqual(proc.status, 0)
            assert.deepEqual(events(sandbox, 'signal'), [])
        })
    })

    await t.test('receipt announcementDir does not match actual announcement location', () => {
        withSandbox(sandbox => {
            writeOwnedAnnouncement(sandbox, { where: 'homeRunning' })
            writeReceipt(sandbox, receiptJson(sandbox, { announcementDir: sandbox.dirs.tmpRunning }))
            const proc = runCleanup(sandbox, { browserBootLoss: 1, allowRecordedSignals: true })
            assert.notEqual(proc.status, 0)
            assert.deepEqual(events(sandbox, 'signal'), [])
        })
    })

    await t.test('receipt PID recycled to non-emulator executable or ps unreadable', () => {
        for (const opts of [
            { psOutput: `    1 /sbin/launchd\n${PID} /usr/bin/${SENTINEL}\n` },
            { psFail: true, psError: SENTINEL },
            { psOutput: '' },
        ]) {
            withSandbox(sandbox => {
                writeOwnedAnnouncement(sandbox)
                writeReceipt(sandbox, receiptJson(sandbox))
                const proc = runCleanup(sandbox, { browserBootLoss: 1, allowRecordedSignals: true, ...opts })
                assert.notEqual(proc.status, 0)
                assert.deepEqual(events(sandbox, 'signal'), [])
                assert.doesNotMatch(proc.stderr, new RegExp(`${SENTINEL}|${PID}|${AVD}`))
            })
        }
    })

    for (const [label, makeReceipt, linkMode] of [
        ['invalid JSON', () => '{bad', undefined],
        ['wrong schema', sandbox => receiptJson(sandbox, { schema: 2 }), undefined],
        ['wrong kind', sandbox => receiptJson(sandbox, { kind: 'other' }), undefined],
        ['wrong phase', sandbox => receiptJson(sandbox, { phase: 'booted' }), undefined],
        ['wrong avd', sandbox => receiptJson(sandbox, { avd: OTHER_AVD }), undefined],
        ['daemonPid equals pid', sandbox => receiptJson(sandbox, { daemonPid: PID }), undefined],
        ['wrong announcementFile', sandbox => receiptJson(sandbox, { announcementFile: `pid_${OTHER_PID}.ini` }), undefined],
        ['foreign announcementDir', sandbox => receiptJson(sandbox, { announcementDir: '/tmp/other/running' }), undefined],
        ['invalid observedAt', sandbox => receiptJson(sandbox, { observedAt: 'not-a-date' }), undefined],
        ['symlinked receipt', sandbox => receiptJson(sandbox), 'soft'],
        ['hardlinked receipt', sandbox => receiptJson(sandbox), 'hard'],
    ]) {
        await t.test(`invalid receipt (${label})`, () => {
            withSandbox(sandbox => {
                writeOwnedAnnouncement(sandbox)
                writeReceipt(sandbox, makeReceipt(sandbox), { linked: linkMode })
                const proc = runCleanup(sandbox, { browserBootLoss: 1, allowRecordedSignals: true })
                assert.notEqual(proc.status, 0)
                assert.deepEqual(events(sandbox, 'signal'), [])
            })
        })
    }
})

test('browser boot loss cleanup refuses SIGKILL escalation when guest or receipt changes during wait', async t => {
    const casesList = [
        ['announcement removed before escalation', sandbox => {
            const { file } = writeOwnedAnnouncement(sandbox)
            writeReceipt(sandbox, receiptJson(sandbox))
            return { onWait: 'remove-file', mutatePath: file, expectedStatus: 'nonzero', expectedSignals: [`TERM ${PID}`] }
        }],
        ['announcement avd.dir changed to another home before escalation', sandbox => {
            const { file } = writeOwnedAnnouncement(sandbox)
            writeReceipt(sandbox, receiptJson(sandbox))
            return {
                onWait: 'rewrite-file',
                mutatePath: file,
                mutateBody: announcement({ avd: AVD, pid: PID, dir: foreignAvdDir(AVD) }),
                expectedStatus: 'nonzero',
                expectedSignals: [`TERM ${PID}`],
            }
        }],
        ['receipt removed before escalation', sandbox => {
            writeOwnedAnnouncement(sandbox)
            const receiptPath = writeReceipt(sandbox, receiptJson(sandbox))
            return { onWait: 'remove-file', mutatePath: receiptPath, expectedStatus: 'nonzero', expectedSignals: [`TERM ${PID}`] }
        }],
        ['receipt rewritten to another PID before escalation', sandbox => {
            writeOwnedAnnouncement(sandbox)
            const receiptPath = writeReceipt(sandbox, receiptJson(sandbox))
            return {
                onWait: 'rewrite-file',
                mutatePath: receiptPath,
                mutateBody: receiptJson(sandbox, { pid: OTHER_PID, announcementFile: `pid_${OTHER_PID}.ini` }),
                expectedStatus: 'nonzero',
                expectedSignals: [`TERM ${PID}`],
            }
        }],
        ['ps shows PID recycled to non-emulator before escalation', sandbox => {
            writeOwnedAnnouncement(sandbox)
            writeReceipt(sandbox, receiptJson(sandbox))
            return {
                onWait: 'ps-recycled',
                psAfter: `    1 /sbin/launchd\n${PID} /usr/bin/sleep\n`,
                expectedStatus: 'nonzero',
                expectedSignals: [`TERM ${PID}`],
            }
        }],
        ['ps unreadable before escalation', sandbox => {
            writeOwnedAnnouncement(sandbox)
            writeReceipt(sandbox, receiptJson(sandbox))
            return { onWait: 'ps-fail', expectedStatus: 'nonzero', expectedSignals: [`TERM ${PID}`] }
        }],
        ['guest exits during wait before escalation', sandbox => {
            writeOwnedAnnouncement(sandbox)
            writeReceipt(sandbox, receiptJson(sandbox))
            return { onWait: 'exit-during-wait', expectedStatus: 'zero', expectedSignals: [`TERM ${PID}`] }
        }],
    ]

    for (const [label, setup] of casesList) {
        await t.test(label, () => {
            withSandbox(sandbox => {
                const { expectedStatus, expectedSignals, ...opts } = setup(sandbox)
                const proc = runCleanup(sandbox, {
                    browserBootLoss: 1,
                    allowRecordedSignals: true,
                    termExits: false,
                    ...opts,
                })
                if (expectedStatus === 'zero') assert.equal(proc.status, 0, proc.stderr)
                else assert.notEqual(proc.status, 0)
                assert.deepEqual(events(sandbox, 'signal'), expectedSignals)
            })
        })
    }
})

test('harness rejects unsafe source modifications and blocks real signals', () => {
    for (const snippet of [
        '/bin/kill -TERM 1', '/usr/bin/python3 -c pass', '/opt/example/bin/node index.mjs',
        'command kill -TERM 1', 'builtin kill -TERM 1', 'adb devices', 'emulator -list-avds',
        'xcrun simctl list', 'exec true', 'eval true', 'awk \'BEGIN { system("id") }\'',
    ]) {
        const tampered = WRAPPER.replace(/^stop_test_emulators\(\)[ \t]*\{$/m, line => `${line}\n    ${snippet}`)
        assert.throws(() => extractCleanup(tampered), /unsafe reference/, snippet)
    }
    const unsafeDirs = WRAPPER.replace(/^discovery_dirs=.*$/m,
        'discovery_dirs=("/Users/someone/Library/Caches/TemporaryItems/avd/running")')
    assert.throws(() => extractCleanup(unsafeDirs), /unsafe discovery_dirs/)

    withSandbox(sandbox => {
        const proc = runCleanup(sandbox, { probeSignal: true })
        assert.equal(proc.status, 0, proc.stderr)
        assert.deepEqual(events(sandbox, 'blocked-signal'), ['-TERM 42001'])
    })

    withSandbox(sandbox => {
        writeFileSync(sandbox.helper, `
            import assert from 'node:assert/strict'
            import { execSync } from 'node:child_process'
            assert.equal(globalThis.tetherTestGuardReady, true)
            assert.equal(process.kill(${PID}, 0), true)
            assert.throws(() => process.kill(${OTHER_PID}, 0), { code: 'ESRCH' })
            assert.throws(() => process.kill(${PID}, 'SIGTERM'), /blocked/)
            assert.throws(() => execSync('true'), /blocked/)
        `)
        const proc = isolatedSpawn(join(sandbox.env.PATH, 'node'), [sandbox.helper], sandbox, {
            ...sandbox.env, live_pids: `,${PID},`,
        })
        assert.equal(proc.status, 0, proc.stderr)
        assert.deepEqual(events(sandbox, 'probe'), [String(PID), String(OTHER_PID)])
        assert.deepEqual(events(sandbox, 'blocked-signal'), [`node SIGTERM ${PID}`])
        assert.deepEqual(events(sandbox, 'blocked-exec'), ['node:execSync'])
    })
})

test('isolated admission waits for the whole inventory on a shell pipe', () => {
    withSandbox(sandbox => {
        const { homeRunning, tmpRunning } = sandbox.dirs
        // An ordinary shell pipe may pause between writes. Neither the
        // pause nor the first clean line is the end of the process list.
        for (const occupied of [false, true]) {
            const result = spawnSync('/bin/bash', ['-c', `
                { printf '1 /sbin/launchd\\n'; /bin/sleep 0.4; printf '%s\\n' "$6"; } |
                    "$1" "$2" --require-empty "$3" "$4" "$5"
            `, 'inventory', join(sandbox.env.PATH, 'node'), sandbox.helper, AVD, homeRunning, tmpRunning,
            occupied ? '12345 /sdk/emulator' : '12345 /usr/bin/tool'], {
                cwd: tmpdir(), env: sandbox.env, encoding: 'utf8', timeout: 10000,
            })
            assert.ifError(result.error)
            assert.equal(result.status, occupied ? 1 : 0)
            assert.equal(result.stdout.trim(), occupied ? '' : 'empty')
        }
    })
})
