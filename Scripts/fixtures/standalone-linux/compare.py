"""Exercise the packaged CLI and daemon with an isolated launcher or a hosted private emulator."""
import argparse
import json
import os
import pty
import signal
from pathlib import Path
import select
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]


def check(folder, binaries, apk):
    socket = folder / "mcp.sock"
    env = dict(HOME=str(folder), PATH=os.environ["PATH"], TETHER_MCP_SOCKET=str(socket),
               TETHER_MCP_NO_LAUNCH="1", TETHER_DAEMON=str(binaries / "tether-linux-daemon"))
    program = str(binaries / "tether")
    args = [program, "serve", "--no-web", "--state-dir", str(folder / "state"), "--json"]
    if apk:
        args.remove("--no-web")
        args.extend(["--port", "48632"])
        env["ANDROID_HOME"] = os.environ["ANDROID_HOME"]
        args.extend(["--android-only", "--boot-avd", "left=small-phone@android-35",
                     "--allow", "install_app"])
        subprocess.run([env["TETHER_DAEMON"], "--check-android"], env=env, check=True)
    else:
        # Exercise the CLI-to-daemon mapping of both browser and Android arguments
        # without discovery, an SDK, a KVM device or a real launcher.
        missing = str(folder / "missing-sdk")
        offline = subprocess.run([program, "serve", "--android-only", "--port", "48632",
                                  "--boot-avd", "left=small-phone@android-35"],
                                 cwd=folder, env=dict(env, ANDROID_HOME=missing, ANDROID_SDK_ROOT=missing),
                                 capture_output=True, timeout=15)
        assert offline.returncode == 1 and b"Android SDK" in offline.stderr
        assert not socket.exists()
        fixture = ROOT / "Core/crates/tether-x86sim/tests/fixtures/launcher.py"
        link = folder / "launcher"
        link.symlink_to(fixture)
        env["TETHER_X86SIM"] = str(link)

    def call(*words, expected=0):
        reply = subprocess.run([program, *words], cwd=folder, env=env, capture_output=True,
                               text=True, timeout=240)
        if reply.returncode != expected:
            known = ("paired browser has control", "no launcher activity", "failed launching",
                     "device not found", "not booted", "timed out", "not installed", "disconnected",
                     "not responding", "could not read", "could not verify", "not running")
            detail = (reply.stderr + reply.stdout).lower()
            reason = next((state for state in known if state in detail), "other")
            raise RuntimeError(f"{words[0]} returned {reply.returncode}, expected {expected} ({reason})")
        return reply.stdout

    def verify_install(device, handing_off=False):
        # The Windows driver closing and the WSL host receiving Goodbye are
        # separate events. Only poll a read refused for that exact reason.
        deadline = time.monotonic() + 15
        while True:
            try:
                apps = call("apps", "--device", device)
            except RuntimeError as error:
                if handing_off and "paired browser has control" in str(error) and time.monotonic() < deadline:
                    continue
                raise
            assert "com.example.lakeside" in apps
            return

    def recover_exited_guest(host, device):
        # Only this fixture's private right-hand guest. Pin the child before
        # checking its parent, launch time and AVD so PID reuse is harmless.
        if not apk or os.getenv("GITHUB_ACTIONS") != "true" or not device.startswith("TetherTest-Fleet-CI-"):
            raise RuntimeError("Expected a disposable hosted emulator")
        slot = folder / "state/android-right"
        disk = slot / "avd" / (device + ".avd")
        original = disk.stat()
        marker = json.loads((slot / "markers" / ("emulator-" + device + ".json")).read_text())
        child = marker["process"]
        pid = child["pid"]
        descriptor = os.pidfd_open(pid)
        try:
            proc = Path("/proc") / str(pid)
            fields = (proc / "stat").read_text().rsplit(") ", 1)[1].split()
            command = (proc / "cmdline").read_bytes().split(b"\0")
            if (marker["name"] != device or host.poll() is not None or int(fields[1]) != host.pid
                    or int(fields[19]) != child["started"] or b"-avd" not in command
                    or command[command.index(b"-avd") + 1] != device.encode()):
                raise RuntimeError("Cannot confirm the disposable emulator belongs to this test")
            signal.pidfd_send_signal(descriptor, signal.SIGTERM)
            if not select.select([descriptor], [], [], 60)[0]:
                raise TimeoutError("The disposable emulator did not exit")
        finally:
            os.close(descriptor)
        # Each command starts a fresh client with no cached registration.
        for action in ["boot", "shutdown", "boot"]:
            call(action, device)
            assert os.path.samestat(original, disk.stat())
            if action == "boot":
                verify_install(device)
        print("Fresh boot, shutdown and boot recovered the exited emulator and its app", flush=True)

    def event(host, kind):
        deadline = time.monotonic() + 360
        while time.monotonic() < deadline:
            if not select.select([host.stdout], [], [], 10)[0]:
                continue
            line = host.stdout.readline()
            if not line:
                raise RuntimeError("Standalone host stopped before readiness")
            message = json.loads(line)
            if message.get("event") == kind:
                return message
        raise TimeoutError(kind)

    def wait_for_listing(device):
        try:
            call("wait-for", "Reserve", "--within", "30", "--device", device)
        except RuntimeError:
            # Keep the original failure. Log only known states of this disposable
            # guest, never the device list, raw UI, logs or pairing details.
            try:
                screen = call("elements", "--device", device).lower()
            except (RuntimeError, subprocess.TimeoutExpired):
                print("Listing failed and the guest UI was unreadable", flush=True)
            else:
                known = ("reserve", "view trip", "try again", "sign in", "isn't responding",
                         "isn’t responding", "keeps stopping", "lock screen", "emergency call")
                states = [word for word in known if word in screen]
                print("Listing failed. Visible fixture states", states or ["unknown"], flush=True)
            raise

    def checkout(target):
        call("launch", "com.example.lakeside", "--device", target, "--restart", "--",
             "-LakesideSignedIn", "YES", "-LakesideScenario", "success")
        wait_for_listing(target)
        assert "Reserve" in call("elements", "--device", target)
        call("flow", "run", str(ROOT / "Tools/LakesideDemo/checkout.yaml"), "--device", target)

    def compare_android(left, right):
        flow = str(ROOT / "Tools/LakesideDemo/checkout.yaml")
        pair = ["flow", "run", flow, "--each-device", "--exact-devices", "--device", left,
                "--device", right, "--json"]

        def listing(device, scenario):
            print("Opening listing", "left" if device == left else "right", scenario, flush=True)
            call("launch", "com.example.lakeside", "--device", device, "--restart", "--",
                 "-LakesideSignedIn", "YES", "-LakesideScenario", scenario)
            wait_for_listing(device)

        for scenario in ["success", "reject"]:
            listing(left, "success")
            listing(right, scenario)
            run = json.loads(call(*pair, expected=int(scenario == "reject")))
            assert [case["comparison"]["device_id"] for case in run["flows"]] == [left, right]
            assert run["flows"][0]["status"] == "passed"
            assert [step["status"] for step in run["flows"][0]["steps"]] == ["passed"] * 4
            if scenario == "success":
                assert run["flows"][1]["status"] == "passed" and not run["divergences"]
                assert [step["status"] for step in run["flows"][1]["steps"]] == ["passed"] * 4
                print("Both emulators passed all four steps", flush=True)
                continue
            failed = run["flows"][1]
            assert failed["status"] == "failed" and run["divergences"][0]["step"] == 3
            assert [step["status"] for step in failed["steps"]] == ["passed", "passed", "failed", "not_reached"]
            print("Right rejected at step three. Left passed", flush=True)
            evidence = folder / failed["artifacts"] / "failure.json"
            listing(right, "success")
            retried = json.loads(call("flow", "run", flow, "--device", right, "--after-reset",
                                      "--rerun-failed", str(evidence), "--json"))
            assert len(retried["flows"]) == 1
            retry = retried["flows"][0]
            assert retry["status"] == "passed" and retry["comparison"]["device_id"] == right
            assert [step["status"] for step in retry["steps"]] == ["passed"] * 4
            assert "View trip" in call("elements", "--device", left)
            print("Failed-only rerun passed. Left stayed on View trip", flush=True)

    def check_failed_erase(device):
        # Both disposable backends refuse to wipe data. Exercise their actual
        # approval and recovery paths, on this test's isolated socket only.
        assert socket.is_socket() and env["TETHER_MCP_NO_LAUNCH"] == "1"
        child, tty = pty.fork()
        if child == 0:
            os.chdir(folder)
            os.execve(program, [program, "erase", device], env)
        output = b""
        answered = False
        deadline = time.monotonic() + 240
        try:
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not select.select([tty], [], [], remaining)[0]:
                    raise TimeoutError("The disposable erase check did not finish")
                try:
                    data = os.read(tty, 4096)
                except OSError:
                    break  # Linux reports a closed child terminal with EIO.
                if not data:
                    break
                output += data
                if not answered and output.rstrip().endswith(b"Allow it this once? [y/N]"):
                    assert b"Erase all content and settings" in output
                    assert b"(" + device.encode() + b")" in output
                    os.write(tty, b"y\n")
                    answered = True
        except BaseException:
            try:
                os.kill(child, signal.SIGKILL)
            except ProcessLookupError:
                pass
            raise
        finally:
            os.close(tty)
            _, status = os.waitpid(child, 0)
        assert answered and os.waitstatus_to_exitcode(status) == 1
        assert b"was not erased" in output and b"It was started again." in output

    def compare():
        flow = folder / "login.yaml"
        flow.write_text("steps:\n  - visible: {label: Sign In, within: 1}\n  - tap: {id: button}\n  - visible: Done\n")
        for name in ["Work", "Tablet"]:
            call("boot", name)
        call("tap", "--x", "40", "--y", "100", "--device", "Tablet")
        pair = ["flow", "run", str(flow), "--device", "Work", "--device", "Tablet",
                "--each-device", "--json"]
        result = json.loads(call(*pair, expected=1))
        assert result["divergences"][0]["step"] == 1
        work, tablet = result["flows"]
        assert work["status"] == "passed" and tablet["status"] == "failed"
        failure = folder / tablet["artifacts"] / "failure.json"
        assert failure.is_file()
        (folder / "device-a64-tablet/tapped").unlink()
        before = (folder / "events").read_text().splitlines()
        done = json.loads(call("flow", "run", str(flow), "--device", tablet["comparison"]["device_id"],
                               "--rerun-failed", str(failure), "--after-reset", "--json"))
        assert done["flows"][0]["device"] == "Tablet"
        later = (folder / "events").read_text().splitlines()[len(before):]
        taps = [json.loads(line)[1] for line in later if '"tap"' in line]
        assert taps == [str(folder / "device-a64-tablet")]
        for slug in ["work", "tablet"]:
            (folder / f"device-a64-{slug}/tapped").unlink()
        assert json.loads(call(*pair))["divergences"] == []

        # A freshly created simulator can have the same ID and listed attributes.
        (folder / "device-a64-work/tapped").unlink()
        rejected = json.loads(call(*pair, expected=1))["flows"][1]
        original = folder / rejected["artifacts"] / "failure.json"
        tablet = folder / "device-a64-tablet"
        tablet.rename(folder / "previous-tablet")
        tablet.mkdir()
        (tablet / "running").touch()
        call("flow", "run", str(flow), "--device", rejected["comparison"]["device_id"],
             "--rerun-failed", str(original), "--after-reset", expected=2)
        assert not (tablet / "tapped").exists()

        # Replace the directory between real streamed calls in one MCP session.
        tap = json.dumps({"tool": "tap", "arguments": {"x": 40, "y": 100}})
        with subprocess.Popen([program, "replay", "-", "--stream", "--device", "Tablet"],
                              cwd=folder, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True) as stream:
            try:
                print(tap, file=stream.stdin, flush=True)
                assert select.select([stream.stdout], [], [], 30)[0]
                first = json.loads(stream.stdout.readline())
                assert not first.get("isError") and (tablet / "tapped").exists()
                tablet.rename(folder / "streamed-tablet")
                tablet.mkdir()
                (tablet / "running").touch()
                stdout, _ = stream.communicate(tap + "\n", timeout=30)
                assert stream.returncode != 0 and json.loads(stdout)["isError"]
                assert not (tablet / "tapped").exists()
            finally:
                if stream.poll() is None:
                    stream.kill()
                    stream.wait(timeout=10)

        # Restart retires the running session. Only this operation can continue
        # on the same folder, including a later step on the replay connection.
        restart = json.dumps({"tool": "restart_device"}) + "\n" + tap + "\n"
        script = folder / "restart.jsonl"
        script.write_text(restart)
        for streamed in [False, True]:
            before = (folder / "events").read_text().splitlines()
            if streamed:
                result = subprocess.run([program, "replay", "-", "--stream", "--device", "Tablet"],
                                        input=restart, cwd=folder, env=env, capture_output=True,
                                        text=True, timeout=30)
                assert result.returncode == 0 and len(result.stdout.splitlines()) == 2
            else:
                call("replay", str(script), "--device", "Tablet")
            later = (folder / "events").read_text().splitlines()[len(before):]
            commands = [json.loads(line) for line in later if '"--phone"' in line]
            assert all(cmd[1] == str(tablet) for cmd in commands)
            assert [cmd[2] for cmd in commands if cmd[2] in ("stop", "start", "wait", "tap")] == [
                "stop", "start", "wait", "tap"]
        check_failed_erase(tablet.name)
        assert (tablet / "running").exists() and (tablet / "tapped").exists()

    def review_builds():
        # One private home and launcher across daemon launches, with separate build identities.
        for variant in ["dev.tether.Tether.debug", "dev.tether.Tether"]:
            env["TETHER_BUNDLE_ID"] = variant
            with subprocess.Popen(args, env=env, cwd=folder, stdout=subprocess.PIPE, bufsize=0) as host:
                try:
                    event(host, "ready")
                    call("boot", "Work")
                    assert "r1" not in call("call", "list_reviews")
                    note = {"text": "Move the button", "shapes": [
                        {"kind": "rect", "frame": {"x": 20, "y": 90, "width": 50, "height": 20}}
                    ]}
                    call("call", "save_review", "--device", "Work", "--args", json.dumps({"notes": [note]}))
                    assert "r1" in call("call", "list_reviews")
                    reviews = folder / "Library/Application Support" / variant / "Reviews"
                    assert (reviews / "r1/screen-1.png").is_file()
                    call("shutdown", "Work")
                finally:
                    host.terminate()
                    host.wait(timeout=30)
                assert host.returncode == 0
        del env["TETHER_BUNDLE_ID"]

    if not apk:
        review_builds()

    previous = None
    for attempt in range(2 if apk else 1):
        if apk and attempt:
            args.extend(["--boot-avd", "right=small-phone@android-35"])
        with subprocess.Popen(args, env=env, cwd=folder, stdout=subprocess.PIPE, bufsize=0) as host:
            try:
                if apk:
                    page = event(host, "browser")
                event(host, "ready")
                assert socket.stat().st_mode & 0o077 == 0
                if apk:
                    messages = [event(host, "android") for _ in range(1 + attempt)]
                    assert all(m["state"] == "booted" for m in messages)
                    slots = {m["slot"]: m["device"] for m in messages}
                    target = slots["left"]
                    assert target != previous
                    if not attempt:
                        from browser import check_page
                        check_page(page, target, apk)
                        verify_install(target, handing_off=True)
                        print("Paired browser installed the APK and reconnected", flush=True)
                        checkout(target)  # Installed by the paired browser.
                        print("First checkout passed. Restarting after host exit", flush=True)
                        previous = target
                        host.kill()  # Only this test's host. Exercise marker recovery.
                    else:
                        assert previous not in call("devices")
                        other = slots["right"]
                        assert other != target
                        for device in [target, other]:
                            call("install", str(apk), "--device", device)
                            verify_install(device)
                        print("Recovered with two new emulators. Both installs passed", flush=True)
                        compare_android(target, other)
                        call("shutdown", target)
                        call("restart", other)
                        verify_install(other)
                        print("Managed Android restart preserved the app", flush=True)
                        check_failed_erase(other)
                        verify_install(other)
                        print("Unsupported erase restored the same Android emulator", flush=True)
                        recover_exited_guest(host, other)
                        call("shutdown", other)
                else:
                    compare()
            finally:
                if host.poll() is None:
                    host.terminate()
                host.wait(timeout=120)
            if not apk or attempt:
                assert host.returncode == 0
    print("Standalone checkout and recovery passed" if apk else "Synthetic launcher comparison passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("bin", type=Path)
    parser.add_argument("--hosted-apk", type=Path)
    options = parser.parse_args()
    if options.hosted_apk and os.getenv("GITHUB_ACTIONS") != "true":
        parser.error("Use the hosted job for the emulator check")
    with tempfile.TemporaryDirectory() as scratch:
        check(Path(scratch), options.bin.resolve(), options.hosted_apk and options.hosted_apk.resolve())
