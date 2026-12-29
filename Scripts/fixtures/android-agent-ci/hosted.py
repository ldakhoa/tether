"""Own the disposable Linux guest. Local Macs use the existing with-emulator.sh wrapper."""

import os
import shutil
import signal
import subprocess
import tempfile
import uuid
from contextlib import contextmanager
from pathlib import Path

from probe import dex_hash, output, probe, require

AGENT = Path("Packages/TetherAndroid/Agent")
BUILDER = Path("Scripts/build-android-agent.sh")


def agent_source(root, expected):
    source = AGENT / "src"
    checkout = ("git", "-C", root)
    revision = output(*checkout, "rev-parse", "HEAD")
    require(revision == expected, "unexpected agent source commit")
    require(not output(*checkout, "status", "--porcelain", "--ignored", "--untracked-files=all", "--", source),
            "agent sources changed after checkout")
    tree = output(*checkout, "rev-parse", f"HEAD:{source}")
    print(f"Agent source commit {revision}, source tree {tree}", flush=True)
    return tree


def build_agent(work, root):
    subprocess.run(["bash", root / BUILDER, "--force"], check=True,
                   timeout=90, env={**os.environ, "ANDROID_HOME": str(work)})
    dex = root / AGENT / "build/TetherAndroidAgent.dex"
    digest = dex_hash(dex)
    print(f"Built agent DEX SHA-256 {digest}", flush=True)
    return dex, digest


def trial_agent(work, env):
    choice = env["AGENT_UNDER_TEST"]
    require(choice in ("current", "earlier"), "unknown agent trial")
    print(f"Candidate probe with {choice} agent source", flush=True)
    candidate = Path.cwd()
    current_tree = agent_source(candidate, env["GITHUB_SHA"])
    current, current_hash = build_agent(work, candidate)
    if choice == "current":
        return current, current_hash, None

    earlier = candidate / "earlier-agent"
    earlier_tree = agent_source(earlier, env["EARLIER_AGENT_SHA"])
    require(earlier_tree != current_tree, "agent source trees are identical")
    # Run the candidate's builder in a separate root with only the pinned
    # Java sources. Never run a script from the earlier checkout.
    (work / BUILDER.parent).mkdir()
    shutil.copyfile(candidate / BUILDER, work / BUILDER)
    (work / AGENT).mkdir(parents=True)
    (work / AGENT / "src").symlink_to(earlier / AGENT / "src", target_is_directory=True)
    previous, previous_hash = build_agent(work, work)
    require(previous_hash != current_hash, "agent DEX files are identical")
    return previous, previous_hash, current_hash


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
        agent, built_hash, refused_hash = trial_agent(work, env)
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
            probe(name, apk, agent, built_hash=built_hash, refused_hash=refused_hash)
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
