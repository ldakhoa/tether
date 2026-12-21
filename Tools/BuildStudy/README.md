# Bazel build experiments on macOS

The regular SwiftPM, Cargo and Xcode workflows still run. These experiments cover Debug builds
on Apple silicon. The apps, iOS slices, signing and distribution builds remain outside the study.

## Build the package graph

The `//:workspace` target builds every local Swift package library and executable, the Rust
workspace, UniFFI sources and headers, two WebAssembly modules and the browser resource bundle.
Bazel caches Swift modules separately. Cargo runs in two actions, one for the native workspace
and one for WebAssembly. A change to the Rust inputs invalidates both actions. Each uses an
empty temporary Cargo target directory, so there is no per-crate incremental cache.
The browser action installs locked npm dependencies in scratch space on a cache miss.

Use Xcode, Bazelisk, Node 26 with npm, Rust through rustup and the version of wasm-bindgen-cli
pinned by `Core/crates/tether-remote-wasm/Cargo.toml`. The [setup action](../../.github/actions/bazel-study/action.yml)
lists the hosted tool versions. Run these commands in a separate checkout from the repository root.

```sh
rustup target add wasm32-unknown-unknown
Scripts/heavy.sh cargo fetch --locked --manifest-path Core/Cargo.toml
Scripts/heavy.sh python3 -B Tools/BuildStudy/test_workspace.py
Scripts/heavy.sh python3 -B Tools/BuildStudy/manifests.py
study=$(mktemp -d)
export BAZEL_STUDY_CACHE="$study/cache"
bazelisk --output_base="$study/first" info output_base
Scripts/heavy.sh python3 -B Tools/BuildStudy/workspace.py --output-base "$study/first"
bazelisk --output_base="$study/first" shutdown
```

For an independent build, set `expected` to the printed product fingerprint. Keep the same
cache directory and use a fresh output base. To share a cache across trusted worktrees, choose
an absolute `BAZEL_STUDY_CACHE` outside all of them.

```sh
bazelisk --output_base="$study/second" info output_base
Scripts/heavy.sh python3 -B Tools/BuildStudy/workspace.py --output-base "$study/second" \
  --expect "$expected" --test //:package_tests //:RustSmokeTests
bazelisk --output_base="$study/second" shutdown
```

The build includes all test binaries. The optional test step runs the requested suites
without cached results, checks each XML report for executed cases and includes an FFI smoke
test when `//:RustSmokeTests` is requested. The regular Rust workflow runs Cargo tests.
After editing a manifest, run `Scripts/heavy.sh python3 -B Tools/BuildStudy/manifests.py --write`
and review the generated target list and any new resources or compiler settings.

### Measure reuse on separate GitHub runners

Include `[bazel-cache]` in the head commit message on an `experiment/bazel-*` branch to
request one run of [Bazel workspace cache](../../.github/workflows/bazel-cache.yml). Manual
dispatch is available once the workflow is on the default branch. The producer starts with an
empty Bazel cache. The consumer checks out the same revision on a second Mac and restores the
exact cache saved by that producer. The compressed cache travels as a one-day artifact
scoped to the workflow run, keeping the repository's shared Actions cache available for
ordinary PR builds. The transfer timings include packing and unpacking.

The consumer must reuse native Rust, WebAssembly, the browser bundle and three Swift
compilations. It compares a combined SHA-256 fingerprint of eight libraries, modules and
executables before testing. A cache download alone cannot pass this check.
The job summaries separate the Bazel build command, cache transfer and test time.
Runner queues, tool installation, server startup and Cargo fetch are outside the build timer.
Disk usage includes separate figures for the output base and the uncompressed action cache.
The local cache uses Bazel's idle cleanup with a 4 GiB size goal and seven-day age limit.
Output bases and GitHub cache retention are separate. Remove the temporary study directory
after shutting down its servers when the outputs are no longer needed.

## Compare three libraries with SwiftPM

The experiment builds three Debug libraries. `TetherRecording` depends on `TetherCore`.
`TetherRemoteKit` calls Rust through UniFFI. Both builds consume the same generated Swift
file and native XCFramework. Cargo and binding generation run before the timer starts.
The rest of the app, Tuist project, signing and distribution builds are outside this comparison.

### Run locally

Use a separate checkout on an Apple silicon Mac with Xcode, Bazelisk and the Rust targets
listed in [the build guide](../../README.md#building-from-source). Bazelisk reads the pinned
Bazel version from the repository. From the repository root, run

```sh
CARGO_BUILD_JOBS=6 CARGO_PROFILE_DEV_DEBUG=0 Scripts/heavy.sh Scripts/build-remote-core.sh --native-only --debug
bazelisk info output_base
Scripts/heavy.sh python3 -B Tools/BuildStudy/check.py
```

Set `BAZEL_STUDY_CACHE` to an absolute directory outside the checkout to reuse Bazel actions
between worktrees. Regenerate the native inputs in each checkout before comparing builds.
Run the generation step again after changing Rust code.

To check disk cache reuse within a single run, set `BAZEL_STUDY_CACHE`, create a temporary
directory with `fresh=$(mktemp -d)`, start the second server with
`bazelisk --output_base="$fresh/bazel" info output_base` and add `--fresh-outputs "$fresh"`
to the comparison command. This gives SwiftPM new scratch directories and Bazel a new output
base. The Bazel build log reports how many actions came from disk. This measures reuse on
one runner, independently of whether GitHub restored a cache from a previous job.

The first measurement includes any restored caches. Repeated builds use the median of three
runs. The timer covers the command from start to finish and excludes waiting for the shared
build lock. SwiftPM builds each package through its manifest. Bazel requests the same libraries
in a single graph. SwiftPM uses six jobs. Bazel allows three actions at once with two Swift
compiler jobs per action. The Bazel tests cover Core, Recording and two RemoteKit
smoke tests, including a call into the native library.

### Run on GitHub

For a branch in this repository, include `<!-- run-bazel -->` in the description when opening
a pull request to request a single run. Later pushes do not repeat it. The workflow can also
be dispatched manually once it is on the default branch.

On a disposable hosted runner the comparison also changes a function body in Recording,
then one in Core, rebuilding the affected libraries after each edit. It restores the sources
before running tests. Check the workflow summary for build times. Queue time, binding generation
and the speed of an end-to-end app build need separate measurements.
