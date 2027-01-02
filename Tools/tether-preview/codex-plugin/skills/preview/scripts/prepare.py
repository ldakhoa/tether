"""Build and cache the public Tether Preview at a fixed revision outside the app.

    prepare.py                                 # prints the path of the Tether Preview program
    prepare.py --watch APP --runner-port PORT  # compiles the app and loads each edit into it

--watch installs Tether's own SwiftUI compiler when it is missing, and passes its other options on
to `build.py watch` of the same revision. Use --cached-only when reading an existing preview. It
never fetches or builds.
"""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from zipfile import BadZipFile, ZipFile

REPOSITORY = "https://github.com/ldakhoa/tether.git"
REVISION = "75b57851549fb933f10626a26067a4a2605aebe1"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def environment():
    """Without app-specific command, index, or node preload configuration."""
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0", CI="true")
    for inherited in ("NODE_OPTIONS", "BASH_ENV", "ENV", "CDPATH", "GIT_CONFIG_COUNT",
                      "GIT_CONFIG_PARAMETERS", "GIT_PREFIX", "GIT_OBJECT_DIRECTORY", "PYTHONPATH"):
        env.pop(inherited, None)
    for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "MAKEFILES", "MAKEFLAGS"):
        env.pop(name, None)
    return env


def from_github(work, program):
    """Source-only installations build a fixed, shallow checkout once per computer."""
    env = environment()

    def run(*args, capture=False):
        return subprocess.run(args, cwd=work, check=True, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE if capture else sys.stderr, env=env).stdout

    print(f"Preparing Tether Preview from {REPOSITORY} at {REVISION}", file=sys.stderr)
    run("git", "init", "-q")
    run("git", "remote", "add", "origin", REPOSITORY)
    run("git", "fetch", "-q", "--no-tags", "--depth=1", "--filter=blob:none", "origin", REVISION)
    if run("git", "rev-parse", "FETCH_HEAD", capture=True).decode().strip() != REVISION:
        raise ValueError("GitHub did not return the pinned Tether revision.")
    run("git", "sparse-checkout", "set", "Packages/TetherRemote/Web", "Packages/TetherWebShared",
        "Tools/tether-preview", "Tools/LakesideDemo/Assets", "Scripts")
    run("git", "checkout", "-q", "--detach", REVISION)
    command = ["make", "web-preview", "JOBS=8"]
    if not shutil.which("pnpm"):
        command = ["npm", "exec", "--yes", "--package=pnpm@10.33.0", "--", *command]
    run(*command)
    shutil.copyfile(work / "build" / "tether-preview", program)


def prepare(cache, cached_only):
    target = cache / ("source-" + REVISION)
    if cached_only and not target.exists():
        raise ValueError("Use the same XDG_CACHE_HOME as the running Tether Preview.")
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    if cache.is_symlink() or cache.stat().st_uid != os.geteuid() or cache.stat().st_mode & 0o077:
        raise ValueError("Tether's preview cache must be private to the current user.")
    if not target.exists():
        with tempfile.TemporaryDirectory(dir=cache) as folder:
            output = Path(folder) / "ready"
            output.mkdir(mode=0o700)
            program = output / "tether-preview"
            # The checkout stays, because the compiler runs from it.
            checkout = output / "source"
            checkout.mkdir()
            from_github(checkout, program)
            with ZipFile(program) as bundle:
                for item in ("__main__.py", "render.py", "agent.py", "follow.py", "accessibility.js", "preview.html", "portal.html",
                             "LICENSE.txt", "THIRD-PARTY-LICENSES.txt"):
                    bundle.getinfo(item)
                if bundle.testzip() is not None:
                    raise ValueError("Incomplete Tether Preview program.")
            (output / "sha256").write_text(digest(program.read_bytes()))
            try:
                output.rename(target)
            except OSError:
                if not target.is_dir():
                    raise
                # A concurrent launch finished first. Verify that result below.
    program = target / "tether-preview"
    if (target.is_symlink() or program.is_symlink() or (target / "sha256").is_symlink()
            or digest(program.read_bytes()) != (target / "sha256").read_text()):
        raise ValueError("The cached Tether Preview program changed. Use a fresh private cache.")
    return program


def watch(program, app, options):
    """Compile the app with Tether's compiler and follow its edits, in place of this process."""
    checkout, env = program.parent / "source", environment()

    def git(*args):
        return subprocess.run(["git", *args], cwd=checkout, env=env, check=True, text=True,
                              stdout=subprocess.PIPE).stdout.strip()

    if git("rev-parse", "HEAD") != REVISION or git("status", "--porcelain", "--untracked-files=no"):
        raise ValueError("The cached Tether source changed. Use a fresh private cache.")
    folder = checkout / "Tools/tether-preview/swiftui"
    version = re.search(r'^SWIFT_VERSION = "([\d.]+)"$', (folder / "build.py").read_text(), re.M)[1]
    # Swift is kept where setup-linux.sh puts it, so another session on this computer finds it.
    swift = Path(env.setdefault("TETHER_SWIFT_HOME", str(Path.home() / f".local/share/tether/swift-{version}")))
    env["PATH"] = f"{swift / 'usr/bin'}{os.pathsep}{env.get('PATH', os.defpath)}"
    ready = program.parent / "compiler-ready"
    if not ready.is_file() or not shutil.which("swift", path=env["PATH"]):
        print(f"Installing Swift {version} and Tether's SwiftUI compiler", file=sys.stderr)
        subprocess.run([str(folder / "setup-linux.sh")], check=True, stdin=subprocess.DEVNULL,
                       stdout=sys.stderr, env=env)
        # Swift's own download of its WebAssembly SDK sometimes crashes, and then works the next time.
        tools = [sys.executable, "-E", "-s", "-c", "import build; build.check_tools()"]
        for last in (False, False, True):
            if not subprocess.run(tools, cwd=folder, check=last, stdin=subprocess.DEVNULL,
                                  stdout=sys.stderr, env=env).returncode:
                break
        ready.touch()
    command = [sys.executable, "-E", "-s", str(folder / "build.py"), "watch", str(app),
               "--tether", str(program), *options]
    sys.stderr.flush()
    os.execve(sys.executable, command, env)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--cached-only", action="store_true", help="Never build or download on a cache miss")
    parser.add_argument("--watch", type=Path, metavar="APP",
                        help="one Swift file, or the source folder of one app target, to compile and follow")
    args, options = parser.parse_known_args()
    if options and not args.watch:
        parser.error("unrecognized arguments: " + " ".join(options))
    root = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    try:
        if not root.is_absolute():
            raise ValueError("Use an absolute XDG_CACHE_HOME outside the app project.")
        program = prepare(root / "tether" / "codex-preview", args.cached_only)
        if args.watch:
            watch(program, args.watch.resolve(strict=True), options)
        print(program)
    except subprocess.CalledProcessError as error:
        failed = Path(error.cmd[0]).name
        if failed == "setup-linux.sh":
            sys.exit("Tether's SwiftUI compiler could not be installed. The lines above say why. "
                     "It needs Ubuntu 24.04 or Debian 13 and access to download.swift.org, www.swift.org and npm.")
        sys.exit(f"Tether source setup failed in {failed}. Check GitHub and npm access "
                 "and Git, Make, Node 22.18+ and pnpm or npm.")
    except (ValueError, OSError, KeyError, BadZipFile) as error:
        sys.exit(f"Tether Preview: {error}")
