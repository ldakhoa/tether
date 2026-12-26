#!/usr/bin/env python3
"""Makes room in the Cargo cache that the Tether checkouts on this Mac share.

    Scripts/heavy.sh --alone Scripts/trim-cargo-cache.py [--dry-run]

Cargo never removes anything from a target folder, and every checkout adds its own build of the
workspace's crates, so the shared one grows until the disk is full. Scripts/heavy.sh runs this
before its command when less than 30 GB is free. It runs inside both locks, so no build uses the
cache meanwhile, and removes in this order:

1. object files that an earlier compilation of the same unit left behind,
2. units of checkouts that no longer exist,
3. units that no known checkout claims and that were not built for three hours, oldest first,
4. incremental compilation state, oldest first.

Nobody misses 1 and 2. 3 and 4 cost whoever still needs them one compilation, so they stop once
60 GB are free or the checkouts' own crates are down to 30 GB. Dependencies always stay, and so do
the units known to belong to a checkout that exists. A crate that was only ever built on its own may
name no checkout, and then 3 can take it.
"""

import argparse
import fcntl
import json
import os
import re
import shutil
import sys
import time
from collections import defaultdict
from pathlib import Path

OLD = 3 * 3600
# After an automatic run the next one waits this long, for a disk that is full of something else.
PAUSE = 600

# rustc names the object files of a compilation <unit>.<part of the crate>.<run>.rcgu.o.
OBJECT = re.compile(r"(?P<unit>.+)\.[0-9a-z]+\.(?P<run>[0-9a-z]+)\.rcgu\.(?:o|dwo|bc)$")
# How a file of the workspace appears in a unit's dependency information.
CHECKOUT = re.compile(rb"(/[^\x00-\x1f\"]*?)/Core/(?:Cargo\.toml|crates/)")


class Folder:
    """A folder of the cache: its size, when it was last written, and its old object files."""

    def __init__(self, path):
        self.path = path
        self.size, self.newest = 0, 0.0
        runs = defaultdict(lambda: defaultdict(list))
        for base, _, names in os.walk(path):
            for name in names:
                file = os.path.join(base, name)
                try:
                    about = os.lstat(file)
                except FileNotFoundError:
                    continue
                # A file with several names takes the space once: each name counts for its share.
                size = about.st_blocks * 512 / about.st_nlink
                self.size += size
                self.newest = max(self.newest, about.st_mtime)
                match = OBJECT.match(name)
                if match:
                    runs[base, match["unit"]][match["run"]].append((file, size, about))
        self.old_objects = [found for of_unit in runs.values() for found in earlier(of_unit)]


def earlier(runs):
    """The files, with their sizes, of every compilation but the last.

    Where nothing changed, a compilation links the file of the one before under its own name, and
    that counts as a change of the file for both names. The last compilation is the one that all
    files changed for. If it linked every file, it looks just like the one before: both stay.
    """
    began = {run: min(about.st_ctime for _, _, about in files) for run, files in runs.items()}
    written = {run: max(about.st_mtime for _, _, about in files) for run, files in runs.items()}
    last = {run for run in runs if began[run] >= max(began.values()) - 5}
    last |= {run for run in runs if written[run] == max(written.values())}
    return [(file, size) for run in runs if run not in last for file, size, _ in runs[run]]


class Unit(Folder):
    """One compiled form of one of Tether's crates."""

    def __init__(self, path):
        super().__init__(path)
        # The checkouts it names, its own fingerprints, and those of the units it was built from.
        self.checkouts, self.prints, self.needs = set(), set(), set()
        for file in (path / "fingerprint").iterdir():
            data = file.read_bytes()
            if file.name.startswith("dep-"):
                self.checkouts |= {os.fsdecode(found) for found in CHECKOUT.findall(data)}
            elif file.suffix == ".json":
                try:
                    needs = json.loads(data).get("deps", [])
                except ValueError:  # From a build that was ended while it wrote the file.
                    continue
                self.needs |= {need[3] for need in needs if need[1].startswith("tether")}
            elif re.fullmatch(rb"[0-9a-f]{16}\s*", data):
                self.prints.add(int.from_bytes(bytes.fromhex(data.decode()), "little"))


def share_checkouts(units):
    """Tells each unit its checkout. Only units that read a file by its full path name theirs; a
    unit that was built from another, or for it, comes from the same one."""
    built, linked = defaultdict(set), defaultdict(set)
    for index, unit in enumerate(units):
        for own in unit.prints:
            built[own].add(index)
    for index, unit in enumerate(units):
        for other in set().union(*(built[need] for need in unit.needs if need in built)):
            linked[index].add(other)
            linked[other].add(index)
    left = set(range(len(units)))
    while left:
        group, reached = set(), {left.pop()}
        while reached:
            group |= reached
            reached = set().union(*(linked[index] for index in reached)) - group
        left -= group
        checkouts = set().union(*(units[index].checkouts for index in group))
        for index in group:
            units[index].checkouts = checkouts


def hold_cargo_locks(cache):
    """Keeps out a build that somebody starts without heavy.sh. None when one is running."""
    held = []
    for path in [*cache.glob("*/.cargo-*lock"), *cache.glob("*/*/.cargo-*lock")]:
        held.append(path.open("r+"))
        try:
            fcntl.flock(held[-1], fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return None
    return held


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    option = parser.add_argument
    option("--dry-run", action="store_true", help="only say what would go")
    option("--automatic", action="store_true", help="not again within ten minutes (heavy.sh)")
    option("--free", type=float, default=60, metavar="GB", help="enough free space (60)")
    option("--keep", type=float, default=30, metavar="GB", help="what the crates may take (30)")
    options = parser.parse_args()
    cache = Path(os.environ.get("TETHER_SHARED_TARGET", ""))
    if os.environ.get("TETHER_HEAVY_HELD") != "1" or not cache.is_absolute():
        sys.exit("Run it through Scripts/heavy.sh, so that no build uses the cache meanwhile.")
    if not (cache / "CACHEDIR.TAG").is_file():
        return
    stamp = cache / ".tether-trimmed"
    if options.automatic and stamp.exists() and time.time() - stamp.stat().st_mtime < PAUSE:
        return
    if not options.dry_run:
        locks = hold_cargo_locks(cache)  # Held until this function returns.
        if locks is None:
            sys.exit("A build is using the shared Cargo cache, so it was not trimmed.")
        stamp.touch()

    freed = 0

    def free():
        disk = os.statvfs(cache)
        return (disk.f_bavail * disk.f_frsize + (freed if options.dry_run else 0)) / 1e9

    print(f"Trimming the shared Cargo cache: {free():.1f} GB free.", flush=True)
    builds = [*cache.glob("*/build"), *cache.glob("*/*/build")]
    units = [Unit(path.parent) for build in builds for path in build.glob("tether*/*/fingerprint")]
    share_checkouts(units)
    states = [*cache.glob("*/incremental/*"), *cache.glob("*/*/incremental/*")]
    states = [Folder(path) for path in states]
    kept = sum(folder.size for folder in units + states)

    def remove(what, found, sparing):
        """Removes these files and folders. When sparing, only until there is room enough."""
        nonlocal freed, kept
        count, before = 0, free()
        for path, size in found:
            if sparing and (free() >= options.free or kept <= options.keep * 1e9):
                break
            if not options.dry_run:
                shutil.rmtree(path) if os.path.isdir(path) else os.unlink(path)
            count, freed, kept = count + 1, freed + size, kept - size
        if count:
            print(f"{free() - before:7.1f} GB  {count} {what}", flush=True)

    old_objects = [old for unit in units for old in unit.old_objects]
    remove("object files of earlier compilations", old_objects, sparing=False)
    gone, unknown = [], []
    for unit in units:
        unit.size -= sum(size for _, size in unit.old_objects)
        if not unit.checkouts:
            unknown.append(unit)
        elif not any(os.path.isdir(checkout) for checkout in unit.checkouts):
            gone.append(unit)
    unknown = [unit for unit in unknown if time.time() - unit.newest > OLD]
    for what, folders, sparing in (
        ("units of checkouts that no longer exist", gone, False),
        ("units of no known checkout", unknown, True),
        ("folders of incremental state", states, True),
    ):
        folders.sort(key=lambda folder: folder.newest)
        remove(what, [(folder.path, folder.size) for folder in folders], sparing)
    print(f"{free():.1f} GB {'would be free' if options.dry_run else 'free now'}.")


if __name__ == "__main__":
    main()
