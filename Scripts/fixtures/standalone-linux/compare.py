"""Exercise the packaged CLI and daemon with an isolated launcher or a hosted private emulator."""
import argparse
import json
import os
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
        env["ANDROID_HOME"] = os.environ["ANDROID_HOME"]
        args.extend(["--android-only", "--boot-avd", "left=small-phone@android-35",
                     "--allow", "install_app"])
        subprocess.run([env["TETHER_DAEMON"], "--check-android"], env=env, check=True)
    else:
        fixture = ROOT / "Core/crates/tether-x86sim/tests/fixtures/launcher.py"
        link = folder / "launcher"
        link.symlink_to(fixture)
        env["TETHER_X86SIM"] = str(link)

    def call(*words, expected=0):
        reply = subprocess.run([program, *words], cwd=folder, env=env, capture_output=True,
                               text=True, timeout=240)
        if reply.returncode != expected:
            raise RuntimeError(f"{words[0]} returned {reply.returncode}, expected {expected}")
        return reply.stdout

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

    def checkout(target):
        call("install", str(apk), "--device", target)
        call("launch", "com.example.lakeside", "--device", target, "--restart", "--",
             "-LakesideSignedIn", "YES", "-LakesideScenario", "success")
        call("wait-for", "--id", "reserve", "--within", "30", "--device", target)
        assert "reserve" in call("elements", "--device", target)
        call("flow", "run", str(ROOT / "Tools/LakesideDemo/checkout.yaml"), "--device", target)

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

    previous = None
    for attempt in range(2 if apk else 1):
        with subprocess.Popen(args, env=env, cwd=folder, stdout=subprocess.PIPE, bufsize=0) as host:
            try:
                event(host, "ready")
                assert socket.stat().st_mode & 0o077 == 0
                if apk:
                    message = event(host, "android")
                    assert message["state"] == "booted" and message["slot"] == "left"
                    target = message["device"]
                    assert target != previous
                    checkout(target)
                    if previous:
                        assert previous not in call("devices")
                    if not attempt:
                        previous = target
                        host.kill()  # Only the disposable host we started. Exercise marker recovery.
                    else:
                        call("shutdown", target)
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
