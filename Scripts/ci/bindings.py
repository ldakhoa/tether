"""Package the Release inputs shared by the Swift and standalone jobs."""

import hashlib
import os
from pathlib import Path
import shutil
import sys
import tarfile

AGENT = Path("Packages/TetherAgent")
REMOTE = Path("Packages/TetherRemote")
HELPERS = (Path("Core/build/tether"), Path("Core/build/tether-mcp"))
SWIFT = (
    AGENT / "Sources/TetherCoreFFI/TetherCoreFFI.swift",
    REMOTE / "Sources/TetherRemoteFFI/TetherRemoteFFI.swift",
)
CORE_LIB = AGENT / "Frameworks/TetherCoreRust.xcframework"
REMOTE_LIB = REMOTE / "Frameworks/TetherRemoteRust.xcframework"
WEB = REMOTE / "Sources/TetherRemoteHost/Web"
WASM = REMOTE / "Web/src/pkg"
DIRECTORIES = (CORE_LIB, REMOTE_LIB, WEB, WASM)


def required_files():
    yield from HELPERS
    yield from SWIFT
    yield CORE_LIB / "Info.plist"
    yield CORE_LIB / "macos-arm64/libtether_ffi.a"
    yield CORE_LIB / "macos-arm64/Headers/module.modulemap"
    yield CORE_LIB / "macos-arm64/Headers/TetherCoreRust.h"
    yield REMOTE_LIB / "Info.plist"
    for target in ("macos-arm64", "ios-arm64", "ios-arm64-simulator"):
        yield REMOTE_LIB / target / "libtether_remote_ffi.a"
        yield REMOTE_LIB / target / "Headers/TetherRemoteRust/module.modulemap"
        yield REMOTE_LIB / target / "Headers/TetherRemoteRust/TetherRemoteRust.h"
    for page in ("index.html", "THIRD-PARTY-LICENSES.txt", "dashboard/ui.js", "dashboard/ui.css",
                 "dashboard/theme.js", "dashboard/selectorReview.js", "dashboard/THIRD-PARTY-LICENSES.txt"):
        yield WEB / page
    for module in ("tether_remote_wasm", "tether_h264_wasm"):
        for suffix in (".js", ".d.ts", "_bg.wasm"):
            yield WASM / (module + suffix)


def products():
    for path in required_files():
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing or empty build product: {path}")
        if path in HELPERS and not os.access(path, os.X_OK):
            raise ValueError(f"Non-executable helper: {path}")
    yield from HELPERS
    yield from SWIFT
    for root in DIRECTORIES:
        if root.is_symlink():
            raise ValueError(f"Unexpected link: {root}")
        for path in sorted(root.rglob("*")):
            if path.is_symlink():
                raise ValueError(f"Unexpected link: {path}")
            if path.is_file():
                yield path


def fingerprint():
    """Cover all slices, generated code and hashed browser assets, including their names."""
    digest = hashlib.sha256()
    for path in products():
        digest.update(os.fsencode(path) + b"\0")
        content = hashlib.sha256()
        with path.open("rb") as f:
            for block in iter(lambda: f.read(1024 * 1024), b""):
                content.update(block)
        digest.update(content.digest())
    return digest.hexdigest()


def verify(expected):
    if not expected or fingerprint() != expected:
        raise ValueError("Release products do not match the producer.")


def pack(archive):
    with tarfile.open(archive, "w:gz", compresslevel=1, dereference=True) as bundle:
        for path in products():
            bundle.add(path, recursive=False)


def unpack(archive):
    # Write only regular product files, never links, source files or archive permissions.
    with tarfile.open(archive, "r:gz") as bundle:
        for item in bundle:
            path = Path(item.name)
            allowed = path in HELPERS + SWIFT or any(root in path.parents for root in DIRECTORIES)
            if (not item.isfile() or not allowed or ".." in path.parts
                    or path.resolve() != Path.cwd() / path):
                raise ValueError(f"Unexpected archive member: {path}")
            path.parent.mkdir(parents=True, exist_ok=True)
            with bundle.extractfile(item) as source, path.open("wb") as dest:
                shutil.copyfileobj(source, dest)
            path.chmod(0o755 if path in HELPERS else 0o644)


if __name__ == "__main__":
    cmd, *args = sys.argv[1:]
    if cmd == "pack":
        pack(*args)
    elif cmd == "unpack":
        unpack(*args)
    elif cmd == "fingerprint":
        print(fingerprint())
    elif cmd == "verify":
        verify(os.environ["TETHER_CI_BINDINGS"])
        print("Using verified Release bindings and browser assets.")
    else:
        sys.exit(f"Unknown bindings command: {cmd}")
