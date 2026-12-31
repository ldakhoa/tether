"""Build and cache the public Tether Preview at a fixed revision outside the app.

The source install and cache layout follow Tether's published Codex skill.
Use --cached-only when reading an existing preview. It never fetches or builds.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from zipfile import BadZipFile, ZipFile

REPOSITORY = "https://github.com/ldakhoa/tether.git"
REVISION = "e1adf480323188246080583ada3d65e60a24c353"


# Remove this backport when REVISION includes the in-browser SwiftUI window.
PORTAL_PATCH = Path(__file__).with_name("portal.patch")
PATCH_SHA256 = "6de6175f4a0d9966f4ca9f015e13d6e1d78d7a0d78b9d5d9382126cae74e2078"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def from_github(work, program):
    """Source-only installations build a fixed, shallow checkout once per computer."""
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0", CI="true")
    # Do not use app-specific command, index, or node preload configuration.
    for inherited in ("NODE_OPTIONS", "BASH_ENV", "ENV", "CDPATH", "GIT_CONFIG_COUNT",
                      "GIT_CONFIG_PARAMETERS", "GIT_PREFIX", "GIT_OBJECT_DIRECTORY", "PYTHONPATH"):
        env.pop(inherited, None)
    for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "MAKEFILES", "MAKEFLAGS"):
        env.pop(name, None)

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
    if digest(PORTAL_PATCH.read_bytes()) != PATCH_SHA256:
        raise ValueError("Unexpected portal patch.")
    run("git", "apply", "--", str(PORTAL_PATCH.resolve()))
    command = ["make", "web-preview", "JOBS=8"]
    if not shutil.which("pnpm"):
        command = ["npm", "exec", "--yes", "--package=pnpm@10.33.0", "--", *command]
    run(*command)
    shutil.copyfile(work / "build" / "tether-preview", program)


def prepare(cache, cached_only):
    target = cache / ("source-" + REVISION + "-" + PATCH_SHA256)
    if cached_only and not target.exists():
        raise ValueError("Use the same XDG_CACHE_HOME as the running Tether Preview.")
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    if cache.is_symlink() or cache.stat().st_uid != os.geteuid() or cache.stat().st_mode & 0o077:
        raise ValueError("Tether's preview cache must be private to the current user.")
    if not target.exists():
        with tempfile.TemporaryDirectory(dir=cache) as folder:
            work = Path(folder)
            output = work / "ready"
            output.mkdir(mode=0o700)
            program = output / "tether-preview"
            from_github(work, program)
            with ZipFile(program) as bundle:
                for item in ("__main__.py", "render.py", "agent.py", "accessibility.js", "preview.html", "portal.html",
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
    if (target.is_symlink() or program.is_symlink() or (target / 'sha256').is_symlink()
            or digest(program.read_bytes()) != (target / "sha256").read_text()):
        raise ValueError("The cached Tether Preview program changed. Use a fresh private cache.")
    return program


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cached-only', action='store_true', help='Never build or download on a cache miss')
    args = parser.parse_args()
    root = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    try:
        if not root.is_absolute():
            raise ValueError("Use an absolute XDG_CACHE_HOME outside the app project.")
        print(prepare(root / "tether" / "codex-preview", args.cached_only))
    except subprocess.CalledProcessError as error:
        sys.exit(f"Tether source setup failed in {error.cmd[0]}. Check GitHub and npm access "
                 "and Git, Make, Node 22.18+ and pnpm or npm.")
    except (ValueError, OSError, KeyError, BadZipFile) as error:
        sys.exit(f"Tether Preview: {error}")
