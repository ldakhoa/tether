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
        call("launch", "com.example.lakeside", "--device", target, "--restart", "--",
             "-LakesideSignedIn", "YES", "-LakesideScenario", "success")
        call("wait-for", "Reserve", "--within", "30", "--device", target)
        assert "Reserve" in call("elements", "--device", target)
        call("flow", "run", str(ROOT / "Tools/LakesideDemo/checkout.yaml"), "--device", target)

    def compare_android(left, right):
        flow = str(ROOT / "Tools/LakesideDemo/checkout.yaml")
        pair = ["flow", "run", flow, "--each-device", "--exact-devices", "--device", left,
                "--device", right, "--json"]

        def listing(device, scenario):
            call("launch", "com.example.lakeside", "--device", device, "--restart", "--",
                 "-LakesideSignedIn", "YES", "-LakesideScenario", scenario)
            call("wait-for", "Reserve", "--within", "30", "--device", device)

        for scenario in ["success", "reject"]:
            listing(left, "success")
            listing(right, scenario)
            run = json.loads(call(*pair, expected=int(scenario == "reject")))
            assert run["flows"][0]["status"] == "passed"
            if scenario == "success":
                assert run["flows"][1]["status"] == "passed" and not run["divergences"]
                continue
            failed = run["flows"][1]
            assert failed["status"] == "failed" and run["divergences"][0]["step"] == 3
            evidence = folder / failed["artifacts"] / "failure.json"
            listing(right, "success")
            call("flow", "run", flow, "--device", right, "--after-reset", "--rerun-failed", str(evidence))
            assert "View trip" in call("elements", "--device", left)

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
                        checkout(target)  # Installed by the paired browser.
                        previous = target
                        host.kill()  # Only this test's host. Exercise marker recovery.
                    else:
                        assert previous not in call("devices")
                        other = slots["right"]
                        assert other != target
                        for device in [target, other]:
                            call("install", str(apk), "--device", device)
                        compare_android(target, other)
                        call("shutdown", other)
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
