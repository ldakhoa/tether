"""Build the macOS package graph and verify reuse on a fresh Bazel server."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from xml.etree import ElementTree

TARGETS = ["//:workspace", "//:package_tests", "//:RustSmokeTests"]
# Require actual project work on the second runner. Tool and repository hits alone do not count.
REQUIRED = {
    ("//:rust_native", "Genrule"),
    ("//:rust_wasm", "Genrule"),
    ("//:browser_bundle", "RemoteWebBundle"),
    ("//:TetherCore", "SwiftCompile"),
    ("//:TetherRemoteKit", "SwiftCompile"),
    ("//:TetherDaemonCore", "SwiftCompile"),
}
PRODUCTS = (
    "libTetherCore.a", "libTetherRecording.a", "libTetherRemoteKit.a",
    "rust/libtether_ffi.a", "rust/libtether_remote_ffi.a",
    "rust/tether_remote_wasm.wasm", "rust/tether_h264_wasm.wasm", "tether-daemon",
)


def actions(text):
    # Bazel writes a stream of pretty-printed JSON objects without an enclosing array.
    decoder = json.JSONDecoder()
    offset = 0
    while offset < len(text):
        if text[offset].isspace():
            offset += 1
            continue
        action, offset = decoder.raw_decode(text, offset)
        if action.get("targetLabel", "").startswith("//:"):
            yield action


def verify(log, expect_hits):
    hits = set()
    total = cached = 0
    for action in actions(log):
        if action["exitCode"] != 0:
            raise ValueError("Failed action for " + action["targetLabel"])
        total += 1
        if action["cacheHit"] and action["runner"] == "disk cache hit":
            cached += 1
            hits.add((action["targetLabel"], action["mnemonic"]))
    if expect_hits and REQUIRED - hits:
        raise ValueError(f"Missing required project cache hits: {sorted(REQUIRED - hits)}")
    return cached, total


def fingerprint(folder):
    result = hashlib.sha256()
    for product in PRODUCTS:
        path = folder / product
        if not path.stat().st_size:
            raise ValueError(f"Empty product {product}")
        digest = hashlib.sha256()
        with path.open("rb") as f:
            for block in iter(lambda: f.read(1024 * 1024), b""):
                digest.update(block)
        result.update(digest.digest())
    return result.hexdigest()


def count_tests(logs, targets):
    if not targets:
        raise ValueError("No test targets selected.")
    total = 0
    for label in targets:
        suite = label.removeprefix("//:")
        cases = ElementTree.parse(logs / suite / "test.xml").iter("testcase")
        count = sum(1 for case in cases if case.find("skipped") is None and case.get("status") != "notrun")
        if not count:
            raise ValueError(f"No executed test cases in {label}")
        print(f"{suite} reported {count} executed cases.", flush=True)
        total += count
    return total


def report(message):
    print(message, flush=True)
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
            print(message, file=summary)


def size_mib(path):
    return int(subprocess.check_output(["du", "-sk", str(path)]).split()[0]) / 1024


def toolchain():
    commands = [["rustc", "-Vv"], ["cargo", "-V"], ["xcodebuild", "-version"],
                ["xcrun", "--sdk", "macosx", "--show-sdk-version"]]
    return "\n".join(subprocess.check_output(c, text=True).strip() for c in commands)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-base", type=Path, help="An independent output base for a second build.")
    parser.add_argument("--expect", help="Require cache hits and this product fingerprint from the producer.")
    parser.add_argument("--test", nargs="+", help="Run the named test targets after building.")
    args = parser.parse_args()
    if os.environ.get("TETHER_HEAVY_HELD") != "1":
        parser.error("Run with Scripts/heavy.sh from the repository root.")
    cache = Path(os.environ.get("BAZEL_STUDY_CACHE", ""))
    if not cache.is_absolute() or cache.resolve().is_relative_to(Path.cwd()):
        parser.error("Set BAZEL_STUDY_CACHE to an absolute directory outside the checkout.")
    if args.expect is not None and (not args.expect or not (cache / "ac").is_dir()):
        parser.error("Expected a producer fingerprint and a restored action cache.")
    bazel = [os.environ.get("BAZELISK", "bazelisk")]
    if args.output_base:
        bazel.append("--output_base=" + str(args.output_base.resolve()))
    os.environ.setdefault("CARGO_HOME", str(Path.home() / ".cargo"))
    os.environ.setdefault("RUSTUP_HOME", str(Path.home() / ".rustup"))
    os.environ["TETHER_RUST_TOOLCHAIN"] = toolchain()
    node = shutil.which("node")
    bindgen = shutil.which("wasm-bindgen")
    if not node or not bindgen:
        parser.error("The remote browser bundle needs Node and wasm-bindgen.")
    versions = [subprocess.check_output([tool, "--version"], text=True).strip() for tool in (node, "npm", bindgen)]
    flags = [
        "--define=TETHER_NODE_BIN=" + str(Path(node).parent),
        "--define=TETHER_BINDGEN=" + bindgen,
        "--define=TETHER_WEB_TOOLS=" + ",".join(versions),
        "--disk_cache=" + str(cache),
        "--action_env=CARGO_HOME",
        "--action_env=RUSTUP_HOME",
        "--action_env=TETHER_RUST_TOOLCHAIN",
        "--experimental_disk_cache_gc_max_size=4G",
        "--experimental_disk_cache_gc_max_age=7d",
        "--experimental_disk_cache_gc_idle_delay=1m",
    ]
    with tempfile.TemporaryDirectory() as tmp:
        log = Path(tmp) / "execution.json"
        start = time.monotonic()
        subprocess.run([*bazel, "build", *flags, f"--execution_log_json_file={log}", *TARGETS], check=True)
        elapsed = time.monotonic() - start
        cached, total = verify(log.read_text(), args.expect is not None)
    output = Path(subprocess.check_output([*bazel, "info", "bazel-bin"], text=True).strip())
    digest = fingerprint(output)
    if args.expect is not None and digest != args.expect:
        raise SystemExit("Restored products differ from the producer.")
    base = subprocess.check_output([*bazel, "info", "output_base"], text=True).strip()
    label = "Consumer" if args.expect else "Build"
    hits = f"Disk cache hits on {cached}/{total} project actions." if total else "No project actions scheduled."
    report(f"{label} took {elapsed:.2f} s. {hits} "
           f"Cache size {size_mib(cache):.1f} MiB. Output base {size_mib(base):.1f} MiB.")
    print(f"Product fingerprint {digest}", flush=True)
    if "GITHUB_OUTPUT" in os.environ:
        with open(os.environ["GITHUB_OUTPUT"], "a") as output_file:
            print(f"fingerprint={digest}", file=output_file)
    if args.test:
        query = "tests(set(" + " ".join(args.test) + "))"
        targets = subprocess.check_output([*bazel, "query", query], text=True).splitlines()
        start = time.monotonic()
        subprocess.run([*bazel, "test", *flags, "--nocache_test_results", "--keep_going", *args.test], check=True)
        elapsed = time.monotonic() - start
        logs = Path(subprocess.check_output([*bazel, "info", "bazel-testlogs"], text=True).strip())
        count = count_tests(logs, targets)
        report(f"Tests took {elapsed:.2f} s. {count} cases reported across {len(targets)} test binaries.")


if __name__ == "__main__":
    main()
