"""Private upgrade rehearsal on a pair of hosted runners. No release or external server."""

import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
from subprocess import run

helpers = runpy.run_path(str(Path(__file__).with_name("local_upgrade.py")))
change = helpers["change"]
serve = helpers["serve"]
target = "x86_64-unknown-linux-musl"
port = 49377
epoch = "1700000000"
version = "0.8.1"
filename = f"tether-fleet-{version}-{target}.tar.gz"


def build(built, folder):
    source = folder / "source"
    source.mkdir()
    with subprocess.Popen(["git", "archive", "HEAD"], stdout=subprocess.PIPE) as archive:
        run(["tar", "-xf", "-", "-C", source], stdin=archive.stdout, check=True)
        assert archive.wait() == 0
    core = source / "Core"
    change(core / "Cargo.toml", 'version = "0.8.0"\n', f'version = "{version}"\n')
    run(["cargo", "build", "-j", "4", "-p", "tether-hub", "--bins"], cwd=core, check=True)
    shutil.copy2(core / "target/debug/tether-hub", built / "tether-hub")
    run(["Tools/tether-distribution/linux-programs.sh", target], check=True, cwd=source,
        env={**os.environ, "SOURCE_DATE_EPOCH": epoch})
    # Transfer only the fixture program and its required notices. Recreate
    # the exact archive locally inside the disposable WSL distribution.
    shutil.copytree(source / "build/fleet" / target, built / "next")
    shutil.copy2(source / "build/fleet-release" / (filename + ".sha256"), built / "expected.txt")

    # Only the old test program reads a fixture over loopback. The disposable
    # server generates its key in WSL. No keys travel between the runners.
    for name in ["Cargo.toml", "Cargo.lock"]:
        shutil.copyfile(Path("Core") / name, core / name)
    updater = core / "crates/tether-update/src"
    change(updater / "package/release.rs", '"https://github.com/ldakhoa/tether/releases"',
           f'"https://127.0.0.1:{port}/releases"')
    change(updater / "package.rs", '"--disable",\n            "--proto",',
           '"--disable", "--cacert", "/var/tmp/tether-wsl-test/server.pem", "--proto",')
    run(["cargo", "build", "--locked", "-j", "4", "-p", "tether-fleet"], cwd=core, check=True)
    shutil.copy2(core / "target/debug/tether-fleet", built / "tether-fleet")
    for path, expected in [(built / "tether-fleet", "0.8.0"), (built / "tether-hub", version),
                           (built / "next/bin/tether-fleet", version)]:
        assert subprocess.check_output([path, "--version"], text=True).strip() == f"{path.name} {expected}"


def check(built, folder):
    assert "microsoft" in os.uname().release.lower() and Path.home().name == "keeper"
    local = Path.home() / ".local"
    bin_dir = local / "bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    installed = bin_dir / "tether-fleet"
    assert not installed.exists() and not installed.is_symlink()
    shutil.copy2(built / "tether-fleet", installed)
    root = folder / "files"
    release = root / "releases/download" / ("v" + version)
    release.mkdir(parents=True)
    item = release / filename
    with item.open("xb") as output, subprocess.Popen([
        "tar", "--sort=name", "--owner=0", "--group=0", "--numeric-owner",
        "--mode=u=rwX,go=rX", "--format=ustar", "--mtime=@" + epoch,
        "-cf", "-", "-C", built / "next", "LICENSE", "RUST-NOTICES.txt", "bin/tether-fleet"
    ], stdout=subprocess.PIPE) as raw:
        run(["gzip", "-n", "-9"], check=True, stdin=raw.stdout, stdout=output)
        assert raw.wait() == 0
    shutil.copy2(built / "expected.txt", release / "SHA256SUMS")
    run(["sha256sum", "--check", "SHA256SUMS"], check=True, cwd=release)
    with tarfile.open(item, "r:gz") as archive:
        expected = hashlib.sha256(archive.extractfile("bin/tether-fleet").read()).digest()
    assert hashlib.sha256(installed.read_bytes()).digest() != expected
    with serve(folder, root, port) as server:
        cert_dir = Path("/var/tmp/tether-wsl-test")
        cert_dir.mkdir(mode=0o700)
        shutil.copy2(folder / "server.pem", cert_dir / "server.pem")
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            env = dict(os.environ)
            del env["CHECK_BUILT"]
            run([Path(__file__).with_name("run.sh"), "account"], check=True, env={
                **env, "CHECK_HUB": str(built / "tether-hub"), "CHECK_FLEET": str(installed),
                "CHECK_DEX": str(built / "agent.dex"), "CHECK_APK": str(built / "app.apk"),
                "CHECK_FOREIGN_APK": str(built / "foreign.apk"),
                "CHECK_UPDATES": "1", "CHECK_WSL_UPGRADE": "1", "CHECK_LOCAL_UPGRADE": version,
            })
        finally:
            server.shutdown()
            thread.join()
    assert hashlib.sha256(installed.read_bytes()).digest() == expected
    print("After the WSL upgrade the installed program matches the static Linux build byte for byte.")


if __name__ == "__main__":
    assert os.environ["RUNNER_ENVIRONMENT"] == "github-hosted" and os.getuid() != 0
    assert os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch"
    with tempfile.TemporaryDirectory() as td:
        {"build": build, "run": check}[sys.argv[1]](Path(sys.argv[2]), Path(td))
