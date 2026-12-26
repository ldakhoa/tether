"""Let Cargo reuse a cached build of the crates a commit did not change.

Cargo rebuilds a crate whose source files are newer than its last build, and a fresh checkout makes
every file new. `record` notes which contents a finished build saw. After that build is restored
from the cache, `restore` gives an old date to every file that still has those contents.

Record only after a build of everything the cache holds: a crate that was not built again would
otherwise pass as built from the newer sources.
"""

import json
import os
from pathlib import Path
import subprocess
import sys

RECORD = Path("Core/target/ci-sources.json")
OLD = 978307200  # 1 January 2001


def contents():
    """The Git object of every tracked file, links and submodules aside."""
    listing = subprocess.check_output(["git", "ls-tree", "-r", "-z", "HEAD"])
    files = {}
    for entry in listing.split(b"\0"):
        if entry:
            meta, path = entry.split(b"\t", 1)
            mode, _, blob = meta.split()
            if mode in (b"100644", b"100755"):
                files[os.fsdecode(path)] = blob.decode()
    return files


def record():
    RECORD.write_text(json.dumps(contents()))


def restore():
    try:
        built = json.loads(RECORD.read_text())
    except (OSError, ValueError):
        print("No earlier build to reuse.")
        return
    now = contents()
    same = [path for path, blob in now.items() if built.get(path) == blob]
    for path in same:
        os.utime(path, (OLD, OLD))
    print(f"{len(same)} of {len(now)} files are unchanged since the cached build.")


if __name__ == "__main__":
    {"record": record, "restore": restore}[sys.argv[1]]()
