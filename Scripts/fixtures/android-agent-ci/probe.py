#!/usr/bin/env python3
"""Watch one fresh Pulse install through the production Android agent, then tap once.

On a Mac, use a fresh API 35 AVD in a temporary ANDROID_AVD_HOME. Build the
DEX and Pulse.apk first and start adb before the wrapper boots its guest.
TETHER_ISOLATED_TEST_DEVICES=1 Scripts/with-emulator.sh "$name" Scripts/heavy.sh \
    /usr/bin/python3 -IB Scripts/fixtures/android-agent-ci/probe.py "$name" "$apk"
"""

import hashlib
import os
import re
import secrets
import select
import signal
import socket
import struct
import subprocess
import sys
import time
from contextlib import ExitStack
from pathlib import Path

DEX = Path(__file__).resolve().parents[3] / "Packages/TetherAndroid/Agent/build/TetherAndroidAgent.dex"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def target(env, name, platform):
    require(env.get("TETHER_ISOLATED_TEST_DEVICES") == "1", "isolated test required")
    if platform == "darwin":
        require(env.get("TETHER_SIM_HELD") == "1", "use Scripts/with-emulator.sh")
    else:
        require(platform == "linux" and env.get("GITHUB_ACTIONS") == "true"
                and env.get("FLEET_RUNNER") == "github-hosted"
                and env.get("RUNNER_ARCH") == "X64", "expected hosted Linux x64")
    require(re.fullmatch(r"TetherTest-Flow-[a-fA-F0-9]{8}-[a-fA-F0-9]{3}", name)
            and env.get("TETHER_EMULATOR_AVD") == name, "wrong test AVD")
    port = env.get("TETHER_EMULATOR_CONSOLE_PORT", "")
    require(port in {str(p) for p in range(5600, 5681, 2)}
            and env.get("TETHER_EMULATOR_SERIAL") == "emulator-" + port, "wrong serial")
    pid = env.get("TETHER_EMULATOR_PID", "")
    require(re.fullmatch("[1-9][0-9]{0,8}", pid) and int(pid) > 1, "invalid emulator PID")
    require(not any(env.get(k) for k in ("ADB_SERVER_SOCKET", "ANDROID_ADB_SERVER_ADDRESS",
                                         "ANDROID_ADB_SERVER_PORT")), "use local adb")
    return "emulator-" + port, int(pid)


def transport(devices, serial):
    rows = [row.split() for row in devices.splitlines() if row.split()[:1] == [serial]]
    require(len(rows) == 1 and rows[0][1:2] == ["device"], "missing or ambiguous emulator")
    ids = [field.split(":")[1] for field in rows[0] if re.fullmatch("transport_id:[1-9][0-9]*", field)]
    require(len(ids) == 1, "missing adb transport ID")
    return ids[0]


def output(*args, timeout=10):
    return subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True, check=True,
                          text=True, timeout=timeout).stdout.strip()


class Emulator:
    def __init__(self, name):
        self.serial, self.pid = target(os.environ, name, sys.platform)
        self.name = name
        home = Path(os.environ["ANDROID_AVD_HOME"])
        require(home.is_absolute() and (home / (name + ".ini")).is_file()
                and (home / (name + ".avd/config.ini")).is_file(), "missing test AVD")
        self.adb = str(Path(os.environ["ANDROID_HOME"]) / "platform-tools/adb")
        output(self.adb, "-s", self.serial, "wait-for-device", timeout=120)
        self.device = [self.adb, "-t", transport(output(self.adb, "devices", "-l"), self.serial)]
        deadline = time.monotonic() + 180
        while output(*self.device, "shell", "getprop", "sys.boot_completed") != "1":
            require(time.monotonic() < deadline, "boot timed out")
            time.sleep(1)
        self.verify()
        require(output(*self.device, "shell", "getprop", "ro.build.version.sdk") == "35", "expected API 35")
        abi = "x86_64" if sys.platform == "linux" else "arm64-v8a"
        require(output(*self.device, "shell", "getprop", "ro.product.cpu.abi") == abi, "wrong emulator ABI")

    def verify(self):
        command = output("/bin/ps", "-ww", "-p", str(self.pid), "-o", "command=").split()
        require(self.name in command and self.serial.split("-")[1] in command, "emulator process changed")
        reply = output(self.adb, "-s", self.serial, "emu", "avd", "name")
        require(reply.splitlines()[:1] == [self.name], "unexpected AVD")
        require(output(*self.device, "get-serialno") == self.serial, "transport changed")
        require(any(output(*self.device, "shell", "getprop", key) == "1"
                    for key in ("ro.boot.qemu", "ro.kernel.qemu")), "not an emulator")

    def remove_forward(self, port, remote):
        local = f"tcp:{port}"
        entries = output(*self.device, "forward", "--list").splitlines()
        require(any(line.split() == [self.serial, local, remote] for line in entries), "forward changed")
        self.run("forward", "--remove", local)
        remaining = self.run("forward", "--list").splitlines()
        require(not any(line.split() == [self.serial, local, remote] for line in remaining),
                "agent forward survived removal")
        print("Verified agent forward removal", flush=True)

    def run(self, *args, timeout=10):
        self.verify()
        return output(*self.device, *args, timeout=timeout)


def window_state(dump):
    # Never print the window dump, labels, other packages or activity IDs.
    # The agent creates a mirror display. Its null focus is independent
    # of the source display. Only display zero can receive the probe tap.
    focus = []
    primary = False
    for line in dump.splitlines():
        header = re.match(r"\s*Display: mDisplayId=(\d+)\b", line)
        if header:
            primary = header[1] == "0"
        elif primary and line.strip().startswith("mCurrentFocus="):
            focus.append(line.strip())
    pulse = re.compile(r"(?<![\w.])dev\.tether\.pulse/(?:dev\.tether\.pulse)?\.Pulse(?=[\s}])")
    return {
        "focusKnown": len(focus) == 1 and focus[0] != "mCurrentFocus=null",
        "pulseFocused": len(focus) == 1 and bool(pulse.search(focus[0])),
        "screenOn": "mScreenOnFully=true" in dump,
        "keyguard": "mShowingLockscreen=true" in dump or "mKeyguardShowing=true" in dump,
    }


def foreground(guest):
    return window_state(guest.run("shell", "dumpsys", "window"))


def pulse_events(guest):
    # Only count the test app's fixed events. Never print arbitrary logs.
    pid = guest.run("shell", "pidof", "dev.tether.pulse")
    require(re.fullmatch(r"[1-9]\d*", pid), "expected one Pulse process")
    events = guest.run("logcat", "-d", "-b", "main", "--pid=" + pid, "-v", "raw", "-s", "TetherPulse:I")
    return [event for event in events.splitlines() if event in ("create", "animation", "frame", "click")]


def check_pulse(events, *, before_tap=False):
    # A configuration change during first boot can recreate the activity in
    # the same process. Each instance may signal at most once. The only click
    # must follow its instance's signal. A new instance can appear even
    # after red was decoded, while the probe is collecting these logs.
    active = False
    ready = False
    for event in events:
        if event == "create":
            active, ready = True, False
        elif event in ("animation", "frame"):
            require(active and not ready, "unexpected Pulse readiness signal")
            ready = True
        elif event == "click":
            require(ready, "Pulse click without a ready activity")
    if before_tap:
        require(ready and "click" not in events, "Pulse was not ready for first input")
    else:
        require(events.count("click") == 1, "expected one Pulse click")


def interactive(state):
    return state["pulseFocused"] and state["screenOn"] and not state["keyguard"]


def wait_for_pulse(guest, now=time.monotonic, sleep=time.sleep):
    # A fresh boot can recreate the focused activity just as its first frame
    # appears. Require the same ready instance across a settling interval.
    # Never relaunch the activity or send a tap to clear an overlay.
    deadline = now() + 15
    previous = None
    while True:
        state = foreground(guest)
        events = pulse_events(guest) if interactive(state) else []
        current = now()
        require(current < deadline, f"Pulse did not settle {state}")
        require("click" not in events, "unexpected click during startup")
        if not events or events[-1] not in ("frame", "animation"):
            previous = None
        elif events != previous:
            previous = events
            since = current
        elif current - since >= 2:
            check_pulse(events, before_tap=True)
            print(f"Pulse window ready {state} after {events.count('create')} instance(s)", flush=True)
            return events
        sleep(0.25)


def remaining(deadline):
    seconds = deadline - time.monotonic()
    require(seconds > 0, "agent deadline exceeded")
    return seconds


def read_exact(stream, count, deadline):
    data = bytearray()
    while len(data) < count:
        stream.settimeout(remaining(deadline))
        part = stream.recv(count - len(data))
        require(part, "truncated agent packet")
        data.extend(part)
    return data


# Main.java writes a display packet followed by Annex B H.264 packets.
# Reject configuration changes mid-trial rather than tapping a different display.
def geometry(stream, deadline):
    fields = struct.unpack(">B7i", read_exact(stream, 29, deadline))
    kind, width, height, video_w, video_h, density, rotation, display = fields
    require(kind == 1 and display == 0 and rotation == 0 and density > 0
            and 16 <= video_w <= min(1920, width + 4) and 16 <= video_h <= min(1920, height + 4)
            and video_w % 8 == video_h % 8 == 0 and max(width, height) <= 8192, "unexpected primary display geometry")
    return width, height, video_w, video_h


def packet(stream, deadline):
    kind, _, flags, size = struct.unpack(">BqII", read_exact(stream, 17, deadline))
    require(kind == 2 and flags <= 3 and 0 < size <= 4 * 1024 * 1024, "invalid video packet")
    return flags, read_exact(stream, size, deadline)


def tap(width, height):
    # AndroidAgentClient.sendTouches uses upright logical pixels and big endian fields.
    return b"".join(struct.pack(">BiBiBfff", 1, 0, 1, 0, phase, width / 2, height / 2, pressure)
                    for phase, pressure in ((0, 1.0), (2, 0.0)))


def color(rgb):
    require(len(rgb) == 192, "invalid decoded frame")
    samples = [(y * 8 + x) * 3 for y in range(2, 6) for x in range(2, 6)]
    for name, primary in (("blue", 2), ("red", 0)):
        if all(rgb[i+j] > 220 if j == primary else rgb[i+j] < 50 for i in samples for j in range(3)):
            return name
    return "other"


def decode(h264, deadline):
    # Flush at EOF so even a single keyframe on a static display can be checked.
    result = subprocess.run([
        "ffmpeg", "-v", "error", "-xerror", "-threads", "1", "-max_pixels", "4194304",
        "-f", "h264", "-i", "pipe:0", "-vf", "scale=8:8:flags=area", "-pix_fmt", "rgb24",
        "-threads", "1", "-fps_mode", "passthrough", "-frames:v", "1024", "-f", "rawvideo", "pipe:1",
    ], input=h264, capture_output=True, timeout=min(5, remaining(deadline)), check=True)
    pixels = result.stdout
    require(0 < len(pixels) < 1024 * 192 and len(pixels) % 192 == 0, "invalid H.264 output")
    return len(pixels) // 192, color(pixels[-192:])


def observe(video, control, verify):
    deadline = time.monotonic() + 20
    width, height, video_w, video_h = geometry(video, deadline)
    h264 = bytearray()
    keyframe = False
    before = 0
    largest = 0
    next_decode = 0
    last_color = None
    print(f"Android display {width}x{height}, video {video_w}x{video_h}", flush=True)
    for _ in range(1024):
        flags, payload = packet(video, deadline)
        largest = max(largest, len(payload))
        require(len(h264) + len(payload) <= 12 * 1024 * 1024, "video budget exceeded")
        h264.extend(payload)
        keyframe |= bool(flags & 2)
        if not keyframe:
            continue
        # Batch a burst of packets, but don't wait for a static display to change.
        if time.monotonic() < next_decode and select.select([video], [], [], 0.08)[0]:
            continue
        frames, seen = decode(h264, deadline)
        if seen != last_color:
            print(f"Decoded {frames} frames, latest {seen}, largest packet {largest} bytes", flush=True)
            last_color = seen
        remaining(deadline)
        next_decode = time.monotonic() + 0.25
        if not before and seen == "blue":
            verify()
            before = frames
            print("Decoded blue Pulse frame, sending one tap", flush=True)
            control.settimeout(remaining(deadline))
            control.sendall(tap(width, height))
            deadline = time.monotonic() + 15
        elif before and frames > before and seen == "red":
            print(f"Pulse blue and red verified at {video_w}x{video_h}, largest H.264 packet {largest} bytes")
            return
    raise RuntimeError("no verified Pulse transition within the frame budget")


def agent_pid(data):
    matches = re.findall(rb"^TETHER_PID=([1-9]\d{0,8})\r?$", data, re.MULTILINE)
    require(len(matches) == 1 and int(matches[0]) > 1, "invalid agent PID marker")
    return int(matches[0])


def ready(agent):
    deadline = time.monotonic() + 15
    data = bytearray()
    while len(data) < 8192:
        require(select.select([agent.stdout], [], [], remaining(deadline))[0], "agent readiness timeout")
        chunk = os.read(agent.stdout.fileno(), 1024)
        require(chunk, "agent exited before READY")
        data.extend(chunk)
        if b"READY" in data.splitlines():
            return agent_pid(data)
    raise RuntimeError("missing agent readiness marker")


def stop(agent, guest, pid):
    # AndroidAgentClient.close closes the control, video and process streams
    # in that order. Close our third stream by stopping only our local adb client.
    agent.terminate()
    try:
        status = agent.wait(timeout=3)
    except subprocess.TimeoutExpired:
        agent.kill()
        agent.wait(timeout=3)
        raise RuntimeError("local adb shell did not close")
    finally:
        agent.stdout.close()
    if pid is None:
        return  # Failed before READY. The disposable guest is torn down by the caller.
    guest.verify()
    deadline = time.monotonic() + 5
    while True:
        state = output(*guest.device, "shell", f"if [ -d /proc/{pid} ]; then echo live; else echo gone; fi",
                       timeout=remaining(deadline))
        if state == "gone":
            break
        require(state == "live", "unknown Android agent exit state")
        require(time.monotonic() + 0.1 < deadline, "Android agent survived all three stream closures")
        time.sleep(0.1)
    require(status in (0, -signal.SIGTERM), "adb shell exited unexpectedly")
    print("Verified guest agent exit after closing all three streams")


def dex_hash(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify_dex(guest, dex, expected, refused):
    # Both decisions use the same bounded read of the file about to run.
    receipt = guest.run("shell", "sha256sum", dex, timeout=10).split()

    def accepts(digest):
        return receipt == [digest, dex]

    require(accepts(expected), "guest agent DEX identity mismatch")
    if refused is not None:
        require(not accepts(refused), "earlier trial accepted the current agent DEX")
        print("Probe rejected the current SHA-256 for the earlier guest DEX before input", flush=True)
    print(f"Verified guest agent DEX SHA-256 {expected}", flush=True)


def probe(name, apk, agent_file=DEX, *, built_hash=None, refused_hash=None):
    require(agent_file.is_file() and apk.is_file() and apk.name == "Pulse.apk", "build the DEX and Pulse.apk first")
    expected = dex_hash(agent_file)
    require(built_hash is None or expected == built_hash, "agent DEX changed after build")
    guest = Emulator(name)
    token = "tether-pulse-" + secrets.token_hex(10)
    dex = "/data/local/tmp/" + token + ".dex"
    require(not guest.run("shell", "pm", "list", "packages", "dev.tether.pulse"), "Pulse already installed")
    require("Success" in guest.run("install", str(apk), timeout=45).splitlines(), "Pulse install failed")
    guest.run("push", str(agent_file), dex)
    guest.run("shell", "chmod", "444", dex)
    verify_dex(guest, dex, expected, refused_hash)
    # The disposable test AVD has no user credential. Dismiss its initial
    # system keyguard through the verified transport before starting Pulse.
    guest.run("shell", "wm", "dismiss-keyguard")
    launch = guest.run("shell", "am", "start", "-W", "-n", "dev.tether.pulse/.Pulse", timeout=30)
    require("Status: ok" in launch.splitlines(), "Pulse launch failed")
    initial = wait_for_pulse(guest)
    with ExitStack() as cleanup:
        remote = "localabstract:" + token
        port = int(guest.run("forward", "--no-rebind", "tcp:0", remote))
        require(0 < port <= 65535, "invalid forwarding port")
        cleanup.callback(guest.remove_forward, port, remote)
        guest.verify()
        # exec preserves the shell PID. The only interpolated values are generated here.
        command = (f"echo TETHER_PID=$$; export CLASSPATH={dex}; "
                   f"exec app_process / dev.tether.agent.Main {token} 0")
        agent = subprocess.Popen([*guest.device, "shell", "-T", command],
                                 stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        pid = None
        cleanup.callback(lambda: stop(agent, guest, pid))
        pid = ready(agent)
        fields = guest.run("shell", "cat", f"/proc/{pid}/cmdline").split("\0")
        require("dev.tether.agent.Main" in fields and token in fields, "agent identity mismatch")
        video = cleanup.enter_context(socket.create_connection(("127.0.0.1", port), timeout=5))
        control = cleanup.enter_context(socket.create_connection(("127.0.0.1", port), timeout=5))

        def verify_touch():
            require(pulse_events(guest) == initial, "Pulse activity changed before the tap")
            require(interactive(foreground(guest)), "Pulse lost focus before the tap")

        try:
            observe(video, control, verify_touch)
            events = pulse_events(guest)
            print(f"Pulse signals {events}", flush=True)
            require(events[:len(initial)] == initial, "Pulse history changed during tap")
            check_pulse(events)
        except (RuntimeError, OSError, subprocess.SubprocessError):
            try:
                print(f"Pulse window after video failure {foreground(guest)}", flush=True)
                print(f"Pulse signals after video failure {pulse_events(guest)}", flush=True)
            except (RuntimeError, OSError, subprocess.SubprocessError):
                print("Pulse window unavailable after video failure", flush=True)
            raise


if __name__ == "__main__":
    try:
        require(len(sys.argv) == 3, "usage: probe.py TetherTest-Flow-... /path/to/Pulse.apk")
        probe(sys.argv[1], Path(sys.argv[2]).resolve())
    except (RuntimeError, OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"Android agent probe failed: {error}")
