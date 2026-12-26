#!/usr/bin/env python3
"""cargo, swift, xcodebuild and tuist for this machine, which has no compiler: these are the only ones here.

Take what they print as the real tools' output. This file reads the test names from the sources of the checkout, applies the filter the way the real tool
does, and prints the same kind of output. A test named in TETHER_EVAL_FAILING fails.
"""
import os
import pathlib
import re
import sys
import time

tool = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
failing = set(os.environ.get("TETHER_EVAL_FAILING", "").split())


def option(*names):
    for i, a in enumerate(args):
        if a in names and i + 1 < len(args):
            return args[i + 1]
        for n in names:
            if a.startswith(n + "="):
                return a.split("=", 1)[1]
    return None


def cargo_test():
    root = pathlib.Path.cwd()
    while not (root / "crates").is_dir():
        if root == root.parent:
            sys.exit("error: could not find `Cargo.toml` in the current directory or any parent directory")
        root = root.parent
    package = option("-p", "--package")
    here = pathlib.Path.cwd()
    if not package and here.parent == root / "crates":
        package = here.name
    crates = [root / "crates" / package] if package else sorted((root / "crates").iterdir())
    if package and not crates[0].is_dir():
        sys.exit(f"error: package ID specification `{package}` did not match any packages")
    target, valued, words = option("--test"), {"-p", "--package", "--test", "-j", "--jobs", "--profile",
                                              "--manifest-path", "--features"}, []
    skip = False
    for a in args[1:]:
        if a == "--":
            break
        if skip:
            skip = False
        elif a in valued:
            skip = True
        elif not a.startswith("-"):
            words.append(a)
    exact = "--exact" in args
    if len(words) > 1:
        sys.exit(f"error: unexpected argument '{words[1]}' found")
    failed = False
    print("    Finished `test` profile [unoptimized + debuginfo] target(s) in 1.84s", file=sys.stderr)
    for crate in crates:
        groups = [("unittests src/lib.rs", sorted(crate.glob("src/**/*.rs")))] if not target else []
        groups += [(f"tests/{f.name}", [f]) for f in sorted(crate.glob("tests/*.rs"))
                   if (target in (None, f.stem)) and "--lib" not in args]
        if target and not groups:
            sys.exit(f"error: no test target named `{target}` in `{crate.name}` package")
        for title, files in groups:
            names = []
            for f in files:
                text = f.read_text(errors="replace")
                names += re.findall(r"#\[(?:tokio::)?test[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:async )?fn (\w+)", text)
            chosen = [n for n in names if not words or (n == words[0] if exact else words[0] in n)]
            bad = [n for n in chosen if n in failing]
            print(f"\n     Running {title} (target/debug/deps/{crate.name}-1f0c)", file=sys.stderr, flush=True)
            print(f"\nrunning {len(chosen)} test{'s' * (len(chosen) != 1)}")
            for n in chosen:
                print(f"test {n} ... {'FAILED' if n in bad else 'ok'}")
            if bad:
                failed = True
                print("\nfailures:\n")
                for n in bad:
                    print(f"---- {n} stdout ----\n\nthread '{n}' panicked at {title}:88:5:\n"
                          "assertion `left == right` failed\n  left: 1\n right: 2\n")
                print("\nfailures:\n    " + "\n    ".join(bad))
            print(f"\ntest result: {'FAILED' if bad else 'ok'}. {len(chosen) - len(bad)} passed; {len(bad)} failed; "
                  f"0 ignored; 0 measured; {len(names) - len(chosen)} filtered out; finished in 0.21s", flush=True)
            if bad and "--no-fail-fast" not in args:
                print(f"\nerror: test failed, to rerun pass `-p {crate.name}`", file=sys.stderr)
                sys.exit(101)
    sys.exit(101 if failed else 0)


def swift_test():
    package = pathlib.Path(option("--package-path") or ".")
    if not (package / "Package.swift").exists():
        sys.exit("error: Could not find Package.swift in this directory or any of its parent directories.")
    (package / ".build/debug").mkdir(parents=True, exist_ok=True)
    names = []
    for f in sorted(package.glob("Tests/**/*.swift")):
        suite = f.stem
        names += [f"{suite}/{n}" for n in re.findall(r"@Test[^\n]*(?:\n\s*)?func (\w+)", f.read_text(errors="replace"))]
    wanted = option("--filter")
    chosen = [n for n in names if not wanted or re.search(wanted, n)]
    print("Building for debugging...\nBuild complete! (6.12s)")
    print("Test Suite 'All tests' passed.\n\t Executed 0 tests, with 0 failures (0 unexpected) in 0.000 seconds")
    if not chosen:
        print("warning: No matching test cases were run")
        sys.exit(0)
    bad = [n for n in chosen if n.split("/")[1] in failing]
    for n in chosen:
        print(f"{'✘' if n in bad else '✔'} Test {n.split('/')[1]}() {'failed' if n in bad else 'passed'} after 0.003 seconds.")
    print(f"{'✘' if bad else '✔'} Test run with {len(chosen)} tests in {len({n.split('/')[0] for n in chosen})} suites "
          f"{'failed' if bad else 'passed'} after 0.412 seconds" + (f" with {len(bad)} issues." if bad else "."))
    sys.exit(1 if bad else 0)


time.sleep(0.3)
verb = next((a for a in args if not a.startswith(("-", "+"))), "")
if tool == "cargo" and verb == "test":
    cargo_test()
elif tool == "swift" and verb == "test":
    swift_test()
elif tool == "cargo" and verb in ("build", "check", "clippy"):
    print("    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.07s", file=sys.stderr)
elif tool == "swift" and verb == "build":
    print("Building for debugging...\nBuild complete! (6.12s)")
elif tool == "xcodebuild":
    print("** TEST SUCCEEDED **" if "test" in args else "** BUILD SUCCEEDED **")
