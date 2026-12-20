# Compare SwiftPM and Bazel on macOS

The experiment builds three Debug libraries. `TetherRecording` depends on `TetherCore`.
`TetherRemoteKit` calls Rust through UniFFI. Both builds consume the same generated Swift
file and native XCFramework. Cargo and binding generation run before the timer starts.
The rest of the app, Tuist project, signing and distribution builds are outside this comparison.

## Run locally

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
in a single graph. Both use six jobs. The Bazel tests cover Core, Recording and two RemoteKit
smoke tests, including a call into the native library.

## Run on GitHub

For a branch in this repository, include `<!-- run-bazel -->` in the description when opening
a pull request to request a single run. Later pushes do not repeat it. The workflow can also
be dispatched manually once it is on the default branch.

On a disposable hosted runner the comparison also changes a function body in Recording,
then one in Core, rebuilding the affected libraries after each edit. It restores the sources
before running tests. Check the workflow summary for build times. Queue time, binding generation
and the speed of an end-to-end app build need separate measurements.
