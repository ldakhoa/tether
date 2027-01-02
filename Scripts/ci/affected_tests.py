"""Run only the Rust tests that a pull request's changes can reach.

`plan` prints what to run as JSON. Cargo then compiles every test as usual and starts each test
program through `run`, its target runner, which skips the ones the plan leaves out:

    python3 Scripts/ci/affected_tests.py plan > "$plan"
    TETHER_TEST_PLAN="$plan" \\
      CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="python3 $PWD/Scripts/ci/affected_tests.py run" \\
      cargo test --workspace

A changed crate, or one that a changed file is compiled into, runs its own tests and those of every
crate that depends on it. A changed file under tests/ runs the test programs it is part of. Many
tests also read files of other crates or from outside Core, such as a guide or a fixture: each runs
when a path written in its source leads to a changed file. Whatever cannot be told apart runs
everything.
"""

import json
import os
from pathlib import Path
import re
import subprocess
import sys

from swift_checks import changed_files

# The unit tests of a crate's library and programs, which Cargo builds from src/.
UNIT = "unit"
# A change to one of these can change what any test does, or which ones run.
EVERYTHING = re.compile(r"""
    \.cargo/ | Core/(?!crates/) | Core/crates/[^/]+/(Cargo\.toml|build\.rs)$ | rust-toolchain\.toml$
    | Scripts/check\.sh$ | Scripts/ci/(affected_tests|swift_checks)\.py$ | \.github/workflows/core\.yml$
""", re.VERBOSE)
# A path that climbs out of a folder, as Rust code writes it: "../../docs/guide.md", "..",
# "{root}/../docs". These two ways to write one start at the source file. Any other starts at the
# crate, CARGO_MANIFEST_DIR.
CLIMB = re.compile(r'''(include(?:_str|_bytes)?!\(\s*|\#\[path\s*=\s*)?
                       "(?:\{[^}"\n]*\})?/?((?:\.\./)+[^"\n]*|\.\.(?:/\.\.)*)"''', re.VERBOSE)
# .join("..").join("docs") is one path.
JOINED = re.compile(r'"\)\s*\.join\("')
# A module in a file of its own, with the attributes that may name the file.
MODULE = re.compile(r"((?:#\[[^\]]*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?\bmod\s+(\w+)\s*;")
MODULE_PATH = re.compile(r'\bpath\s*=\s*"([^"]+)"')
# Where a source file's own tests begin. Clippy refuses code after them.
OWN_TESTS = re.compile(r"#\[cfg\(test\)\]\s*mod\s+\w+\s*\{")
# The repository's folder may be found by going up from the crate instead.
ABOVE = re.compile(r"\.(?:parent|ancestors)\(\)")
# A test that starts one of these also runs what the program imports.
PROGRAM = (".mjs", ".js", ".ts", ".sh", ".py")
# What such a program never reads.
NOT_IMPORTED = re.compile(r"Core/crates/|.*\.(md|swift|png|heic|webp)$")


def workspace():
    """Each crate's local dependencies, for its tests and examples too."""
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--manifest-path", "Core/Cargo.toml", "--locked", "--format-version", "1",
         "--no-deps"], timeout=60,
    ))
    graph = {}
    for package in metadata["packages"]:
        name = package["name"]
        if Path(package["manifest_path"]).resolve() != Path("Core/crates", name, "Cargo.toml").resolve():
            raise ValueError("Unexpected crate path")
        graph[name] = {dep["name"] for dep in package["dependencies"] if dep.get("path")}
    if any(deps - graph.keys() for deps in graph.values()):
        raise ValueError("Unexpected local dependency")
    return graph


def modules(root):
    """The files of the test program whose first file is `root`, and whether all were found."""
    found, pending, complete = set(), [(root, root.parent)], True
    while pending:
        file, folder = pending.pop()
        if file in found or not file.is_file():
            continue
        found.add(file)
        for attributes, name in MODULE.findall(file.read_text()):
            places = [Path(os.path.normpath(file.parent / path)) for path in MODULE_PATH.findall(attributes)]
            places = [(place, place.parent) for place in places]
            if not places or "cfg_attr" in attributes:
                places += [(folder / f"{name}.rs", folder / name), (folder / name / "mod.rs", folder / name)]
            complete = complete and any(place.is_file() for place, _ in places)
            pending += places
    return found, complete


def programs(crate):
    """The crate's test programs, as Cargo names them, and the files of each. Loose files below tests/
    belong to all, and a program with a module that was not found gets every file there."""
    root = Path("Core/crates", crate)
    files = set(root.glob("tests/**/*.rs"))
    tests = {}
    for file in sorted([*root.glob("tests/*.rs"), *root.glob("tests/*/main.rs")]):
        name = file.parent.name if file.name == "main.rs" and file.parent.name != "tests" else file.stem
        found, complete = modules(file)
        tests[name.replace("-", "_")] = found if complete else found | files
    loose = files.difference(*tests.values())
    return {UNIT: set(root.glob("src/**/*.rs")) | set(root.glob("examples/**/*.rs")),
            **{name: files | loose for name, files in tests.items()}}


def reads(files, crate):
    """The paths, files or folders, that these sources lead to, and whether they start a program."""
    found, starts = set(), False
    for file in files:
        text = JOINED.sub("/", file.read_text())
        if "CARGO_MANIFEST_DIR" in text and ABOVE.search(text):
            found.add(".")
        for beside, path in CLIMB.findall(text):
            # Without the crate's folder in sight, a lone ".." is an example of a path to refuse.
            if path.endswith("..") and "CARGO_MANIFEST_DIR" not in text:
                continue
            start = file.parent if beside else Path("Core/crates", crate)
            target = os.path.normpath(start / path.split("{")[0])
            if not target.startswith(".."):
                found.add(target)
                starts = starts or target.endswith(PROGRAM)
    return found, starts


def compiled_in(crate):
    """Files from outside the crate that its library or programs contain, not just its tests."""
    found = set()
    for file in Path("Core/crates", crate, "src").rglob("*.rs"):
        if not file.stem.endswith("tests"):
            code = OWN_TESTS.split(file.read_text())[0]
            for beside, path in CLIMB.findall(code):
                if beside or "CARGO_MANIFEST_DIR" in code:
                    found.add(os.path.normpath((file.parent if beside else Path("Core/crates", crate)) / path))
    return found


def reached(path, found, starts):
    if starts and not NOT_IMPORTED.match(path):
        return True
    return any(target == "." or path == target or path.startswith(target + "/") for target in found)


def select(files, graph):
    """The test programs to run of each crate. None means all of them."""
    if not files or any(EVERYTHING.match(path) for path in files):
        return None
    sources = set()
    tests = {crate: programs(crate) for crate in graph}
    chosen = {crate: set() for crate in graph}
    for path in files:
        parts = path.split("/")
        if parts[:2] != ["Core", "crates"]:
            continue
        crate = parts[2]
        if crate not in graph:
            return None
        if parts[3] != "tests":
            sources.add(crate)
            continue
        owners = {name for name, own in tests[crate].items() if name != UNIT and Path(path) in own}
        # A fixture, or a file that is gone.
        chosen[crate] |= owners or tests[crate].keys()
    sources |= {crate for crate in graph if compiled_in(crate) & set(files)}
    while True:
        more = {crate for crate, deps in graph.items() if deps & sources} - sources
        if not more:
            break
        sources |= more
    for crate, names in tests.items():
        if crate in sources:
            chosen[crate] = set(names)
            continue
        for name, own in names.items():
            found, starts = reads(own, crate)
            if any(reached(path, found, starts) for path in files):
                chosen[crate].add(name)
    return {crate: sorted(names) for crate, names in chosen.items()}


def plan():
    try:
        chosen = select(changed_files(), workspace())
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError) as error:
        print(f"::warning::Cannot tell which Rust tests the change reaches. Running all. {error}", file=sys.stderr)
        chosen = None
    if chosen is not None:
        for crate, names in sorted(chosen.items()):
            print(f"{crate}: {', '.join(names) or 'nothing to run'}", file=sys.stderr)
    print(json.dumps(chosen))


def units(crate):
    """What Cargo may call the programs with the crate's unit tests."""
    root = Path("Core/crates", crate)
    manifest = Path(root, "Cargo.toml").read_text()
    sections = re.findall(r"^\[+([\w.-]+)\]+[^\S\n]*\n(.*?)(?=^\[|\Z)", manifest, re.M | re.S)
    names = {name for section, body in sections if section in ("package", "lib", "bin", "example")
             for name in re.findall(r'^name\s*=\s*"([^"]+)"', body, re.M)}
    names |= {file.stem for file in [*root.glob("src/bin/*.rs"), *root.glob("examples/*.rs")]}
    return {name.replace("-", "_") for name in names}


def skipped(chosen, crate, program):
    """Whether the plan names this crate and leaves this test program out."""
    if chosen is None or crate not in chosen:
        return False
    name, hashed = re.subn(r"-[0-9a-f]{16}$", "", Path(program).stem)
    if not hashed:
        return False  # A documentation test, which may have to fail.
    name = name.replace("-", "_")
    if name in programs(crate):
        return name not in chosen[crate]
    return name in units(crate) and UNIT not in chosen[crate]


def run(command):
    chosen = json.loads(Path(os.environ["TETHER_TEST_PLAN"]).read_text())
    crate = os.environ.get("CARGO_PKG_NAME", "")
    here = Path.cwd()
    os.chdir(Path(__file__).resolve().parents[2])
    skip = skipped(chosen, crate, command[0])
    os.chdir(here)
    if skip:
        print(f"Skipped: the change does not reach these tests of {crate}.")
        return 0
    os.execv(command[0], command)


if __name__ == "__main__":
    if sys.argv[1:] == ["plan"]:
        plan()
    elif sys.argv[1:2] == ["run"] and len(sys.argv) > 2:
        sys.exit(run(sys.argv[2:]))
    else:
        sys.exit("usage: affected_tests.py plan | run <test program> [arguments]")
