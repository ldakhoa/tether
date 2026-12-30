"""Print the path of the Tether Preview program, keeping builds out of the app repo."""

from base64 import b64decode
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import tempfile
from zipfile import BadZipFile, ZipFile

SKILL = Path(__file__).resolve().parents[1]
REPOSITORY = "https://github.com/ldakhoa/tether.git"
# Reviewed preview source for installs from the GitHub marketplace. Never run
# the app project's Makefile or silently switch to a moving branch.
REVISION = "3d6c117fef607cd9d4517c6c782055992b1b6978"
# The directory packager fills this in. A partial install must not download
# anything or silently start a different version.
BUNDLE_SHA256 = None


def digest(data):
    return hashlib.sha256(data).hexdigest()


def assemble(assets, manifest, program):
    """The directory package includes ordinary, inspectable files, even offline."""
    if not isinstance(manifest, dict) or not manifest:
        raise ValueError("Invalid Tether runtime manifest.")
    with ZipFile(program, "x") as output:
        for name, expected in manifest.items():
            path = PurePosixPath(name)
            if not name or path.is_absolute() or ".." in path.parts or str(path) != name or "\\" in name:
                raise ValueError("Invalid Tether runtime filename.")
            # Hosted skill providers can expose text resources only. All code
            # stays plain text. Only the model and the PNGs need decoding.
            binary = path.suffix in {".bin", ".png"}
            source = assets / "live" / (name + ".b64.txt" if binary else name)
            if source.is_symlink() or not source.is_file():
                raise ValueError(f"Missing Tether runtime file: {name}")
            data = source.read_bytes()
            if binary:
                data = b64decode(data.strip(), validate=True)
            if digest(data) != expected:
                raise ValueError(f"Tether runtime file changed: {name}")
            output.writestr(name, data)


def from_github(work, program):
    """Source-only installations build a fixed, shallow checkout once per computer."""
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0")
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
    command = ["make", "web-preview", "JOBS=8"]
    if not shutil.which("pnpm"):
        command = ["npm", "exec", "--yes", "--package=pnpm@10.33.0", "--", *command]
    run(*command)
    shutil.copyfile(work / "build" / "tether-preview", program)


def prepare(skill, cache):
    assets = skill / "assets"
    bundled = assets / "runtime.json"
    # A broken installation is an error. Don't replace damaged local files
    # with a network download.
    if BUNDLE_SHA256:
        manifest = bundled.read_bytes()
        if digest(manifest) != BUNDLE_SHA256:
            raise ValueError("Tether runtime manifest changed. Reinstall the plugin.")
        key = "bundled-" + BUNDLE_SHA256
    else:
        manifest = None
        key = "source-" + REVISION
    target = cache / key
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    if cache.is_symlink() or cache.stat().st_uid != os.geteuid() or cache.stat().st_mode & 0o077:
        raise ValueError("Tether's preview cache must be private to the current user.")
    if not target.exists():
        with tempfile.TemporaryDirectory(dir=cache) as folder:
            work = Path(folder)
            output = work / "ready"
            output.mkdir(mode=0o700)
            program = output / "tether-preview"
            if manifest is not None:
                assemble(assets, json.loads(manifest), program)
            else:
                from_github(work, program)
            with ZipFile(program) as bundle:
                for item in ("__main__.py", "render.py", "agent.py", "accessibility.js", "preview.html",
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
    if (target.is_symlink() or program.is_symlink()
            or digest(program.read_bytes()) != (target / "sha256").read_text()):
        raise ValueError("The cached Tether Preview program changed. Use a fresh private cache.")
    return program


if __name__ == "__main__":
    os.umask(0o077)
    root = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    try:
        if not root.is_absolute():
            raise ValueError("Use an absolute XDG_CACHE_HOME outside the app project.")
        print(prepare(SKILL, root / "tether" / "codex-preview"))
    except subprocess.CalledProcessError as error:
        sys.exit(f"Tether source setup failed in {error.cmd[0]}. Check GitHub and npm access "
                 "or use the plugin with its bundled runtime.")
    except (ValueError, OSError, KeyError, BadZipFile) as error:
        sys.exit(f"Tether Preview: {error}")
