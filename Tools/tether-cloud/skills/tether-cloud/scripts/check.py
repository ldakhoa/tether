#!/usr/bin/env python3
"""One reviewed flow, one exact Git revision, one disposable iOS simulator."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import select
import signal
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit


class Stop(Exception):
    def __init__(self, message, code=2):
        super().__init__(message)
        self.code = code


def invoke(args, timeout, *, offline=False):
    env = os.environ.copy()
    # Local checks and Git need no Fleet access. Only use the device token on the runner.
    for key in list(env):
        if (offline and key.startswith("TETHER_")) or key in (
            "TETHER_FLEET_DEVICE", "TETHER_HUB_RUN_TOKEN", "TETHER_HUB_RUN_TOKEN_FILE",
        ):
            del env[key]
    try:
        return subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True,
                              timeout=timeout, env=env, check=False)
    except subprocess.TimeoutExpired:
        raise Stop(f"{args[0]} did not answer in time. Check the original request or booking.")
    except OSError:
        raise Stop(f"Cannot run {args[0]}. Check the installation and PATH.")


def git(*args):
    reply = invoke(["git", *args], 20, offline=True)
    if reply.returncode:
        raise Stop("Use a Git checkout with a committed HEAD and a tracked flow.")
    return reply.stdout


def clean(expected=None):
    head = git("rev-parse", "--verify", "HEAD").strip()
    changes = git("status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none")
    if (not re.fullmatch(b"[a-f0-9]{40}(?:[a-f0-9]{24})?", head) or changes
            or head != git("rev-parse", "--verify", "HEAD").strip()
            or expected and head.decode() != expected):
        raise Stop("The checkout changed or has uncommitted files. Verify the intended revision first.")
    return head.decode()


def fleet(*args, timeout=60, offline=False):
    reply = invoke(["tether-fleet", *args, "--json"], timeout, offline=offline)
    if reply.returncode and args[:2] == ("flow", "check"):
        raise Stop("Invalid flow. Run tether-fleet flow check on the original YAML for diagnostics.")
    try:
        value = json.loads(reply.stderr if reply.returncode else reply.stdout)
        if not isinstance(value, dict):
            raise ValueError
    except ValueError:
        raise Stop(f"Unexpected answer to tether-fleet {' '.join(args[:2])}.")
    if reply.returncode:
        # Flow failures can contain screen text. Leave private evidence at its source.
        if args[:2] == ("device", "connect"):
            code = value.get("code", "")
            code = code if isinstance(code, str) and re.fullmatch(r"[a-z0-9_]{1,64}", code) else "connect"
            detail = value.get("message")
            if not isinstance(detail, str) or not detail:
                detail = "Check the pool, requested OS and device permissions with tether-fleet devices explain."
            raise Stop(f"{code} — {detail[:600]}")
        if args[0] in ("device", "bookings"):
            raise Stop(f"{args[0]} {args[1]} failed or could not be confirmed. Check the original hold.",
                       1 if reply.returncode == 1 else 2)
        message = value.get("message") or "Fleet could not finish the command."
        job = value.get("job")
        errors = job.get("errors", []) if isinstance(job, dict) else []
        raise Stop("\n".join([message, *errors]), 1 if reply.returncode == 1 else 2)
    return value


def run_action(name, action, *args, timeout=240):
    reply = fleet("device", action, *args, "--name", name, timeout=timeout)
    if reply.get("outcome") != "done" or reply.get("code") != 0:
        raise Stop(f"No confirmation for {action}. Check the original booking before retrying.")
    return reply.get("text")


def check_build(options, proof):
    proof["stage"] = "build"
    revision = proof["commit"]
    request = options.resume or proof.get("requestId") or secrets.token_hex(16)
    proof["requestId"] = request
    # A hard stop can prevent the final receipt. Emit this before submitting,
    # so a caller with only the log can still check the same request.
    print(json.dumps({"stage": "build", "requestId": request, "commit": revision,
                      "command": f"tether-fleet builder status {request} --json"}),
          file=sys.stderr, flush=True)
    if options.resume:
        action = ["status", request]
    else:
        action = ["request", options.project, "--commit", revision, "--id", request]
    job = fleet("builder", *action, "--wait", str(options.wait), timeout=options.wait + 60)
    if (job.get("id") != request or job.get("project") != options.project
            or job.get("commit") != revision or job.get("state") != "ready"
            or type(job.get("build")) is not int or job["build"] <= 0
            or not re.fullmatch("[a-f0-9]{64}", job.get("sha256") or "")
            or not all(isinstance(job.get(key), str) and job[key] for key in ("xcode", "scheme"))
            or job.get("bundle") != options.bundle_id):
        raise Stop("The build receipt does not match this request, revision and app. No device was held.")
    proof.update({key: job[key] for key in ("build", "bundle", "sha256", "scheme", "xcode")})
    clean(revision)


def wait_for_viewer(record):
    link = record.get("watchUrl") or ""
    url = urlsplit(link)
    if (record.get("watchAudience") != "owner" or not url.hostname
            or url.path != "/watch" or url.query or "?" in link
            or not re.fullmatch(r"[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}", url.fragment)
            or url.username is not None or url.password is not None
            or not (url.scheme == "https" or url.scheme == "http"
                    and url.hostname in ("localhost", "127.0.0.1", "::1"))
            or not re.fullmatch(r"[a-zA-Z0-9.\[\]:-]+", url.netloc)
            or any(ord(c) < 33 or ord(c) > 126 for c in link)):
        raise Stop("Private Watch was not confirmed. No installation attempted.")
    print(f"Private Watch for the signed-in owner: {link}", file=sys.stderr, flush=True)
    print("Type ready within 90 seconds when the owner can see the device.", file=sys.stderr, flush=True)
    until = time.monotonic() + 90
    answer = b""
    while len(answer) < 8:
        remaining = until - time.monotonic()
        if remaining <= 0 or not select.select([sys.stdin], [], [], remaining)[0]:
            break
        byte = os.read(sys.stdin.fileno(), 1)
        if not byte or byte == b"\n":
            if answer.rstrip(b"\r") == b"ready":
                return
            break
        answer += byte
    raise Stop("The viewer did not confirm readiness. No installation attempted.")


def owned_hold(name, booking=None):
    current = fleet("device", "status", name, timeout=15)
    if (current.get("name") != name or current.get("boundPid") != os.getpid()
            or booking and current.get("bookingId") != booking):
        raise Stop("The local hold does not match this process and booking. No command was sent to it.")
    return current


def release(name, proof, private):
    # A connect timeout can lose the reply after the bound holder started.
    # Look up only our own name and verify the binding before disconnecting.
    current = owned_hold(name, proof.get("bookingId"))
    booking = current.get("bookingId")
    if booking:
        proof["bookingId"] = booking
    if current.get("state") != "ended":
        reply = fleet("device", "disconnect", name)
        if reply.get("outcome") != "done":
            raise Stop("Could not confirm the end of this hold.")
    if not booking:
        raise Stop("Check the local hold. No booking ID was confirmed.")
    until = time.monotonic() + (125 if private else 35)
    while True:
        state = fleet("bookings", "status", booking)
        released = (state.get("release") or {}).get("state")
        if released == "done":
            proof["cleanup"] = "released"
            if state.get("deviceDeleted") == "yes":
                proof["cleanup"] = "deleted"
            if not private or proof["cleanup"] == "deleted":
                return
        if released == "unconfirmed" or time.monotonic() >= until:
            raise Stop("Check the original booking. Cleanup was not confirmed.")
        time.sleep(1)


def target(options):
    filters = ["--platform", "ios", "--kind", "simulator", "--capabilities", "single_use"]
    if options.pool:
        filters += ["--pool", options.pool]
    return filters


def lease_limit():
    cap = (fleet("whoami").get("limits") or {}).get("leaseMax")
    if type(cap) is not int or cap < 1:
        raise Stop("Cannot confirm the hub lease limit. Check tether-fleet whoami --json.")
    return min(1500, cap)


def check_target(options):
    # Catalog offers can exist even when the list of running devices is empty.
    filters = target(options)
    if options.model:
        filters += ["--model", options.model]
    if options.os_version:
        filters += ["--min-os", options.os_version, "--max-os", options.os_version]
    report = fleet("devices", "explain", *filters)
    state = report.get("status")
    if state in ("ready", "busy"):
        return state
    if state not in ("unknown", "incompatible"):
        raise Stop("Cannot confirm device availability. Check tether-fleet devices explain.")
    if report.get("creatable"):
        if not options.create:
            raise Stop("The Mac can create a simulator. Use --create if you approve a new device.")
        return "creatable"
    if report.get("missingRuntime") is True:
        raise Stop("No Mac in this pool reports the requested runtime. Check the installed iOS versions.")
    if state == "unknown" and options.queue:
        return "unknown"
    raise Stop("No matching disposable simulator is visible. Check the pool, Mac and requested model or OS.")


def version(text):
    if not isinstance(text, str) or not re.fullmatch(r"[0-9]+(?:\.[0-9]+){0,2}", text):
        raise Stop("Cannot verify the selected iOS version.")
    return ([int(n) for n in text.split(".")] + [0, 0])[:3]


def run_flow(options, proof, flow):
    # The local socket path includes this name. Keep all 64 random bits in 11 characters.
    name = "cloud-" + secrets.token_urlsafe(8)
    queue = 120
    maximum = proof["requestedMaxLeaseSeconds"]
    lease = min(600, maximum)
    selection = [*target(options), "--boot", "--allow-installs", "--wait", str(queue),
                 "--lease-seconds", str(lease)]
    if maximum > lease:
        selection += ["--keep", "--max-lease-seconds", str(maximum)]
    selection += ["--no-run", "--bind-pid", str(os.getpid())]
    for flag, value in [("--model", options.model), ("--os-version", options.os_version),
                        ("--retention", options.retention)]:
        if value:
            selection += [flag, value]
    if options.create:
        selection.append("--create")
    if options.watch_private:
        selection.append("--watch-private")
    proof["stage"] = "connect"
    proof["cleanup"] = "unconfirmed"
    proof["hold"] = name
    try:
        # Preparation starts after the queue. The hub allows 780 seconds
        # plus 30 for its reply. Leave time for attachment and boot as well.
        connect_timeout = queue + (810 if options.create else 0) + 300
        record = fleet("device", "connect", name, *selection, timeout=connect_timeout)
        booking = record.get("bookingId")
        if (record.get("name") != name or record.get("state") != "held" or not booking
                or record.get("boundPid") != os.getpid()
                or record.get("physical") or not record.get("sessionId")):
            raise Stop("No confirmed disposable booking. Stopping before install.")
        proof["bookingId"] = booking
        receipt = fleet("bookings", "status", booking)
        device = receipt.get("device") or {}
        if (receipt.get("status") != "attached" or receipt.get("sessionId") != record["sessionId"]
                or device.get("kind") != "simulator" or device.get("platform", "").lower() != "ios"
                or options.retention and receipt.get("retention") != "none"):
            raise Stop("The booking does not confirm the selected iOS simulator and retention.")
        proof["device"] = device.get("model") or device.get("name")
        proof["os"] = device.get("osVersion")
        if options.os_version and version(proof["os"]) != version(options.os_version):
            raise Stop("The selected simulator is running another iOS version.")
        if device.get("modelKey"):
            proof["modelKey"] = device["modelKey"]
        if options.model and options.model not in (device.get("model"), device.get("modelKey")):
            raise Stop("The booking does not confirm the requested model. Check the hub version and device.")
        if options.watch_private:
            proof["stage"] = "viewer"
            wait_for_viewer(record)
        elif record.get("watchUrl") or record.get("watchAudience"):
            raise Stop("The connection unexpectedly enabled watching.")
        clean(proof["commit"])
        latest = owned_hold(name, booking)
        if latest.get("state") != "held" or latest.get("sessionId") != record["sessionId"]:
            raise Stop("The session changed before installation. Inspect the original hold.")
        build = str(proof["build"])
        proof["stage"] = "install"
        run_action(name, "install", build, timeout=300)
        proof["stage"] = "launch"
        run_action(name, "launch", "--build", build)
        proof["stage"] = "flow"
        result = json.loads(run_action(name, "flow", str(flow), "--build", build, timeout=600))
        steps = result.get("steps", [])
        if (result.get("status") != "passed" or result.get("flaky") or not steps
                or any(step.get("status") != "passed" for step in steps)):
            raise Stop("The flow did not complete every step on its first attempt.", 1)
        checks = sum(step.get("name") in ("visible", "absent", "field_value")
                     or step.get("effect") == "confirmed" for step in steps)
        if not checks:
            raise Stop("No UI assertion ran. Check an expected result with visible, absent, field_value or expect.")
        proof.update(steps=len(steps), assertions=checks)
        if not options.retention:
            proof["flow"] = result.get("name")
    finally:
        try:
            release(name, proof, options.retention == "none")
        except Stop as error:
            proof["cleanupError"] = str(error)
    if proof.get("cleanupError"):
        raise Stop(proof["cleanupError"])


def handoff(options, proof, assertions):
    """Compare data only. All build settings and permissions come from the runner."""
    def unique(fields):
        obj = dict(fields)
        if len(obj) != len(fields):
            raise ValueError
        return obj

    expected = dict(action="check", project=options.project.split("@")[0],
                    commit=proof["commit"], flowSha256=proof["flowSha256"],
                    bundle=options.bundle_id, model=options.model, os=options.os_version,
                    assertions=assertions)
    if options.prepare:
        proposal = dict(expected, id=secrets.token_hex(16))
        if len(json.dumps(proposal)) >= 4096:
            raise Stop("The handoff exceeds 4 KiB. Check the bundle ID, model and OS.")
        return proposal
    try:
        path = Path(options.handoff)
        if not path.is_file():
            raise ValueError
        with path.open("rb") as file:
            data = file.read(4097)
        if len(data) > 4096:
            raise ValueError
        ticket = json.loads(data.decode("utf-8"), object_pairs_hook=unique)
    except (OSError, ValueError, RecursionError):
        raise Stop("Use the JSON file from --prepare, at most 4 KiB.")
    request = ticket.get("id") if isinstance(ticket, dict) else None
    if (not isinstance(request, str) or not re.fullmatch("[a-f0-9]{32}", request)
            or options.resume and request != options.resume
            or type(ticket.get("assertions")) is not int or ticket != dict(expected, id=request)):
        raise Stop("The handoff does not match the reviewed revision, flow or target. No request sent.")
    proof["requestId"] = request


def check(options, proof):
    name = r"[A-Za-z0-9][A-Za-z0-9._-]{0,47}"
    if options.prepare:
        if not re.fullmatch(name, options.project):
            raise Stop("Give the short project name to --prepare, without the writer ID.")
        if (options.handoff is not None or options.resume is not None or options.queue
                or options.create or options.watch_private or options.retention):
            raise Stop("Use --prepare alone with the project name, flow, bundle, model and OS.")
    elif not re.fullmatch(name + r"@[A-Za-z0-9_-]{22}", options.project):
        raise Stop("Use the project address printed by the Mac.")
    if ((options.prepare or options.handoff is not None)
            and (not (options.model or "").strip() or not options.os_version)):
        raise Stop("Give --model and --os-version for a handoff.")
    if options.resume is not None and not re.fullmatch("[a-f0-9]{32}", options.resume):
        raise Stop("Use the original request ID with --resume.")
    if not 1 <= options.wait <= 2400:
        raise Stop("Choose a build wait from 1 to 2400 seconds.")
    if (options.pool is not None and not options.pool.strip()) or not options.bundle_id.strip() or options.model == "":
        raise Stop("Use a non-empty pool, bundle ID and requested model.")
    if options.os_version is not None:
        version(options.os_version)
    if options.watch_private and (not sys.stdin or not sys.stdin.isatty()):
        raise Stop("Private Watch needs an interactive terminal. Use MCP to share the link before installing.")
    revision = clean()
    proof["commit"] = revision
    root = Path(os.fsdecode(git("rev-parse", "--show-toplevel").rstrip(b"\n"))).resolve()
    flow = Path(options.flow).resolve()
    if root not in flow.parents or flow.suffix not in (".yml", ".yaml") or not flow.is_file():
        raise Stop("Choose a reviewed YAML flow in this checkout.")
    source = git("show", "--no-textconv", f"{revision}:{flow.relative_to(root).as_posix()}")
    if len(source) > 1024 * 1024 or flow.read_bytes() != source:
        raise Stop("The working flow must match the committed file and be at most 1 MiB.")
    proof["flowSha256"] = hashlib.sha256(source).hexdigest()
    with tempfile.TemporaryDirectory(prefix="tether-cloud-") as temp:
        snapshot = Path(temp) / "check.yaml"
        snapshot.write_bytes(source)
        validation = fleet("flow", "check", str(snapshot), offline=options.prepare or options.handoff is not None)
        checked = validation.get("flows", [])
        if (validation.get("exit_code") != 0 or len(checked) != 1
                or checked[0].get("status") != "checked"):
            raise Stop("Expected one validated flow. Run tether-fleet flow check on the file.")
        assertions = checked[0].get("assertions")
        if type(assertions) is not int:
            raise Stop("Update tether-fleet to a version that reports assertions in flow check.")
        if assertions < 1:
            raise Stop("Add a UI assertion for the change with visible, absent, field_value or expect.")
        if options.prepare or options.handoff is not None:
            clean(revision)
            proposal = handoff(options, proof, assertions)
            if options.prepare:
                return proposal
        if not options.resume:
            access = fleet("builder", "check", options.project, "--commit", revision)
            state = access.get("availability")
            if (access.get("canRequest") is not True or access.get("project") != options.project
                    or state not in ("ready", "busy", "notSeen", "otherRevision")):
                raise Stop("This hub or agent cannot confirm build access for the selected project.")
            proof["availability"] = state
            if state == "otherRevision":
                raise Stop("The Mac approved another commit. Check the intended revision before requesting a build.")
            if state == "notSeen" and not options.queue:
                raise Stop("No recent Mac poll for this agent. Check builder serve or use --queue to wait for pickup.")
        proof["requestedMaxLeaseSeconds"] = lease_limit()
        proof["deviceAvailability"] = check_target(options)
        clean(revision)
        check_build(options, proof)
        run_flow(options, proof, snapshot)
    proof["stage"] = "workspace"
    clean(revision)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("project", help="project address printed by the Mac, or its short name for --prepare")
    parser.add_argument("flow", help="reviewed, committed YAML with assertions for the change")
    parser.add_argument("--bundle-id", required=True, help="approved simulator app ID")
    pool = parser.add_mutually_exclusive_group(required=True)
    pool.add_argument("--pool", help="named group of Macs in device-pools.json")
    pool.add_argument("--any-pool", action="store_true", help="allow any eligible Mac this token can use")
    pool.add_argument("--prepare", action="store_true", help="print a request without contacting a hub")
    parser.add_argument("--handoff", metavar="FILE", help="match a prepared request against this checkout and target")
    parser.add_argument("--model")
    parser.add_argument("--os-version")
    parser.add_argument("--create", action="store_true", help="allow creating a disposable simulator")
    parser.add_argument("--wait", type=int, default=900, help="build wait in seconds")
    starting = parser.add_mutually_exclusive_group()
    starting.add_argument("--queue", action="store_true", help="allow queuing before the Mac checks in")
    starting.add_argument("--resume", help="use this existing build request for a new device check")
    viewing = parser.add_mutually_exclusive_group()
    viewing.add_argument("--retention", choices=["none"])
    viewing.add_argument("--watch-private", action="store_true", help="wait for owner confirmation before install")
    options = parser.parse_args()
    proof = {"stage": "preflight", "project": options.project, "cleanup": "no hold"}

    def interrupt(*_):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, interrupt)
    signal.signal(signal.SIGHUP, interrupt)
    try:
        proposal = check(options, proof)
    except (Stop, OSError, ValueError, KeyError, TypeError, AttributeError, KeyboardInterrupt) as error:
        proof["status"] = "stopped"
        proof["message"] = str(error) if isinstance(error, Stop) else "Interrupted or invalid reply. Inspect the original request."
        if proof["stage"] == "build" and proof.get("requestId"):
            proof["recovery"] = ("Check the request first. To stop a pending build, run "
                                 "tether-fleet builder cancel " + proof["requestId"])
        print(json.dumps(proof), file=sys.stderr)
        return error.code if isinstance(error, Stop) else 2
    if options.prepare:
        print(json.dumps(proposal))
        return 0
    proof.update(stage="done", status="passed")
    if options.handoff is not None:
        # Keep private host, session, hold and booking information on this runner.
        proof = {key: proof[key] for key in ("status", "requestId", "commit", "flowSha256",
                 "bundle", "build", "sha256", "os", "steps", "assertions", "cleanup")}
        proof.update(model=options.model, project=options.project.split("@")[0])
    print(json.dumps(proof))
    return 0


if __name__ == "__main__":
    sys.exit(main())
