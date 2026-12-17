"""Own the disposable Linux guest. Local Macs use the existing with-emulator.sh wrapper."""

import os
import signal
import subprocess
import tempfile
import uuid
from contextlib import contextmanager
from pathlib import Path

from probe import probe, require


def interrupt(_signal, _frame):
    raise KeyboardInterrupt


@contextmanager
def temporary_guest(parent):
    # The probe can raise before the success path. Make teardown independently observable.
    scratch = tempfile.TemporaryDirectory(dir=parent)
    try:
        with scratch as directory:
            yield Path(directory)
    finally:
        require(not os.path.lexists(scratch.name), "disposable AVD directory survived cleanup")
        print("Removed disposable AVD directory", flush=True)


def main():
    env = os.environ
    require(env.get("FLEET_RUNNER") == "github-hosted" and env.get("GITHUB_ACTIONS") == "true"
            and env.get("RUNNER_OS") == "Linux" and env.get("RUNNER_ARCH") == "X64",
            "expected a disposable GitHub-hosted Linux x64 runner")
    sdk = Path(env["ANDROID_HOME"])
    emulator = sdk / "emulator/emulator"
    manager = sdk / "cmdline-tools/latest/bin/avdmanager"
    image = "system-images;android-35;google_apis;x86_64"
    name = "TetherTest-Flow-" + str(uuid.uuid4())[:12]
    signal.signal(signal.SIGTERM, interrupt)
    with temporary_guest(env["RUNNER_TEMP"]) as work:
        avds = work / "avd"
        avds.mkdir()
        env["ANDROID_AVD_HOME"] = str(avds)
        apk = work / "Pulse.apk"
        # Keep the dex builder on the requested SDK even if newer tools are installed.
        for folder, version in (("platforms", "android-35"), ("build-tools", "35.0.0")):
            (work / folder).mkdir()
            (work / folder / version).symlink_to(sdk / folder / version, target_is_directory=True)
        subprocess.run(["bash", "Scripts/build-android-agent.sh", "--force"], check=True,
                       timeout=90, env={**env, "ANDROID_HOME": str(work)})
        subprocess.run(["bash", "Scripts/fixtures/android-session/build.sh", apk, "pulse"],
                       check=True, timeout=90)
        subprocess.run([manager, "create", "avd", "-n", name, "-k", image, "-d", "pixel_5"],
                       input=b"no\n", check=True, timeout=90)
        subprocess.run([sdk / "platform-tools/adb", "start-server"], check=True, timeout=20)
        child = subprocess.Popen([
            emulator, "-avd", name, "-port", "5600", "-accel", "on", "-gpu", "swiftshader",
            "-no-window", "-no-audio", "-no-snapshot", "-no-boot-anim", "-grpc-use-token",
        ], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            env.update(TETHER_ISOLATED_TEST_DEVICES="1", TETHER_EMULATOR_PID=str(child.pid),
                       TETHER_EMULATOR_AVD=name, TETHER_EMULATOR_SERIAL="emulator-5600",
                       TETHER_EMULATOR_CONSOLE_PORT="5600")
            probe(name, apk)
            require(child.poll() is None, "emulator exited during the trial")
        finally:
            # Never issue an adb shutdown or a name-based kill. Wait for this child only.
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait(timeout=5)
                    raise RuntimeError("emulator required forced termination")
            require(child.poll() is not None, "emulator process still running")
            print("Verified emulator process exit", flush=True)


if __name__ == "__main__":
    main()
