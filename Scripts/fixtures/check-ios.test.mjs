// Exercise the portable helper's decisions without a hub or any configured device.
// The real_hub suite also runs the helper against the built CLI and protocol.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const script = fileURLToPath(new URL('../../Tools/tether-cloud/skills/tether-cloud/scripts/check.py', import.meta.url))
const project = 'notes@' + 'M'.repeat(22)
const id = 'f'.repeat(32)
const commit = 'a'.repeat(40)
const watch = 'https://hub.example.com/watch#e7609ae8-f3ae-42f9-9279-1e09768fc111'
const args = [project, 'smoke.yaml', '--pool', 'ios-tests', '--bundle-id', 'org.example.notes',
    '--create', '--model', 'apple/iphone-17', '--os-version', '26.0']

const fakeGit = `#!/bin/sh
set -eu
if env | grep -q '^TETHER_'; then exit 4; fi
case "$*" in
    "rev-parse --verify HEAD") echo "${commit}" ;;
    "rev-parse --show-toplevel") pwd ;;
    status*)
        if [ "$CASE" = dirty ] || [ -e dirty ]; then echo ' M other.swift'; fi ;;
    "show --no-textconv ${commit}:smoke.yaml") cat committed ;;
    *) echo "unexpected: $*" >> calls; exit 3 ;;
esac
`

const fakeFleet = `#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

args = sys.argv[1:]
assert args.pop() == "--json"
if os.environ["CASE"] in ("prepare", "handoff") and args[:2] == ["flow", "check"]:
    assert not any(k.startswith("TETHER_") for k in os.environ)
else:
    assert os.getenv("TETHER_HUB_API_TOKEN") == "fake-device-token"
for var in ["TETHER_FLEET_DEVICE", "TETHER_HUB_RUN_TOKEN", "TETHER_HUB_RUN_TOKEN_FILE"]:
    assert var not in os.environ
scenario = os.environ["CASE"]
cmd = " ".join(args[:2])
with open("calls", "a") as out:
    print(" ".join(args), file=out)

def flag(k):
    return args[args.index("--" + k) + 1]

def fail(code=2):
    print(json.dumps({"message":"screen detail"}), file=sys.stderr)
    sys.exit(code)

if cmd == "flow check":
    assert Path(args[2]).read_bytes() == Path("committed").read_bytes()
    if scenario == "invalid":
        print(json.dumps({"exit_code":2,"flows":[{"status":"failed"}]}))
        sys.exit(2)
    case = {"status": "skipped" if scenario == "skip" else "checked"}
    if scenario != "old-check":
        case["assertions"] = 0 if scenario == "tap-only" else 1
    reply = {"exit_code":0, "flows":[case]}
elif cmd == "builder check":
    assert flag("commit") == "${commit}"
    state = {"sleeping":"notSeen","different":"otherRevision"}.get(scenario, "ready")
    reply = {"canRequest": scenario != "denied", "project":args[2], "availability":state}
elif cmd == "whoami":
    limit = {"short-lease":300, "mid-lease":900, "bad-limit":None}.get(scenario, 3600)
    reply = {"limits":{"leaseMax":limit}}
elif cmd == "devices explain":
    assert flag("capabilities") == "single_use"
    assert ("--pool" not in args) if scenario == "unnamed" else flag("pool") == "ios-tests"
    assert flag("model") == "apple/iphone-17" and flag("min-os") == flag("max-os") == "26.0"
    reply = {"status":"unknown", "creatable":[{"model":"iPhone 17"}]}
    if scenario == "unavailable":
        reply = {"status":"incompatible"}
    if scenario == "missing-runtime":
        reply = {"status":"unknown", "missingRuntime":True}
    if scenario == "pool-offline":
        reply = {"status":"unknown"}
elif cmd in ("builder request", "builder status"):
    if scenario == "lost":
        sys.exit(4)
    if scenario == "changed":
        Path("dirty").touch()
    request = flag("id") if cmd == "builder request" else args[2]
    reply = {"project": "${project}", "id":request, "commit":"${commit}", "build":7, "state":"ready",
             "bundle":"org.example.notes", "xcode":"Xcode 17", "scheme":"Notes", "sha256":"d"*64}
    if scenario.startswith("wrong-"):
        reply[scenario[6:]] = "other"
    if scenario == "queued":
        reply["state"] = "queued"
elif cmd == "device connect":
    if scenario == "refused":
        print(json.dumps({"code":"no_match", "message":"No such pool."}),file=sys.stderr)
        sys.exit(3)
    assert ("--pool" not in args) if scenario == "unnamed" else flag("pool") == "ios-tests"
    if scenario == "short-lease":
        assert flag("lease-seconds") == "300" and "--keep" not in args and "--max-lease-seconds" not in args
    else:
        assert "--keep" in args and flag("lease-seconds") == "600"
        assert int(flag("max-lease-seconds")) == (900 if scenario == "mid-lease" else 1500)
    Path("hold").write_text(args[2])
    reply = {"name":args[2], "bookingId":"booking", "sessionId":"held", "state":"held",
             "boundPid":int(flag("bind-pid")), "physical":scenario == "physical"}
    Path("record").write_text(json.dumps(reply))
    if scenario == "lost-connect":
        sys.exit(2)
    if "--watch-private" in args or scenario == "unexpected-watch":
        reply["watchUrl"] = "${watch}"
        reply["watchAudience"] = "team" if scenario == "team" else "owner"
    if scenario == "bad-url":
        reply["watchUrl"] += "?key=private"
elif cmd == "device status":
    if not Path("record").is_file():
        fail()
    assert args[2] == Path("hold").read_text()
    reply = json.loads(Path("record").read_text())
    if scenario == "foreign":
        reply["boundPid"] += 1
elif cmd == "bookings status":
    assert args[2] == "booking"
    reply = {"status":"attached", "sessionId":"stale" if scenario == "stale" else "held",
             "retention":"team" if scenario == "retained" else "none",
             "device":{"platform":"Android" if scenario == "android" else "ios", "kind":"simulator",
                       "model":"iPhone 17", "modelKey":"apple/iphone-17", "osVersion":"26.0"}}
    if scenario == "stale-model":
        reply["device"]["modelKey"] = "apple/iphone-15"
    if scenario == "stale-os":
        reply["device"]["osVersion"] = "25.2"
    if Path("released").exists():
        reply["release"] = {"state":"unconfirmed" if scenario == "uncertain" else "done"}
        reply["deviceDeleted"] = "yes"
elif cmd == "device disconnect":
    assert args[2] == Path("hold").read_text()
    Path("released").touch()
    if scenario == "lost-release":
        fail()
    reply = {"outcome":"done"}
else:
    assert flag("name") == Path("hold").read_text()
    assert (args[2] if cmd == "device install" else flag("build")) == "7"
    assert cmd in ("device install", "device launch", "device flow")
    if scenario == args[1]:
        fail(1)
    reply = {"outcome":"done","code":0}
    if cmd == "device flow":
        assert Path(args[2]).read_bytes() == Path("committed").read_bytes()
        if scenario == "moved":
            Path("dirty").touch()
        step = {"name":"visible", "status":"passed" if scenario != "failed-step" else "failed"}
        if scenario == "tap": step["name"] = "tap"
        if scenario == "expect": step.update(name="tap", effect="confirmed")
        reply["text"] = json.dumps({"status":"passed", "steps":[step], "name":"Welcome",
                                    "flaky":scenario == "flaky"})
    if scenario == "unclear-"+args[1]:
        reply["outcome"] = "unknown"
print(json.dumps(reply))
`

function check(scenario, extra = [], input = '') {
    const dir = mkdtempSync(join(tmpdir(), 'tether-cloud-'))
    try {
        const file = (name, data) => writeFileSync(join(dir, name), data, { mode: 0o700 })
        file('calls', '')
        file('git', fakeGit)
        file('tether-fleet', fakeFleet)
        file('smoke.yaml', 'version: 1\nsteps:\n  - visible: Welcome\n')
        file('committed', scenario === 'edited' ? 'other' : readFileSync(join(dir, 'smoke.yaml')))
        // In a real interactive check, answer only after the owner link is printed.
        const terminal = extra.includes('--watch-private') && scenario !== 'closed'
        const runner = scenario === 'deadlines' ? ['-c', `
import runpy, subprocess, sys
sys.argv.pop(0)
invoke = subprocess.run
def with_limits(args, **kw):
    if args[:2] == ["tether-fleet", "device"]:
        minimum = {"connect": 120 + 780 + 30 + 200, "install": 250, "launch": 200}
        if args[2] in minimum:
            assert kw["timeout"] > minimum[args[2]]
    return invoke(args, **kw)
subprocess.run = with_limits
runpy.run_path(sys.argv[0], run_name="__main__")
`] : terminal ? ['-c', `
import os, pty, subprocess, sys
master, slave = pty.openpty()
child = subprocess.Popen([sys.executable, *sys.argv[1:]], stdin=slave, stderr=subprocess.PIPE)
for line in child.stderr:
    sys.stderr.buffer.write(line)
    if line.startswith(b"Type ready"):
        os.write(master, sys.stdin.buffer.readline())
sys.exit(child.wait())
`] : []
        let selection = scenario === 'unnamed' ? [...args.slice(0, 2), '--any-pool', ...args.slice(4)] : args
        if (scenario === 'prepare') selection = ['notes', 'smoke.yaml', '--prepare', ...args.slice(4, 6), ...args.slice(7)]
        if (scenario === 'handoff') {
            file('request.json', input)
            selection = [...selection, '--handoff', 'request.json']
        }
        const result = spawnSync('python3', [...runner, script, ...selection, ...extra], {
            cwd: dir, encoding: 'utf8', timeout: 20000, input,
            env: {
                CASE: scenario, HOME: dir, TMPDIR: dir, PATH: dir + ':/usr/bin:/bin',
                TETHER_HUB_API_TOKEN: 'fake-device-token', TETHER_FLEET_DEVICE: 'ambient',
                TETHER_HUB_RUN_TOKEN: 'ambient', TETHER_HUB_RUN_TOKEN_FILE: 'ambient',
            },
        })
        assert.ifError(result.error)
        assert.doesNotMatch(result.stdout + result.stderr, /Traceback|fake-device-token|screen detail|key=private/)
        assert.equal(readdirSync(dir).some(name => name.startsWith('tether-cloud-')), false)
        const output = (result.status ? result.stderr : result.stdout).trim().split('\n').at(-1)
        const proof = JSON.parse(output)
        if (scenario === 'prepare' && result.status === 0) assert.equal(proof.action, 'check')
        else assert.equal(proof.status, result.status ? 'stopped' : 'passed')
        const calls = readFileSync(join(dir, 'calls'), 'utf8')
        assert.doesNotMatch(calls, /unexpected|--share-live|--live-grid|--physical|ambient/)
        return { proof, calls, code: result.status, stderr: result.stderr }
    } finally {
        rmSync(dir, { recursive: true, force: true })
    }
}

test('an offline agent can hand off one committed flow without credentials or a device', () => {
    const { proof: ticket, calls, code } = check('prepare')
    assert.equal(code, 0)
    assert.match(calls, /^flow check [^\n]+\n$/)
    assert.match(ticket.id, /^[a-f0-9]{32}$/)
    assert.match(ticket.flowSha256, /^[a-f0-9]{64}$/)
    assert.deepEqual(ticket, { action: 'check', id: ticket.id, project: 'notes', commit,
        flowSha256: ticket.flowSha256, bundle: 'org.example.notes', assertions: 1,
        model: 'apple/iphone-17', os: '26.0' })
    const run = check('handoff', [], JSON.stringify(ticket))
    assert.equal(run.code, 0)
    assert.ok(run.calls.includes('--id ' + ticket.id))
    assert.equal(run.proof.requestId, ticket.id)
    assert.equal(run.proof.flowSha256, ticket.flowSha256)
    assert.equal(run.proof.project, 'notes')
    assert.equal(run.proof.cleanup, 'deleted')
    for (const key of ['bookingId', 'hold', 'device', 'flow', 'watchUrl']) assert.ok(!(key in run.proof))
    const resume = check('handoff', ['--resume', ticket.id], JSON.stringify(ticket))
    assert.equal(resume.code, 0)
    assert.doesNotMatch(resume.calls, /builder request/)
})

test('the runner rejects changed handoffs and unexpected fields before contacting Fleet', () => {
    const { proof: ticket } = check('prepare')
    for (const key of [...Object.keys(ticket), 'command', 'pool']) {
        const changed = { ...ticket, [key]: key === 'assertions' ? true : 'different' }
        const result = check('handoff', [], JSON.stringify(changed))
        assert.equal(result.code, 2, key)
        assert.match(result.calls, /^flow check [^\n]+\n$/, key)
    }
    for (const data of ['[]', '{', 'x'.repeat(4097), '{"action":"check",' + JSON.stringify(ticket).slice(1)]) {
        const result = check('handoff', [], data)
        assert.equal(result.code, 2)
        assert.match(result.calls, /^flow check [^\n]+\n$/)
    }
    const conflict = check('handoff', ['--resume', id], JSON.stringify({ ...ticket, id: 'e'.repeat(32) }))
    assert.equal(conflict.code, 2)
    assert.match(conflict.calls, /^flow check [^\n]+\n$/)
})

test('one pinned request, then one bound simulator and an asserted flow', () => {
    const { code, proof, calls } = check('ok')
    assert.equal(code, 0, JSON.stringify(proof))
    assert.equal(proof.commit, commit)
    assert.equal(proof.build, 7)
    assert.equal(proof.flow, 'Welcome')
    assert.equal(proof.assertions, 1)
    assert.equal(proof.cleanup, 'deleted')
    assert.match(calls, /builder request notes@\w{22} --commit a{40} --id [a-f0-9]{32} --wait 900/)
    assert.match(calls, /device connect cloud-[A-Za-z0-9_-]+ --platform ios --kind simulator --capabilities single_use/)
    // Fleet caps the local socket at 103 bytes, including the state directory.
    const hold = calls.match(/device connect (\S+) /)[1]
    const state = 'x'.repeat(59)
    const socket = join(state, 'tether', 'fleet-devices', hold + '.sock')
    assert.ok(Buffer.byteLength(socket) <= 103, 'hold must fit a 59-byte XDG_STATE_HOME')
    assert.match(calls, /--no-run --bind-pid \d+ --model apple\/iphone-17 --os-version 26.0 --create/)
    assert.match(calls, /device install 7 .*?\ndevice launch --build 7 .*?\ndevice flow .*? --build 7 /)
    assert.equal(calls.match(/device disconnect/g).length, 1)
    assert.equal(check('expect').code, 0)
    assert.equal(check('sleeping', ['--queue']).code, 0)
    assert.equal(check('pool-offline', ['--queue']).code, 0)
    assert.doesNotMatch(check('different', ['--queue']).calls, /builder request/)
})

test('a hard stop at submission still leaves a recovery command for the same request', () => {
    const result = spawnSync('python3', ['-c', `
import os, runpy, sys
from types import SimpleNamespace
build = runpy.run_path(sys.argv[1])["check_build"]
def stop(*args, **kwargs):
    # Exit before a job or final receipt is returned, without running cleanup.
    os.write(1, args[args.index("--id") + 1].encode())
    os._exit(77)
build.__globals__["fleet"] = stop
build(SimpleNamespace(project=sys.argv[2], resume=None, wait=900), {"commit":sys.argv[3]})
`, script, project, commit], { encoding: 'utf8', timeout: 5000 })
    assert.ifError(result.error)
    assert.equal(result.status, 77, result.stderr)
    const progress = JSON.parse(result.stderr)
    assert.match(result.stdout, /^[a-f0-9]{32}$/)
    assert.deepEqual(progress, {
        stage: 'build', requestId: result.stdout, commit,
        command: 'tether-fleet builder status ' + result.stdout + ' --json',
    })
})

test('allow the full queue and simulator creation time plus each client deadline', () => {
    const { code, proof } = check('deadlines')
    assert.equal(code, 0, JSON.stringify(proof))
})

test('respect a shorter hub lease and only drop the named group by request', () => {
    for (const [scenario, limit] of [['short-lease', 300], ['mid-lease', 900], ['unnamed', 1500]]) {
        const { proof, code, calls } = check(scenario)
        assert.equal(code, 0, JSON.stringify(proof))
        assert.equal(proof.requestedMaxLeaseSeconds, limit)
        assert.ok(calls.indexOf('whoami') >= 0 && calls.indexOf('whoami') < calls.indexOf('builder request'))
        if (scenario === 'unnamed') assert.doesNotMatch(calls, /--pool/)
        else assert.match(calls, /--pool ios-tests/)
    }
})

test('stop before requesting a build for a dirty, edited, skipped or unauthorized check', () => {
    for (const scenario of ['dirty', 'edited', 'invalid', 'skip', 'denied', 'tap-only', 'old-check', 'sleeping', 'different',
        'unavailable', 'missing-runtime', 'pool-offline', 'bad-limit']) {
        const { code, calls } = check(scenario)
        assert.equal(code, 2, scenario)
        assert.doesNotMatch(calls, /builder request|device connect/)
    }
})

test('never acquire a hold for a different or unconfirmed build', () => {
    for (const scenario of ['changed', 'queued', 'wrong-project', 'wrong-commit', 'wrong-id',
        'wrong-bundle', 'wrong-build', 'wrong-sha256']) {
        const { code, calls, proof } = check(scenario)
        assert.equal(code, 2, scenario)
        assert.doesNotMatch(calls, /device connect/)
        assert.equal(proof.cleanup, 'no hold')
    }
})

test('recover a lost build reply by ID without submitting a second request', () => {
    const lost = check('lost')
    assert.equal(lost.code, 2)
    assert.match(lost.proof.requestId, /^[a-f0-9]{32}$/)
    assert.ok(lost.calls.includes('--id ' + lost.proof.requestId))
    const resume = check('ok', ['--resume', id])
    assert.equal(resume.code, 0)
    assert.ok(resume.calls.includes('builder status ' + id))
    assert.doesNotMatch(resume.calls, /builder request/)
})

test('disconnect before installation on an unexpected device, viewer or retention', () => {
    for (const scenario of ['physical', 'stale', 'stale-os', 'stale-model', 'android', 'retained', 'unexpected-watch']) {
        const { code, calls } = check(scenario, ['--retention', 'none'])
        assert.equal(code, 2, scenario)
        assert.doesNotMatch(calls, /device install/)
        assert.match(calls, /device disconnect/)
    }
    const privateCheck = check('ok', ['--retention', 'none'])
    assert.equal(privateCheck.code, 0)
    assert.equal(privateCheck.proof.cleanup, 'deleted')
    assert.ok(!('flow' in privateCheck.proof))
})

test('show only an owner link and wait for confirmation before installing', () => {
    const watched = ['--watch-private']
    const confirmed = check('ok', watched, 'ready\n')
    assert.equal(confirmed.code, 0, JSON.stringify(confirmed.proof))
    assert.ok(confirmed.stderr.includes(watch))
    assert.ok(!JSON.stringify(confirmed.proof).includes(watch))
    for (const scenario of ['team', 'bad-url', 'declined']) {
        const { code, calls, stderr } = check(scenario, watched, scenario === 'declined' ? 'stop\n' : 'ready\n')
        assert.equal(code, 2, scenario)
        assert.doesNotMatch(calls, /device install/)
        assert.match(calls, /device disconnect/)
        if (scenario !== 'declined') assert.doesNotMatch(stderr, /\/watch#/)
    }
    const closed = check('closed', watched)
    assert.equal(closed.code, 2)
    assert.match(closed.proof.message, /interactive/)
    assert.equal(closed.calls, '')
})

test('release exactly once even if a device action fails or does not assert a result', () => {
    for (const scenario of ['install', 'unclear-install', 'launch', 'flow', 'failed-step', 'flaky', 'tap', 'moved']) {
        const { code, calls, proof } = check(scenario)
        assert.notEqual(code, 0, scenario)
        assert.equal(calls.match(/device disconnect/g).length, 1)
        assert.equal(proof.cleanup, 'deleted')
        assert.ok(!calls.includes('device launch') || !scenario.includes('install'))
        if (scenario === 'launch') assert.doesNotMatch(calls, /device flow/)
    }
})

test('show an uncertain cleanup instead of reporting a passed run', () => {
    for (const scenario of ['lost-release', 'uncertain', 'foreign']) {
        const { code, proof } = check(scenario)
        assert.equal(code, 2, scenario)
        assert.equal(proof.cleanup, 'unconfirmed')
        assert.match(proof.hold, /^cloud-/)
    }
})

test('check the binding before recovering a lost connect, and keep actionable refusals', () => {
    const lost = check('lost-connect')
    assert.equal(lost.code, 2)
    assert.match(lost.calls, /device status/)
    assert.match(lost.calls, /device disconnect/)
    assert.equal(lost.proof.cleanup, 'deleted')
    const other = check('foreign')
    assert.doesNotMatch(other.calls, /device install|device disconnect/)
    const denied = check('refused')
    assert.match(denied.proof.message, /no_match.*No such pool/)
    assert.doesNotMatch(denied.calls, /device install|device disconnect/)
    assert.match(check('invalid').proof.message, /flow check/)
})
