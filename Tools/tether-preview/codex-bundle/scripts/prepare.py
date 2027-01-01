"""Print the path of the Tether Preview program, keeping builds out of the app repo."""

from base64 import b64decode
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import sys
import tempfile
from zipfile import BadZipFile, ZipFile

SKILL = Path(__file__).resolve().parents[1]
# A partial install must fail before opening a damaged bundle.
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


def prepare(skill, cache):
    assets = skill / "assets"
    manifest = (assets / "runtime.json").read_bytes()
    if digest(manifest) != BUNDLE_SHA256:
        raise ValueError("Tether runtime manifest changed. Reinstall the plugin.")
    target = cache / ("bundled-" + BUNDLE_SHA256)
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    if cache.is_symlink() or cache.stat().st_uid != os.geteuid() or cache.stat().st_mode & 0o077:
        raise ValueError("Tether's preview cache must be private to the current user.")
    if not target.exists():
        with tempfile.TemporaryDirectory(dir=cache) as folder:
            work = Path(folder)
            output = work / "ready"
            output.mkdir(mode=0o700)
            program = output / "tether-preview"
            assemble(assets, json.loads(manifest), program)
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


if __name__ == "__main__":
    os.umask(0o077)
    root = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    try:
        if not root.is_absolute():
            raise ValueError("Use an absolute XDG_CACHE_HOME outside the app project.")
        print(prepare(SKILL, root / "tether" / "codex-preview"))
    except (ValueError, OSError, KeyError, BadZipFile) as error:
        sys.exit(f"Tether Preview: {error}")
